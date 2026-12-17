extern crate rustc_lint_defs;

use rustc_attr_ir::lint::LintCheckKind;
use rustc_attr_ir::{Attribute, AttributeKind};
use rustc_hir::def::{DefKind, Res};
use rustc_hir::def_id::{DefId, LocalDefId};
use rustc_hir::intravisit::{self, Visitor};
use rustc_hir::{
    Arm, Block, Expr, ExprKind, HirId, Item, ItemKind, MatchSource, Node, Pat, PatKind, QPath,
    Stmt, StmtKind,
};
use rustc_lint_defs::Level;
use rustc_middle::ty::{self, Ty, TyCtxt, TypeckResults};
use rustc_span::{ExpnKind, MacroKind, Span, Symbol, sym};
use rustc_structures::CrateType;

use korsai::models::schema::ActiveModels;

use crate::panics::places::Place;
use crate::paths;

fn is_proc_macro_crate(tcx: TyCtxt<'_>) -> bool {
    tcx.crate_types().contains(&CrateType::ProcMacro)
}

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

fn span_from_ffi_attr_macro(tcx: TyCtxt<'_>, mut span: Span) -> bool {
    for _ in 0..8 {
        if !span.from_expansion() {
            return false;
        }
        let expn = span.ctxt().outer_expn_data();
        if let ExpnKind::Macro(MacroKind::Attr, name) = expn.kind
            && FFI_ATTR_MACROS.contains(&name.as_str())
        {
            return true;
        }
        if let Some(macro_did) = expn.macro_def_id {
            let krate = tcx.crate_name(macro_did.krate);
            if matches!(
                krate.as_str(),
                "wasm_bindgen_macro" | "napi_derive" | "pyo3_macros" | "tauri_macros"
            ) {
                return true;
            }
        }
        span = expn.call_site;
    }
    false
}

pub fn is_stringly_error_fn(tcx: TyCtxt<'_>, local_did: LocalDefId, is_async: bool) -> bool {
    if is_proc_macro_crate(tcx) {
        return false;
    }
    let sig = tcx
        .fn_sig(local_did)
        .instantiate_identity()
        .skip_normalization()
        .skip_binder();
    let mut output = sig.output();
    if is_async && let Some(future_out) = async_output_ty(tcx, output) {
        output = future_out;
    }
    let Some(err_ty) = result_err_ty(tcx, output) else {
        return false;
    };
    is_string_type(tcx, err_ty)
}

pub(crate) fn async_output_ty<'tcx>(tcx: TyCtxt<'tcx>, ty: Ty<'tcx>) -> Option<Ty<'tcx>> {
    let ty::Alias(_, alias) = ty.kind() else {
        return None;
    };
    let ty::Opaque { def_id } = alias.kind else {
        return None;
    };
    let bounds = tcx.explicit_item_bounds(def_id).skip_binder();
    for &(clause, _) in bounds {
        if let ty::ClauseKind::Projection(pred) = clause.kind().skip_binder()
            && let ty::AliasTermKind::ProjectionTy { def_id: proj_did } = pred.projection_term.kind
            && tcx.item_name(proj_did).as_str() == "Output"
            && let Some(out_ty) = pred.term.as_type()
        {
            return Some(out_ty);
        }
    }
    None
}

pub fn is_string_type<'tcx>(tcx: TyCtxt<'tcx>, ty: Ty<'tcx>) -> bool {
    match ty.kind() {
        ty::Ref(_, inner, _) => matches!(inner.kind(), ty::Str),
        ty::Adt(adt, args) => {
            if tcx.lang_items().string() == Some(adt.did())
                || (tcx.crate_name(adt.did().krate).as_str() == "alloc"
                    && tcx.item_name(adt.did()).as_str() == "String")
            {
                return true;
            }
            if tcx.item_name(adt.did()).as_str() == "Cow" {
                return args.types().any(|inner| matches!(inner.kind(), ty::Str));
            }
            false
        }
        _ => false,
    }
}

pub fn result_err_ty<'tcx>(tcx: TyCtxt<'tcx>, ty: Ty<'tcx>) -> Option<Ty<'tcx>> {
    let ty::Adt(adt, args) = ty.kind() else {
        return None;
    };
    if !tcx.is_diagnostic_item(sym::Result, adt.did()) {
        return None;
    }
    args.types().nth(1)
}

/// Standard-library crates (`std` re-exports items defined in `core` and `alloc`).
pub(crate) const STD: [&str; 3] = ["std", "core", "alloc"];

/// Standard-library printing macros, by diagnostic item.
const PRINT_MACROS: [&str; 5] = [
    "eprintln_macro",
    "eprint_macro",
    "println_macro",
    "print_macro",
    "dbg_macro",
];

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum LogFilter {
    Any,
    Problems,
}

/// The outermost logging macro `span` was expanded from: a macro of a modeled logging crate
/// (`log`, `tracing`, ...), or std's `eprintln!` / `println!` / `eprint!` / `print!` / `dbg!`.
/// Under [`LogFilter::Problems`], only `warn!` / `error!` and the printing macros count:
/// `debug!` / `info!` / `trace!` say the outcome is expected, and `log!` / `event!` carry their
/// level as an argument.
pub(crate) fn logging_macro(
    tcx: TyCtxt<'_>,
    mut span: Span,
    filter: LogFilter,
    models: &ActiveModels,
) -> Option<String> {
    let mut found = None;
    for _ in 0..16 {
        if !span.from_expansion() {
            break;
        }
        let expn = span.ctxt().outer_expn_data();
        if let Some(did) = expn.macro_def_id {
            let krate = tcx.crate_name(did.krate);
            if models.silent_error.log_crates.contains(krate.as_str()) {
                let name = tcx.item_name(did);
                found = (filter == LogFilter::Any || matches!(name.as_str(), "warn" | "error"))
                    .then(|| format!("{krate}::{name}!"));
            } else if tcx
                .get_diagnostic_name(did)
                .is_some_and(|name| PRINT_MACROS.contains(&name.as_str()))
            {
                found = Some(format!("{}!", tcx.item_name(did)));
            }
        }
        span = expn.call_site;
    }
    found
}

/// A closure whose body logs at any level (`|e| warn!("{e}")`): the error it is handed is
/// not dropped silently.
fn closure_logs(tcx: TyCtxt<'_>, expr: &Expr<'_>, models: &ActiveModels) -> bool {
    struct Logs<'a, 'tcx> {
        tcx: TyCtxt<'tcx>,
        models: &'a ActiveModels,
        found: bool,
    }
    impl<'tcx> Visitor<'tcx> for Logs<'_, 'tcx> {
        fn visit_expr(&mut self, expr: &'tcx Expr<'tcx>) {
            self.found |= logging_macro(self.tcx, expr.span, LogFilter::Any, self.models).is_some();
            if !self.found {
                intravisit::walk_expr(self, expr);
            }
        }
    }
    let ExprKind::Closure(closure) = expr.kind else {
        return false;
    };
    let mut logs = Logs {
        tcx,
        models,
        found: false,
    };
    logs.visit_expr(tcx.hir_body(closure.body).value);
    logs.found
}

