//! Item-level attribute inspection: `dead_code` lint suppression, FFI / entry-point markers,
//! and `Drop` impl detection.

use rustc_attr_ir::lint::LintCheckKind;
use rustc_attr_ir::{Attribute, AttributeKind};
use rustc_hir::def_id::{DefId, LocalDefId};
use rustc_hir::{HirId, Item, ItemKind, Node};
use rustc_lint_defs::Level;
use rustc_middle::ty::TyCtxt;
use rustc_span::{ExpnKind, MacroKind, Span, Symbol};

use crate::hir_util;

pub fn is_drop_impl(tcx: TyCtxt<'_>, impl_did: DefId) -> bool {
    let Some(tr) = tcx.impl_opt_trait_ref(impl_did) else {
        return false;
    };
    let trait_did = tr.instantiate_identity().skip_normalization().def_id;
    tcx.lang_items().drop_trait() == Some(trait_did)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DeadCodeSuppression {
    /// `dead_code` is not allowed here.
    None,
    /// A bare `#[allow(dead_code)]` / `#[expect(dead_code)]` (or `unused`, `warnings`) on the item
    /// itself or on an enclosing impl, trait or type, with no reason.
    Bare,
    /// Allowed with a `reason`, through `cfg_attr(..)`, on a `#[cfg(..)]`-gated item, at module
    /// level, or on the command line.
    Justified,
    /// A bare crate-root `#![allow(dead_code)]` (no reason, not through `cfg_attr`): the item is
    /// not reported on its own, the attribute is reported once for all the items it hides.
    CrateRoot { span: Span, lint: Symbol },
}

#[derive(Clone, Copy)]
enum LintSource {
    CommandLine,
    Node {
        holder: HirId,
        span: Span,
        reason: Option<Symbol>,
        lint: Symbol,
    },
}

#[derive(Clone, Copy)]
struct LintSpec {
    level: Level,
    source: LintSource,
}

fn update_spec(slot: &mut Option<LintSpec>, next: LintSpec) {
    if !matches!(
        slot.map(|spec| spec.level),
        Some(Level::ForceWarn | Level::Forbid)
    ) {
        *slot = Some(next);
    }
}

fn resolve_dead_code_spec(tcx: TyCtxt<'_>, hir_id: HirId) -> Option<LintSpec> {
    let mut direct: Option<LintSpec> = None;
    let mut warnings: Option<LintSpec> = None;

    for (lint_name, level) in &tcx.sess.opts.lint_opts {
        let spec = LintSpec {
            level: *level,
            source: LintSource::CommandLine,
        };
        if lint_name.eq_ignore_ascii_case("dead_code")
            || lint_name.eq_ignore_ascii_case("dead-code")
            || lint_name.eq_ignore_ascii_case("unused")
        {
            update_spec(&mut direct, spec);
        } else if lint_name.eq_ignore_ascii_case("warnings") {
            update_spec(&mut warnings, spec);
        }
    }

    let chain: Vec<HirId> = std::iter::once(hir_id)
        .chain(tcx.hir_parent_id_iter(hir_id))
        .collect();
    for node_id in chain.into_iter().rev() {
        for attr in tcx.hir_attrs(node_id) {
            let Attribute::Parsed(AttributeKind::LintCheck(checks)) = attr else {
                continue;
            };
            for check in checks {
                if check.lint_name_normalized.tool.is_some() {
                    continue;
                }
                let lint = check.lint_name_normalized.name;
                let level = match check.kind {
                    LintCheckKind::Allow => Level::Allow,
                    LintCheckKind::Warn => Level::Warn,
                    LintCheckKind::Deny => Level::Deny,
                    LintCheckKind::Forbid => Level::Forbid,
                    LintCheckKind::Expect => Level::Expect,
                };
                let spec = LintSpec {
                    level,
                    source: LintSource::Node {
                        holder: node_id,
                        span: check.lint_span,
                        reason: check.reason,
                        lint,
                    },
                };
                match lint.as_str() {
                    "dead_code" | "unused" => update_spec(&mut direct, spec),
                    "warnings" => update_spec(&mut warnings, spec),
                    _ => {}
                }
            }
        }
    }

    // `dead_code` defaults to `Warn`; `warnings` overrides only when `dead_code` is at `Warn`.
    match direct {
        Some(spec) if spec.level != Level::Warn => Some(spec),
        other => match warnings {
            Some(warn_spec) if warn_spec.level != Level::Warn => Some(warn_spec),
            _ => other,
        },
    }
}

/// Classifies the effective `dead_code` level at an item from command-line lint flags and
/// raw HIR `LintCheck` attributes, independent of `--cap-lints`.
pub fn dead_code_suppression(tcx: TyCtxt<'_>, local_did: LocalDefId) -> DeadCodeSuppression {
    let hir_id = tcx.local_def_id_to_hir_id(local_did);
    let Some(effective) = resolve_dead_code_spec(tcx, hir_id) else {
        return DeadCodeSuppression::None;
    };
    if !matches!(effective.level, Level::Allow | Level::Expect) {
        return DeadCodeSuppression::None;
    }
    let (holder, span, reason, lint) = match effective.source {
        LintSource::CommandLine => return DeadCodeSuppression::Justified,
        LintSource::Node {
            holder,
            span,
            reason,
            lint,
        } => (holder, span, reason, lint),
    };
    if reason.is_some() {
        return DeadCodeSuppression::Justified;
    }
    let attrs = tcx.hir_attrs(holder);
    let crate_root = matches!(tcx.hir_node(holder), Node::Crate(_));
    let module_level = matches!(
        tcx.hir_node(holder),
        Node::Item(Item {
            kind: ItemKind::Mod(..),
            ..
        })
    );
    let from_cfg_attr = attrs.iter().any(|attr| match attr {
        Attribute::Parsed(AttributeKind::CfgAttrTrace(traces)) => {
            traces.iter().any(|(_, trace)| trace.contains(span))
        }
        _ => false,
    });
    if crate_root && !from_cfg_attr {
        DeadCodeSuppression::CrateRoot { span, lint }
    } else if crate_root
        || module_level
        || from_cfg_attr
        || (holder == hir_id && has_cfg_attr(attrs))
    {
        DeadCodeSuppression::Justified
    } else {
        DeadCodeSuppression::Bare
    }
}

/// Whether the item is gated by `#[cfg(..)]`.
fn has_cfg_attr(attrs: &[Attribute]) -> bool {
    attrs
        .iter()
        .any(|attr| matches!(attr, Attribute::Parsed(AttributeKind::CfgTrace(_))))
}

const FFI_ATTR_MACROS: [&str; 7] = [
    "wasm_bindgen",
    "command",
    "napi",
    "pyfunction",
    "pymethods",
    "ctor",
    "dtor",
];

pub fn is_entry_or_ffi(tcx: TyCtxt<'_>, local_did: LocalDefId, name: &str, span: Span) -> bool {
    if name == "main" || span_from_ffi_attr_macro(tcx, span) {
        return true;
    }
    let hir_id = tcx.local_def_id_to_hir_id(local_did);
    tcx.hir_attrs(hir_id).iter().any(|attr| match attr {
        Attribute::Parsed(
            AttributeKind::NoMangle(_)
            | AttributeKind::ExportName { .. }
            | AttributeKind::RustcMain
            | AttributeKind::ProcMacro
            | AttributeKind::ProcMacroAttribute
            | AttributeKind::ProcMacroDerive { .. },
        ) => true,
        Attribute::Tool { item, .. } => item
            .path
            .segments
            .last()
            .is_some_and(|seg| FFI_ATTR_MACROS.contains(&seg.as_str())),
        _ => false,
    })
}

fn span_from_ffi_attr_macro(tcx: TyCtxt<'_>, span: Span) -> bool {
    hir_util::expn_chain(span, 8).any(|expn| {
        if let ExpnKind::Macro(MacroKind::Attr, name) = expn.kind
            && FFI_ATTR_MACROS.contains(&name.as_str())
        {
            return true;
        }
        expn.macro_def_id.is_some_and(|macro_did| {
            matches!(
                tcx.crate_name(macro_did.krate).as_str(),
                "wasm_bindgen_macro" | "napi_derive" | "pyo3_macros" | "tauri_macros"
            )
        })
    })
}