/// `r.map_err(|e| warn!(..))` / `r.inspect_err(|e| warn!(..))`: a `Result` whose error was
/// logged before it is dropped (`log-and-swallow`'s, not `silent-error`'s).
pub fn logged_result(tcx: TyCtxt<'_>, expr: &Expr<'_>, models: &ActiveModels) -> bool {
    matches!(
        peel_await_and_drop(expr).kind,
        ExprKind::MethodCall(seg, _, [closure], _)
            if matches!(seg.ident.as_str(), "map_err" | "inspect_err")
                && closure_logs(tcx, closure, models)
    )
}

fn is_channel_crate(krate: &str, models: &ActiveModels) -> bool {
    STD.contains(&krate) || models.silent_error.channel_crates.contains(krate)
}

pub fn is_ignored_err_type<'tcx>(
    tcx: TyCtxt<'tcx>,
    err_ty: Ty<'tcx>,
    models: &ActiveModels,
) -> bool {
    match err_ty.kind() {
        ty::Never | ty::Int(_) | ty::Uint(_) | ty::Bool => true,
        // The unparsed rest of the input (`Result<char, &OsStr>`): data, not an error.
        ty::Ref(_, inner, _) => match inner.kind() {
            ty::Slice(elem) => matches!(elem.kind(), ty::Uint(ty::UintTy::U8)),
            ty::Adt(adt, _) => {
                STD.contains(&tcx.crate_name(adt.did().krate).as_str())
                    && matches!(tcx.item_name(adt.did()).as_str(), "OsStr" | "Path")
            }
            _ => false,
        },
        ty::Adt(adt, _) => {
            let krate = tcx.crate_name(adt.did().krate);
            let krate = krate.as_str();
            let name = tcx.item_name(adt.did());
            let name = name.as_str();
            // `try_*` control flow: the operation would block or the value does not fit,
            // and the caller falls back on purpose.
            (STD.contains(&krate)
                && matches!(
                    name,
                    "Infallible"
                        | "StripPrefixError"
                        | "VarError"
                        | "TryFromIntError"
                        | "SystemTimeError"
                        | "AccessError"
                        | "TryLockError"
                        | "TryReserveError"
                ))
                || (is_channel_crate(krate, models)
                    && matches!(name, "SendError" | "TrySendError" | "TryRecvError"))
                || (STD.contains(&krate) && name == "Error" && in_module(tcx, adt.did(), "fmt"))
                || paths::lookup_set(tcx, adt.did(), &models.silent_error.normal_err_types)
                    .is_some()
        }
        _ => false,
    }
}

/// Checks statements for `let _ = result_expr;`, `let _x = result_expr;` with `_x` never used,
/// `drop(result_expr);` and `result_expr.ok();`. Gives the error type discarded.
pub fn check_stmt<'tcx>(
    tcx: TyCtxt<'tcx>,
    typeck: &TypeckResults<'tcx>,
    stmt: &'tcx Stmt<'tcx>,
    models: &ActiveModels,
) -> Option<Ty<'tcx>> {
    if stmt.span.from_expansion() {
        return None;
    }
    let error = detect_stmt(tcx, typeck, stmt, models)?;
    (!is_deliberate(tcx, typeck, stmt.hir_id, stmt.span, models)).then_some(error)
}

/// Checks expressions for `Result::unwrap_or[_default|_else(|_| ...)]`, silent `Err(_) => {}`
/// arms, `Err(_) => return Ok(..)`-style success on failure, and `if let Ok(..) = fallible()`
/// without an `else`. Gives the error type discarded.
pub fn check_expr<'tcx>(
    tcx: TyCtxt<'tcx>,
    typeck: &TypeckResults<'tcx>,
    expr: &'tcx Expr<'tcx>,
    models: &ActiveModels,
) -> Option<Ty<'tcx>> {
    if expr.span.from_expansion() {
        return None;
    }
    let error = detect_expr(tcx, typeck, expr, models)?;
    (!is_deliberate(tcx, typeck, expr.hir_id, expr.span, models)).then_some(error)
}

/// A fallible `Result`'s error type when worth reporting if discarded: not an ignored error
/// type, and not a call whose failure is benign.
fn discarded_result<'tcx>(
    tcx: TyCtxt<'tcx>,
    typeck: &TypeckResults<'tcx>,
    expr: &'tcx Expr<'tcx>,
    models: &ActiveModels,
) -> Option<Ty<'tcx>> {
    if expr.span.from_expansion() {
        return None;
    }
    let err_ty = result_err_ty(tcx, typeck.expr_ty_adjusted(expr))?;
    (!is_ignored_err_type(tcx, err_ty, models)
        && !is_benign_discarded_expr(tcx, typeck, expr, models)
        && !logged_result(tcx, expr, models))
    .then_some(err_ty)
}

fn detect_stmt<'tcx>(
    tcx: TyCtxt<'tcx>,
    typeck: &TypeckResults<'tcx>,
    stmt: &'tcx Stmt<'tcx>,
    models: &ActiveModels,
) -> Option<Ty<'tcx>> {
    let (expr, error) = match stmt.kind {
        StmtKind::Let(local) => {
            let init = local.init?;
            let error = discarded_result(tcx, typeck, init, models)?;
            match local.pat.kind {
                PatKind::Wild => (init, error),
                PatKind::Binding(_, binding, ident, None)
                    if ident.as_str().starts_with('_')
                        && !is_used_after(tcx, stmt, binding, ident.as_str()) =>
                {
                    (init, error)
                }
                _ => return None,
            }
        }
        StmtKind::Semi(expr) => match expr.kind {
            ExprKind::MethodCall(seg, receiver, [], _) if seg.ident.as_str() == "ok" => {
                (receiver, discarded_result(tcx, typeck, receiver, models)?)
            }
            ExprKind::Call(callee, [arg]) if is_mem_drop(tcx, typeck, callee) => {
                (arg, discarded_result(tcx, typeck, arg, models)?)
            }
            _ => return None,
        },
        _ => return None,
    };
    (!aborted_join_handle(tcx, stmt, expr, error)).then_some(error)
}

pub fn detect_expr<'tcx>(
    tcx: TyCtxt<'tcx>,
    typeck: &TypeckResults<'tcx>,
    expr: &'tcx Expr<'tcx>,
    models: &ActiveModels,
) -> Option<Ty<'tcx>> {
    match expr.kind {
        ExprKind::MethodCall(seg, receiver, args, _) => {
            let name = seg.ident.as_str();
            if !matches!(name, "unwrap_or_default" | "unwrap_or" | "unwrap_or_else") {
                return None;
            }
            let err_ty = result_err_ty(tcx, typeck.expr_ty_adjusted(receiver))?;
            // `.map_err(|e| warn!(..)).unwrap_or_default()` and
            // `.unwrap_or_else(|_| { warn!(..); x })` log the error: `log-and-swallow`'s.
            if is_ignored_err_type(tcx, err_ty, models)
                || is_benign_fallback_receiver(tcx, typeck, receiver, models)
                || logged_result(tcx, receiver, models)
                || in_log_macro(tcx, expr.hir_id, models)
                || borrowed_result_handled_later(tcx, typeck, expr, receiver)
                || (name == "unwrap_or_else"
                    && args
                        .first()
                        .is_some_and(|arg| closure_logs(tcx, arg, models)))
            {
                return None;
            }
            let silent = match name {
                "unwrap_or" => {
                    let arg = args.first()?;
                    !(is_variant_call(arg, "Err")
                        || (err_ty.is_unit() && is_error_sentinel_expr(arg)))
                }
                "unwrap_or_else" => {
                    let arg = args.first()?;
                    closure_ignores_param(tcx, arg) && !closure_returns_err(tcx, arg)
                }
                _ => true,
            };
            silent.then_some(err_ty)
        }
        ExprKind::Match(scrutinee, arms, MatchSource::Normal) => {
            let err_ty = result_err_ty(tcx, typeck.expr_ty_adjusted(scrutinee))?;
            if is_ignored_err_type(tcx, err_ty, models) {
                return None;
            }
            arms.iter()
                .any(|arm| silent_err_arm(tcx, arm))
                .then_some(err_ty)
        }
        ExprKind::If(cond, _, None) => {
            let ExprKind::Let(let_expr) = cond.kind else {
                return None;
            };
            let init = peel_await_and_drop(let_expr.init);
            // `if let Some(g) = m.lock().ok()` drops a `PoisonError` just like `if let Ok(g)`.
            let (pattern, init, via_ok) = match init.kind {
                ExprKind::MethodCall(seg, receiver, [], _)
                    if seg.ident.as_str() == "ok" && is_variant_pat(let_expr.pat, "Some") =>
                {
                    ("Some", receiver, true)
                }
                _ => ("Ok", let_expr.init, false),
            };
            if !is_variant_pat(let_expr.pat, pattern)
                || !matches!(
                    peel_await_and_drop(init).kind,
                    ExprKind::Call(..) | ExprKind::MethodCall(..)
                )
                || lists_a_directory(tcx, typeck, init)
            {
                return None;
            }
            let err_ty = discarded_result(tcx, typeck, init, models)?;
            (is_poison_error(tcx, err_ty) || (!via_ok && is_io_or_parse_error(tcx, err_ty, models)))
                .then_some(err_ty)
        }
        _ => None,
    }
}

/// A discard the author chose visibly: explained by a comment on the same or the previous
/// line, made while already returning another error, or inside a function that builds errors.
fn is_deliberate(
    tcx: TyCtxt<'_>,
    typeck: &TypeckResults<'_>,
    hir_id: HirId,
    span: Span,
    models: &ActiveModels,
) -> bool {
    explained_by_comment(tcx, span)
        || on_error_path(tcx, hir_id)
        || builds_errors(tcx, typeck.hir_owner.def_id, models)
}

/// `let _ = self.print(); // Swallow broken pipe errors`, or such a comment on the line above.
/// Only a comment that states the intent counts: code that comments every line
/// (`// Try to read config`) says nothing about the discarded error.
pub fn explained_by_comment(tcx: TyCtxt<'_>, span: Span) -> bool {
    let source_map = tcx.sess.source_map();
    let (Ok(first), Ok(last)) = (
        source_map.lookup_line(span.lo()),
        source_map.lookup_line(span.hi()),
    ) else {
        return false;
    };
    let after_end = last.sf.get_line(last.line).is_some_and(|text| {
        let column = source_map.lookup_char_pos(span.hi()).col.0;
        let rest = text
            .char_indices()
            .nth(column)
            .map_or("", |(at, _)| &text[at..]);
        rest.split_once("//")
            .is_some_and(|(_, comment)| states_intent(comment))
    });
    let line_above = first
        .line
        .checked_sub(1)
        .and_then(|line| first.sf.get_line(line))
        .is_some_and(|text| {
            let text = text.trim_start();
            !text.starts_with("///")
                && !text.starts_with("//!")
                && text.strip_prefix("//").is_some_and(states_intent)
        });
    after_end || line_above
}

/// Phrases that say the error is dropped on purpose.
const INTENT: [&str; 25] = [
    "ignore",
    "ignoring",
    "intentional",
    "deliberate",
    "on purpose",
    "best-effort",
    "best effort",
    "swallow",
    "do not care",
    "don't care",
    "not care",
    "ok if",
    "okay if",
    "fine if",
    "ok to fail",
    "can fail",
    "may fail",
    "might fail",
    "harmless",
    "nothing to do",
    "no-op",
    "broken pipe",
    "already logged",
    "already reported",
    "already handled",
];

/// Whether a comment is a suppression (`korsai-ignore[..]`, or the older `korsai: allow(..)`).
/// Those are left to the suppression pass, which requires a reason and counts what it hides,
/// so their reason never counts as a stated intent.
pub fn is_suppression(comment: &str) -> bool {
    let comment = comment.to_lowercase();
    comment.contains("korsai-ignore") || comment.contains("korsai:")
}

/// Whether a comment states that the discard is intended (case-insensitive, phrases start
/// at a word boundary: `ignored`, `intentionally` and `deliberately` match).
pub fn states_intent(comment: &str) -> bool {
    if is_suppression(comment) {
        return false;
    }
    let comment = comment.to_lowercase();
    INTENT.iter().any(|phrase| {
        comment.match_indices(phrase).any(|(at, _)| {
            !comment[..at]
                .chars()
                .next_back()
                .is_some_and(char::is_alphanumeric)
        })
    })
}

/// Source text split into its code and its comments.
pub struct SplitSource {
    pub code: String,
    pub comments: String,
}

/// Splits source into its code and its comments (`//` to the end of the line, `/* .. */`).
pub fn split_comments(text: &str) -> SplitSource {
    let (mut code, mut comments) = (String::new(), String::new());
    let mut rest = text;
    while !rest.is_empty() {
        let line = rest.find("//");
        let block = rest.find("/*");
        match (line, block) {
            (Some(at), block) if block.is_none_or(|b| at < b) => {
                code.push_str(&rest[..at]);
                let end = rest[at..].find('\n').map_or(rest.len(), |n| at + n);
                comments.push_str(&rest[at + 2..end]);
                comments.push('\n');
                rest = &rest[end..];
            }
            (_, Some(at)) => {
                code.push_str(&rest[..at]);
                let end = rest[at + 2..]
                    .find("*/")
                    .map_or(rest.len(), |n| at + 2 + n + 2);
                comments.push_str(rest[at + 2..end].trim_end_matches("*/"));
                comments.push('\n');
                rest = &rest[end..];
            }
            _ => {
                code.push_str(rest);
                rest = "";
            }
        }
    }
    SplitSource { code, comments }
}

/// Cleanup whose failure is dropped because the block is about to return another error
/// (`let _ = self.resolve_pending(m); return Err(..)`), or inside an error handler closure
/// (`.inspect_err(|_| { let _ = rollback(); })`).
fn on_error_path(tcx: TyCtxt<'_>, hir_id: HirId) -> bool {
    let mut child = hir_id;
    let mut innermost_block = true;
    for (parent, node) in tcx.hir_parent_iter(hir_id).take(16) {
        match node {
            Node::Block(block) if innermost_block => {
                innermost_block = false;
                if returns_err_after(block, child) {
                    return true;
                }
            }
            Node::Expr(expr) if matches!(expr.kind, ExprKind::Closure(_)) => {
                return matches!(
                    tcx.parent_hir_node(parent),
                    Node::Expr(Expr { kind: ExprKind::MethodCall(seg, ..), .. })
                        if matches!(
                            seg.ident.as_str(),
                            "inspect_err" | "map_err" | "or_else" | "unwrap_or_else"
                        )
                );
            }
            Node::Item(_) | Node::ImplItem(_) | Node::TraitItem(_) => return false,
            _ => {}
        }
        child = parent;
    }
    false
}

fn returns_err_after(block: &Block<'_>, child: HirId) -> bool {
    let Some(at) = block.stmts.iter().position(|stmt| {
        stmt.hir_id == child
            || matches!(stmt.kind, StmtKind::Semi(expr) | StmtKind::Expr(expr) if expr.hir_id == child)
    }) else {
        return false;
    };
    let later = block.stmts[at + 1..]
        .iter()
        .filter_map(|stmt| match stmt.kind {
            StmtKind::Semi(expr) | StmtKind::Expr(expr) => Some(expr),
            _ => None,
        });
    later.chain(block.expr).any(|expr| match expr.kind {
        ExprKind::Ret(Some(value)) => is_variant_call(value, "Err"),
        _ => is_variant_call(expr, "Err"),
    })
}

/// `#[cold]` error paths and functions that return an error value are building the error the
/// caller will see; a fallback inside them is part of that construction.
pub fn builds_errors(tcx: TyCtxt<'_>, owner: LocalDefId, models: &ActiveModels) -> bool {
    if !matches!(tcx.def_kind(owner), DefKind::Fn | DefKind::AssocFn) {
        return false;
    }
    let attrs = tcx.hir_attrs(tcx.local_def_id_to_hir_id(owner));
    if attrs
        .iter()
        .any(|attr| matches!(attr, Attribute::Parsed(AttributeKind::Cold)))
    {
        return true;
    }
    let output = tcx
        .fn_sig(owner)
        .instantiate_identity()
        .skip_normalization()
        .skip_binder()
        .output();
    is_error_type(tcx, output, models)
}

pub(crate) fn error_trait(tcx: TyCtxt<'_>) -> Option<DefId> {
    tcx.get_diagnostic_item(Symbol::intern("Error"))
}

/// A type implementing `std::error::Error` (or a modeled error container like `anyhow::Error` / `eyre::Report`).
pub fn is_error_type<'tcx>(tcx: TyCtxt<'tcx>, ty: Ty<'tcx>, models: &ActiveModels) -> bool {
    let ty::Adt(adt, _) = ty.kind() else {
        return false;
    };
    if paths::lookup_set(tcx, adt.did(), &models.silent_error.error_containers).is_some() {
        return true;
    }
    error_trait(tcx).is_some_and(|error| tcx.non_blanket_impls_for_ty(error, ty).next().is_some())
}

/// `std::sync::PoisonError`: another holder panicked under the lock, so the data it guards may be
/// half updated. `try_lock` reports `TryLockError`, whose `WouldBlock` is a normal outcome.
fn is_poison_error<'tcx>(tcx: TyCtxt<'tcx>, ty: Ty<'tcx>) -> bool {
    let ty::Adt(adt, _) = ty.kind() else {
        return false;
    };
    STD.contains(&tcx.crate_name(adt.did().krate).as_str())
        && tcx.item_name(adt.did()).as_str() == "PoisonError"
}

/// `std::io::Error`, the standard parse errors, and modeled third-party I/O, network, database and
/// parse errors: the failures an `if let Ok(..)` without `else` hides from the user.
fn is_io_or_parse_error<'tcx>(tcx: TyCtxt<'tcx>, ty: Ty<'tcx>, models: &ActiveModels) -> bool {
    let ty::Adt(adt, _) = ty.kind() else {
        return false;
    };
    let krate = tcx.crate_name(adt.did().krate);
    let name = tcx.item_name(adt.did());
    let (krate, name) = (krate.as_str(), name.as_str());
    if STD.contains(&krate) {
        return matches!(
            name,
            "ParseIntError"
                | "ParseFloatError"
                | "ParseBoolError"
                | "ParseCharError"
                | "AddrParseError"
                | "Utf8Error"
                | "FromUtf8Error"
                | "FromUtf16Error"
        ) || (name == "Error" && in_module(tcx, adt.did(), "io"));
    }
    paths::lookup_set(tcx, adt.did(), &models.silent_error.strict_errors).is_some()
}

pub fn in_module(tcx: TyCtxt<'_>, def_id: DefId, module: &str) -> bool {
    let mut cursor = tcx.opt_parent(def_id);
    while let Some(parent) = cursor {
        if matches!(tcx.def_kind(parent), DefKind::Mod)
            && !parent.is_crate_root()
            && tcx.item_name(parent).as_str() == module
        {
            return true;
        }
        cursor = tcx.opt_parent(parent);
    }
    false
}

pub(crate) use crate::paths::fn_def;

/// `if let Ok(entries) = fs::read_dir(dir) { .. }`: walk what exists; a missing directory
/// means there is nothing to do.
fn lists_a_directory<'tcx>(
    tcx: TyCtxt<'tcx>,
    typeck: &TypeckResults<'tcx>,
    expr: &'tcx Expr<'tcx>,
) -> bool {
    let expr = peel_await_and_drop(expr);
    let did = match expr.kind {
        ExprKind::MethodCall(..) => typeck.type_dependent_def_id(expr.hir_id),
        ExprKind::Call(callee, _) => fn_def(typeck, callee),
        _ => None,
    };
    did.is_some_and(|did| {
        matches!(tcx.crate_name(did.krate).as_str(), "std" | "tokio")
            && tcx.item_name(did).as_str() == "read_dir"
    })
}

fn is_mem_drop(tcx: TyCtxt<'_>, typeck: &TypeckResults<'_>, callee: &Expr<'_>) -> bool {
    let ExprKind::Path(ref qpath) = callee.kind else {
        return false;
    };
    typeck.hir_owner == callee.hir_id.owner
        && matches!(
            typeck.qpath_res(qpath, callee.hir_id),
            Res::Def(DefKind::Fn, did) if tcx.is_diagnostic_item(sym::mem_drop, did)
        )
}

/// Whether the `_`-prefixed local is read later in its block, in the compiled code or in the
/// source (a logging macro may expand to nothing when its feature is off).
fn is_used_after(tcx: TyCtxt<'_>, stmt: &Stmt<'_>, binding: HirId, name: &str) -> bool {
    let Node::Block(block) = tcx.parent_hir_node(stmt.hir_id) else {
        return true;
    };
    let mut finder = LocalUse {
        binding,
        found: false,
    };
    for later in block
        .stmts
        .iter()
        .skip_while(|later| later.hir_id != stmt.hir_id)
        .skip(1)
    {
        finder.visit_stmt(later);
    }
    if let Some(tail) = block.expr {
        finder.visit_expr(tail);
    }
    finder.found
        || tcx
            .sess
            .source_map()
            .span_to_snippet(stmt.span.between(block.span.shrink_to_hi()))
            .is_ok_and(|rest| mentions(&rest, name))
}

struct LocalUse {
    binding: HirId,
    found: bool,
}

impl<'tcx> Visitor<'tcx> for LocalUse {
    fn visit_expr(&mut self, expr: &'tcx Expr<'tcx>) {
        if let ExprKind::Path(QPath::Resolved(None, path)) = expr.kind
            && path.res == Res::Local(self.binding)
        {
            self.found = true;
        }
        if !self.found {
            intravisit::walk_expr(self, expr);
        }
    }
}

/// `name` appears in `text` as a whole identifier.
fn mentions(text: &str, name: &str) -> bool {
    let is_ident = |c: char| c.is_alphanumeric() || c == '_';
    text.match_indices(name).any(|(at, _)| {
        let before = text[..at].chars().next_back();
        let after = text[at + name.len()..].chars().next();
        !before.is_some_and(is_ident) && !after.is_some_and(is_ident)
    })
}

pub(crate) fn peel_await_and_drop<'tcx>(mut expr: &'tcx Expr<'tcx>) -> &'tcx Expr<'tcx> {
    loop {
        match expr.kind {
            ExprKind::DropTemps(inner) => expr = inner,
            ExprKind::Match(scrutinee, _, MatchSource::AwaitDesugar) => {
                expr = match scrutinee.kind {
                    ExprKind::Call(_, [inner]) => inner,
                    _ => scrutinee,
                };
            }
            _ => return expr,
        }
    }
}

pub fn is_benign_discarded_expr<'tcx>(
    tcx: TyCtxt<'tcx>,
    typeck: &TypeckResults<'tcx>,
    expr: &'tcx Expr<'tcx>,
    models: &ActiveModels,
) -> bool {
    let expr = peel_await_and_drop(expr);
    match expr.kind {
        ExprKind::MethodCall(seg, receiver, _, _) => {
            let method = seg.ident.as_str();
            if method == "flush" && is_std_flush(tcx, typeck, expr) {
                return true;
            }
            if matches!(method, "write_all" | "write" | "write_fmt")
                && is_stdio_ty(tcx, typeck.expr_ty_adjusted(receiver))
            {
                return true;
            }
            if matches!(method, "send" | "try_send")
                && is_channel_sender_ty(tcx, typeck.expr_ty_adjusted(receiver), models)
            {
                return true;
            }
            if method == "set" && is_std_once_cell_ty(tcx, typeck.expr_ty_adjusted(receiver)) {
                return true;
            }
            typeck.hir_owner == expr.hir_id.owner
                && typeck
                    .type_dependent_def_id(expr.hir_id)
                    .is_some_and(|did| {
                        paths::lookup_call(
                            tcx,
                            Some(typeck),
                            did,
                            expr,
                            &models.silent_error.normal_err,
                        )
                        .is_some()
                    })
        }
        ExprKind::Call(callee, args) => fn_def(typeck, callee).is_some_and(|did| {
            (tcx.crate_name(did.krate).as_str() == "js_sys" && tcx.item_name(did).as_str() == "set")
                || is_timeout_on_signal(tcx, typeck, did, args, models)
                || paths::lookup_call(
                    tcx,
                    Some(typeck),
                    did,
                    expr,
                    &models.silent_error.normal_err,
                )
                .is_some()
        }),
        _ => false,
    }
}

/// `flush()` of the standard library writer trait: a best-effort flush.
fn is_std_flush(tcx: TyCtxt<'_>, typeck: &TypeckResults<'_>, call: &Expr<'_>) -> bool {
    typeck.hir_owner == call.hir_id.owner
        && typeck
            .type_dependent_def_id(call.hir_id)
            .is_some_and(|did| STD.contains(&tcx.crate_name(did.krate).as_str()))
}

fn is_stdio_ty<'tcx>(tcx: TyCtxt<'tcx>, ty: Ty<'tcx>) -> bool {
    let ty::Adt(adt, _) = ty.peel_refs().kind() else {
        return false;
    };
    tcx.crate_name(adt.did().krate).as_str() == "std"
        && matches!(
            tcx.item_name(adt.did()).as_str(),
            "Stdout" | "Stderr" | "StdoutLock" | "StderrLock"
        )
}

fn is_channel_sender_ty<'tcx>(tcx: TyCtxt<'tcx>, ty: Ty<'tcx>, models: &ActiveModels) -> bool {
    let ty::Adt(adt, _) = ty.peel_refs().kind() else {
        return false;
    };
    is_channel_crate(tcx.crate_name(adt.did().krate).as_str(), models)
        && matches!(
            tcx.item_name(adt.did()).as_str(),
            "Sender" | "SyncSender" | "UnboundedSender"
        )
}

/// `std::sync::OnceLock::set` / `core::cell::OnceCell::set`: `Err` only means another caller
/// initialized the cell first.
fn is_std_once_cell_ty<'tcx>(tcx: TyCtxt<'tcx>, ty: Ty<'tcx>) -> bool {
    let ty::Adt(adt, _) = ty.peel_refs().kind() else {
        return false;
    };
    STD.contains(&tcx.crate_name(adt.did().krate).as_str())
        && matches!(tcx.item_name(adt.did()).as_str(), "OnceLock" | "OnceCell")
}

/// `tokio::time::timeout(d, notify.notified()).await` / `timeout(d, token.cancelled()).await`:
/// the inner future returns `()` and cannot fail, so `timeout` is purely "wait at most `d`".
fn is_timeout_on_signal<'tcx>(
    tcx: TyCtxt<'tcx>,
    typeck: &TypeckResults<'tcx>,
    did: DefId,
    args: &'tcx [Expr<'tcx>],
    models: &ActiveModels,
) -> bool {
    if paths::lookup_set(tcx, did, &models.time_in_test.timeouts).is_none() {
        return false;
    }
    let Some(mut fut) = args.get(1) else {
        return false;
    };
    loop {
        match fut.kind {
            ExprKind::DropTemps(inner) => fut = inner,
            ExprKind::Block(block, _) if block.stmts.is_empty() => {
                let Some(tail) = block.expr else {
                    return false;
                };
                fut = tail;
            }
            _ => break,
        }
    }
    matches!(fut.kind, ExprKind::MethodCall(..))
        && typeck.hir_owner == fut.hir_id.owner
        && typeck
            .type_dependent_def_id(fut.hir_id)
            .is_some_and(|sig_did| {
                paths::lookup_call(
                    tcx,
                    Some(typeck),
                    sig_did,
                    fut,
                    &models.silent_error.timeout_waits,
                )
                .is_some()
            })
}

/// `handle.abort(); let _ = handle.await;`: awaiting a `tokio::task::JoinHandle` after
/// aborting it on the same path expects cancellation (`JoinError`).
fn aborted_join_handle<'tcx>(
    tcx: TyCtxt<'tcx>,
    stmt: &Stmt<'tcx>,
    expr: &'tcx Expr<'tcx>,
    error: Ty<'tcx>,
) -> bool {
    let ty::Adt(adt, _) = error.kind() else {
        return false;
    };
    if tcx.crate_name(adt.did().krate).as_str() != "tokio"
        || tcx.item_name(adt.did()).as_str() != "JoinError"
    {
        return false;
    }
    let mut awaited = expr;
    while let ExprKind::DropTemps(inner) = awaited.kind {
        awaited = inner;
    }
    if !matches!(
        awaited.kind,
        ExprKind::Match(_, _, MatchSource::AwaitDesugar)
    ) {
        return false;
    }
    let Some(handle) = Place::of(peel_await_and_drop(awaited)).filter(|p| p.fields.is_empty())
    else {
        return false;
    };
    let Node::Block(block) = tcx.parent_hir_node(stmt.hir_id) else {
        return false;
    };
    block
        .stmts
        .iter()
        .take_while(|earlier| earlier.hir_id != stmt.hir_id)
        .any(|earlier| match earlier.kind {
            StmtKind::Semi(call) | StmtKind::Expr(call) => matches!(
                call.kind,
                ExprKind::MethodCall(seg, recv, [], _)
                    if seg.ident.as_str() == "abort"
                        && Place::of(recv).as_ref() == Some(&handle)
            ),
            _ => false,
        })
}

/// A fallback evaluated directly as an argument of a modeled logging macro is
/// diagnostic formatting only and cannot affect program behavior.
fn in_log_macro(tcx: TyCtxt<'_>, hir_id: HirId, models: &ActiveModels) -> bool {
    for (_, node) in tcx.hir_parent_iter(hir_id).take(32) {
        match node {
            Node::Item(_) | Node::ImplItem(_) | Node::TraitItem(_) => return false,
            Node::Expr(parent) => {
                if matches!(parent.kind, ExprKind::Closure(_)) && !parent.span.from_expansion() {
                    return false;
                }
                if from_log_crate(tcx, parent.span, models) {
                    return true;
                }
            }
            _ => {}
        }
    }
    false
}

fn from_log_crate(tcx: TyCtxt<'_>, mut span: Span, models: &ActiveModels) -> bool {
    for _ in 0..16 {
        if !span.from_expansion() {
            return false;
        }
        let expn = span.ctxt().outer_expn_data();
        if let Some(did) = expn.macro_def_id
            && models
                .silent_error
                .log_crates
                .contains(tcx.crate_name(did.krate).as_str())
        {
            return true;
        }
        span = expn.call_site;
    }
    false
}

/// `r.as_ref().map(..).unwrap_or_default()` (or `p.read.as_ref()...`) only borrows the place;
/// when that same place is handled later in the enclosing block (`match p.read`, `r?`,
/// `return r`, ...), its error is not lost.
fn borrowed_result_handled_later<'tcx>(
    tcx: TyCtxt<'tcx>,
    typeck: &TypeckResults<'tcx>,
    expr: &'tcx Expr<'tcx>,
    mut receiver: &'tcx Expr<'tcx>,
) -> bool {
    let mut place = None;
    for _ in 0..8 {
        receiver = peel_await_and_drop(receiver);
        let ExprKind::MethodCall(seg, inner, _, _) = receiver.kind else {
            break;
        };
        let name = seg.ident.as_str();
        if matches!(name, "as_ref" | "as_mut" | "as_deref" | "as_deref_mut")
            && result_err_ty(tcx, typeck.expr_ty_adjusted(inner).peel_refs()).is_some()
        {
            if let Some(found) = Place::of(inner) {
                place = Some(found);
                break;
            }
            receiver = inner;
            continue;
        }
        if matches!(name, "map" | "and_then" | "map_err" | "copied" | "cloned") {
            receiver = inner;
        } else {
            break;
        }
    }
    let Some(place) = place else {
        return false;
    };

    let mut child = expr.hir_id;
    for (parent, node) in tcx.hir_parent_iter(expr.hir_id) {
        match node {
            Node::Block(block) => {
                if let Some(at) = block.stmts.iter().position(|stmt| stmt.hir_id == child) {
                    let mut finder = HandledPlaceUse {
                        tcx,
                        typeck,
                        place: &place,
                        found: false,
                    };
                    for later in &block.stmts[at + 1..] {
                        finder.visit_stmt(later);
                    }
                    if let Some(tail) = block.expr {
                        finder.visit_expr(tail);
                    }
                    if finder.found {
                        return true;
                    }
                }
            }
            Node::Expr(Expr {
                hir_id: closure_id,
                kind: ExprKind::Closure(closure),
                ..
            }) => return borrowed_in_key_extractor(tcx, *closure_id, closure, place.local),
            Node::Item(_) | Node::ImplItem(_) | Node::TraitItem(_) => return false,
            _ => {}
        }
        child = parent;
    }
    false
}

/// A borrowed `Result` inside a read-only key/comparator closure (`sort_by_key`, `min_by_key`,
/// ...) whose base is a parameter of that closure does not discard the error: the collection
/// keeps every `Err` element intact. A fresh fallible call inside the same closure (such as
/// `fs::metadata(p).unwrap_or_default()`) has no parameter-rooted `.as_ref()` place and is still
/// reported.
fn borrowed_in_key_extractor(
    tcx: TyCtxt<'_>,
    closure_id: HirId,
    closure: &rustc_hir::Closure<'_>,
    local: HirId,
) -> bool {
    let params = tcx.hir_body(closure.body).params;
    let mut from_param = false;
    for param in params {
        param.pat.each_binding(|_, id, _, _| {
            if id == local {
                from_param = true;
            }
        });
    }
    if !from_param {
        return false;
    }
    let mut child = closure_id;
    for (parent, node) in tcx.hir_parent_iter(closure_id).take(4) {
        match node {
            Node::Expr(Expr {
                kind: ExprKind::DropTemps(_) | ExprKind::AddrOf(..),
                ..
            }) => {
                child = parent;
            }
            Node::Expr(Expr {
                kind: ExprKind::MethodCall(seg, _, args, _),
                ..
            }) => {
                return args.iter().any(|arg| arg.hir_id == child)
                    && matches!(
                        seg.ident.as_str(),
                        "sort_by_key"
                            | "sort_unstable_by_key"
                            | "sort_by_cached_key"
                            | "sort_by"
                            | "sort_unstable_by"
                            | "min_by_key"
                            | "max_by_key"
                            | "min_by"
                            | "max_by"
                            | "binary_search_by_key"
                            | "binary_search_by"
                            | "partition_point"
                            | "is_sorted_by_key"
                            | "is_sorted_by"
                    );
            }
            _ => return false,
        }
    }
    false
}

struct HandledPlaceUse<'a, 'tcx> {
    tcx: TyCtxt<'tcx>,
    typeck: &'a TypeckResults<'tcx>,
    place: &'a Place,
    found: bool,
}

impl<'tcx> Visitor<'tcx> for HandledPlaceUse<'_, 'tcx> {
    fn visit_expr(&mut self, expr: &'tcx Expr<'tcx>) {
        if self.found {
            return;
        }
        if matches!(expr.kind, ExprKind::Field(..) | ExprKind::Path(..))
            && Place::of(expr).as_ref() == Some(self.place)
            && local_use_handles_result(self.tcx, self.typeck, expr.hir_id)
        {
            self.found = true;
            return;
        }
        intravisit::walk_expr(self, expr);
    }
}

/// Whether a reference to a `Result` local handles or forwards it (not a borrow projection,
/// `is_ok`, `ok()`, `unwrap_or*`, `drop`, `let _ =`, or a silent `Err(_)` arm).
fn local_use_handles_result(tcx: TyCtxt<'_>, typeck: &TypeckResults<'_>, hir_id: HirId) -> bool {
    let mut child = hir_id;
    for (parent, node) in tcx.hir_parent_iter(hir_id).take(8) {
        match node {
            Node::Expr(Expr {
                kind: ExprKind::DropTemps(_) | ExprKind::AddrOf(..),
                ..
            }) => {
                child = parent;
            }
            Node::Expr(expr) => match expr.kind {
                ExprKind::MethodCall(seg, recv, _, _) if recv.hir_id == child => {
                    return !matches!(
                        seg.ident.as_str(),
                        "as_ref"
                            | "as_mut"
                            | "as_deref"
                            | "as_deref_mut"
                            | "is_ok"
                            | "is_ok_and"
                            | "ok"
                            | "unwrap_or"
                            | "unwrap_or_default"
                            | "unwrap_or_else"
                    );
                }
                ExprKind::Call(callee, _) if is_mem_drop(tcx, typeck, callee) => return false,
                ExprKind::Match(scrutinee, arms, MatchSource::Normal)
                    if scrutinee.hir_id == child =>
                {
                    return !arms.iter().any(|arm| silent_err_arm(tcx, arm));
                }
                ExprKind::Let(let_expr) if let_expr.init.hir_id == child => {
                    if let Node::Expr(Expr {
                        kind: ExprKind::If(_, _, None),
                        ..
                    }) = tcx.parent_hir_node(parent)
                    {
                        return !is_variant_pat(let_expr.pat, "Ok");
                    }
                    return true;
                }
                _ => return true,
            },
            Node::LetStmt(local) => {
                let ignored_binding = matches!(
                    local.pat.kind,
                    PatKind::Binding(_, _, ident, None) if ident.as_str().starts_with('_')
                );
                return local.els.is_some()
                    || (!matches!(local.pat.kind, PatKind::Wild) && !ignored_binding);
            }
            Node::Block(block) => return block.expr.is_some_and(|tail| tail.hir_id == child),
            Node::Arm(arm) => return arm.body.hir_id == child,
            Node::Stmt(stmt) => return !matches!(stmt.kind, StmtKind::Semi(_)),
            _ => return false,
        }
    }
    false
}

fn is_benign_fallback_receiver<'tcx>(
    tcx: TyCtxt<'tcx>,
    typeck: &TypeckResults<'tcx>,
    mut expr: &'tcx Expr<'tcx>,
    models: &ActiveModels,
) -> bool {
    for _ in 0..4 {
        expr = peel_await_and_drop(expr);
        match expr.kind {
            ExprKind::MethodCall(seg, receiver, _, _) => {
                let name = seg.ident.as_str();
                if matches!(name, "map" | "and_then" | "map_err") {
                    expr = receiver;
                    continue;
                }
                if let Some(did) = typeck.type_dependent_def_id(expr.hir_id) {
                    if matches!(name, "canonicalize" | "metadata" | "symlink_metadata")
                        && tcx.crate_name(did.krate).as_str() == "std"
                    {
                        return true;
                    }
                    if paths::lookup_call(
                        tcx,
                        Some(typeck),
                        did,
                        expr,
                        &models.silent_error.optional_api,
                    )
                    .is_some()
                    {
                        return true;
                    }
                }
                return false;
            }
            ExprKind::Call(callee, args) => {
                if let Some(did) = fn_def(typeck, callee) {
                    let krate = tcx.crate_name(did.krate);
                    let name = tcx.item_name(did);
                    if krate.as_str() == "std"
                        && matches!(
                            name.as_str(),
                            "available_parallelism"
                                | "canonicalize"
                                | "metadata"
                                | "symlink_metadata"
                        )
                    {
                        return true;
                    }
                    if krate.as_str() == "serde_json"
                        && matches!(name.as_str(), "to_string" | "to_string_pretty" | "to_vec")
                        && args
                            .first()
                            .is_some_and(|arg| is_serde_json_value(tcx, typeck, arg))
                    {
                        return true;
                    }
                    if paths::lookup_call(
                        tcx,
                        Some(typeck),
                        did,
                        expr,
                        &models.silent_error.optional_api,
                    )
                    .is_some()
                    {
                        return true;
                    }
                }
                return false;
            }
            _ => return false,
        }
    }
    false
}

fn is_serde_json_value<'tcx>(
    tcx: TyCtxt<'tcx>,
    typeck: &TypeckResults<'tcx>,
    expr: &'tcx Expr<'tcx>,
) -> bool {
    let ty = typeck.expr_ty_adjusted(expr).peel_refs();
    matches!(
        ty.kind(),
        ty::Adt(adt, _)
            if tcx.crate_name(adt.did().krate).as_str() == "serde_json"
                && tcx.item_name(adt.did()).as_str() == "Value"
    )
}

fn is_error_sentinel_expr(expr: &Expr<'_>) -> bool {
    let ExprKind::Path(ref qpath) = expr.kind else {
        return false;
    };
    last_segment(qpath).is_some_and(|name| {
        let lower = name.to_ascii_lowercase();
        lower.contains("error") || lower.contains("invalid") || lower.contains("unknown")
    })
}

fn last_segment<'a>(qpath: &'a QPath<'a>) -> Option<&'a str> {
    match qpath {
        QPath::Resolved(_, path) => path.segments.last().map(|s| s.ident.as_str()),
        QPath::TypeRelative(_, seg) => Some(seg.ident.as_str()),
    }
}

/// `|_| Err(..)`: the failure of an outer wrapper (a join, a budget) becomes a typed error.
fn closure_returns_err(tcx: TyCtxt<'_>, expr: &Expr<'_>) -> bool {
    let ExprKind::Closure(closure) = expr.kind else {
        return false;
    };
    let mut value = tcx.hir_body(closure.body).value;
    while let ExprKind::Block(block, _) = value.kind {
        match (block.stmts, block.expr) {
            ([], Some(tail)) => value = tail,
            _ => break,
        }
    }
    is_variant_call(value, "Err")
}

/// `|_| ..` or `|_e| ..` where `_e` is not mentioned in the closure's source.
fn closure_ignores_param(tcx: TyCtxt<'_>, expr: &Expr<'_>) -> bool {
    let ExprKind::Closure(closure) = expr.kind else {
        return false;
    };
    let body = tcx.hir_body(closure.body);
    let Some(param) = body.params.first() else {
        return false;
    };
    pat_is_ignored(tcx, param.pat, body.value.span)
}

/// `_`, or a `_`-prefixed binding that the source of `scope` never mentions (a mention inside a
/// macro that expands to nothing still counts as a use).
fn pat_is_ignored(tcx: TyCtxt<'_>, pat: &Pat<'_>, scope: Span) -> bool {
    match pat.kind {
        PatKind::Wild => true,
        PatKind::Binding(_, _, ident, None) => {
            ident.as_str().starts_with('_')
                && !tcx
                    .sess
                    .source_map()
                    .span_to_snippet(scope)
                    .is_ok_and(|text| mentions(&text, ident.as_str()))
        }
        _ => false,
    }
}

fn is_variant_pat(pat: &Pat<'_>, variant: &str) -> bool {
    matches!(pat.kind, PatKind::TupleStruct(ref qpath, ..) if last_segment(qpath) == Some(variant))
}

fn is_variant_call(expr: &Expr<'_>, variant: &str) -> bool {
    matches!(
        expr.kind,
        ExprKind::Call(Expr { kind: ExprKind::Path(qpath), .. }, _) if last_segment(qpath) == Some(variant)
    )
}

/// `Err(_) => {}` / `=> ()` / `=> continue`, and `Err(_) => return Ok(..)` /
/// `return Default::default()`, which turn a failure into success. Judged on the source, so a
/// logging macro that expands to nothing, or a comment stating the intent, makes the arm
/// deliberate.
/// (`Err(_) => return None` is left alone: in a function returning `Option`, `None` already
/// is the failure.)
pub fn silent_err_arm(tcx: TyCtxt<'_>, arm: &Arm<'_>) -> bool {
    if arm.guard.is_some() || !is_variant_pat(arm.pat, "Err") {
        return false;
    }
    let PatKind::TupleStruct(_, [only], _) = arm.pat.kind else {
        return false;
    };
    if !pat_is_ignored(tcx, only, arm.body.span) || arm.body.span.from_expansion() {
        return false;
    }
    let Ok(text) = tcx.sess.source_map().span_to_snippet(arm.body.span) else {
        return false;
    };
    let SplitSource { code, comments } = split_comments(&text);
    if states_intent(&comments) {
        return false;
    }
    let code = code.trim();
    let inner = code
        .strip_prefix('{')
        .and_then(|rest| rest.strip_suffix('}'))
        .unwrap_or(code)
        .trim();
    if matches!(inner, "" | "()" | "{}" | "continue" | "continue;") {
        return true;
    }
    let only_return =
        inner.starts_with("return") && !inner.trim_end_matches(';').contains([';', '!']);
    returned_value(arm.body)
        .filter(|_| only_return)
        .is_some_and(|value| is_variant_call(value, "Ok") || is_default_call(value))
}

/// The value of `return value` when it is the whole arm body.
fn returned_value<'tcx>(body: &'tcx Expr<'tcx>) -> Option<&'tcx Expr<'tcx>> {
    let expr = match body.kind {
        ExprKind::Block(block, _) => match (block.stmts, block.expr) {
            ([], Some(tail)) => tail,
            ([stmt], None) => match stmt.kind {
                StmtKind::Semi(expr) | StmtKind::Expr(expr) => expr,
                _ => return None,
            },
            _ => return None,
        },
        _ => body,
    };
    match expr.kind {
        ExprKind::Ret(Some(value)) => Some(value),
        _ => None,
    }
}

fn is_default_call(expr: &Expr<'_>) -> bool {
    matches!(
        expr.kind,
        ExprKind::Call(Expr { kind: ExprKind::Path(qpath), .. }, [])
            if last_segment(qpath) == Some("default")
    )
}
