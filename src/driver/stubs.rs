//! `fake-implementation` facts: functions whose whole body is a constant "success" value
//! while they ignore parameters, the shape an agent leaves when it "implements" a function
//! with a placeholder.

use std::path::Path;

use rustc_ast::LitKind;
use rustc_attr_ir::{Attribute, AttributeKind};
use rustc_hir::def::{CtorOf, DefKind, Res};
use rustc_hir::def_id::{DefId, LocalDefId};
use rustc_attr_ir::LangItem;
use rustc_hir::{self as hir, Expr, ExprKind, LocalSource, PatKind, QPath, StmtKind};
use rustc_middle::ty::{self, TyCtxt, TypeckResults};
use rustc_span::{ExpnKind, MacroKind, Span, sym};

use korsai::wire::RawStubFn;

use super::keys::KeyBuilder;
use super::tasks::position;

/// Comment text that says the body is a placeholder (matched lowercase).
const MARKERS: [&str; 15] = [
    "in a real implementation",
    "in a real ",
    "in production",
    "would normally",
    "not implemented",
    "not yet implemented",
    "placeholder",
    "simulat",
    "for now",
    "stub",
    "mock",
    "dummy",
    "fake",
    "todo",
    "fixme",
];

/// Comment text that says doing nothing is the point (matched lowercase).
const INTENT: [&str; 6] = [
    "no-op",
    "noop",
    "does nothing",
    "do nothing",
    "nothing to do",
    "intentionally",
];

/// Name words of a type or function that is a deliberate no-op or test double.
const NOOP_WORDS: [&str; 9] = [
    "noop", "nop", "null", "dummy", "mock", "fake", "stub", "disabled", "void",
];

/// Macros whose statements a placeholder body may keep: printing and logging.
const LOG_MACROS: [&str; 11] = [
    "print", "println", "eprint", "eprintln", "dbg", "trace", "debug", "info", "warn", "error",
    "event",
];
const LOG_CRATES: [&str; 6] = ["std", "core", "alloc", "log", "tracing", "tracing_core"];

pub fn collect(tcx: TyCtxt<'_>, keys: &KeyBuilder<'_, '_>, ws_root: &Path) -> Vec<RawStubFn> {
    let mut found = Vec::new();
    for owner in tcx.hir_body_owners() {
        if let Some(stub) = stub(tcx, keys, ws_root, owner) {
            found.push(stub);
        }
    }
    found
}

fn stub(tcx: TyCtxt<'_>, keys: &KeyBuilder<'_, '_>, ws_root: &Path, owner: LocalDefId) -> Option<RawStubFn> {
    let did = owner.to_def_id();
    let kind = tcx.def_kind(did);
    if !matches!(kind, DefKind::Fn | DefKind::AssocFn) || tcx.def_span(did).from_expansion() {
        return None;
    }
    let item = keys.key_for_def(did)?;
    let (trait_impl, foreign_trait) = trait_of(tcx, keys, did)?;
    let body = tcx.hir_body_owned_by(owner);
    let has_self = kind == DefKind::AssocFn && tcx.associated_item(did).is_method();
    let params: Vec<&hir::Param<'_>> = body.params.iter().skip(usize::from(has_self)).collect();
    if params.is_empty() {
        return None;
    }
    let typeck = tcx.typeck(owner);
    let value = constant_body(tcx, typeck, body.value, tcx.asyncness(did).is_async())?;
    let source_map = tcx.sess.source_map();
    let returns = source_map
        .span_to_snippet(value.span.source_callsite())
        .map_or_else(|_| "constant".to_owned(), |text| collapse(&text));
    let unused = params
        .iter()
        .map(|param| match param.pat.kind {
            PatKind::Binding(_, _, ident, None) => ident.to_string(),
            // A destructured parameter, as written (`(a, b)`, `Point { x, y }`).
            _ => source_map
                .span_to_snippet(param.pat.span)
                .map_or_else(|_| "_".to_owned(), |text| collapse(&text)),
        })
        .collect();

    let hir_id = tcx.local_def_id_to_hir_id(owner);
    let comments = comments_around(tcx, tcx.hir_span_with_body(hir_id));
    let marker = comments
        .iter()
        .find(|line| MARKERS.iter().any(|marker| line.to_lowercase().contains(marker)))
        .map(|line| line.chars().take(100).collect::<String>());
    if marker.is_none() && (is_deliberate(tcx, did, &comments) || is_cfg_gated(tcx, owner)) {
        return None;
    }
    let (file, line, column) = position(tcx, ws_root, tcx.def_ident_span(did)?)?;
    Some(RawStubFn {
        file,
        line,
        column,
        module: keys.module_path(did),
        item,
        returns,
        unused,
        marker,
        trait_impl,
        foreign_trait,
    })
}

/// `(trait_impl, foreign_trait)` for a function, or `None` when the rule never judges it: a
/// trait's default method, an impl of a trait method that already has a default body, or a
/// trait impl for a type that is not a struct, enum or union (`()`, `!`, `u8`).
fn trait_of(tcx: TyCtxt<'_>, keys: &KeyBuilder<'_, '_>, did: DefId) -> Option<(bool, bool)> {
    let Some(parent) = tcx.opt_parent(did) else {
        return Some((false, false));
    };
    match tcx.def_kind(parent) {
        DefKind::Trait => None,
        DefKind::Impl { of_trait: true } => {
            let trait_item = tcx.trait_item_of(did)?;
            // `impl FromArgMatches for ()`, `impl Subcommand for !`: nothing to do there.
            let self_ty = tcx.type_of(parent).instantiate_identity().skip_normalization();
            if tcx.defaultness(trait_item).has_value() || !matches!(self_ty.peel_refs().kind(), ty::Adt(..)) {
                return None;
            }
            Some((true, !keys.is_workspace_def(trait_item)))
        }
        _ => Some((false, false)),
    }
}

/// The constant a function body evaluates to, ignoring `let _ = param;`, `_ = param;` and
/// logging statements; `None` when the body does anything else.
fn constant_body<'tcx>(
    tcx: TyCtxt<'tcx>,
    typeck: &'tcx TypeckResults<'tcx>,
    mut expr: &'tcx Expr<'tcx>,
    mut in_async_fn: bool,
) -> Option<&'tcx Expr<'tcx>> {
    loop {
        expr = match expr.kind {
            ExprKind::Block(block, None) => {
                let (last, rest) = match (block.expr, block.stmts.split_last()) {
                    (None, Some((last, rest))) => match last.kind {
                        StmtKind::Semi(Expr {
                            kind: ExprKind::Ret(Some(value)),
                            ..
                        }) => (*value, rest),
                        _ => (block.expr?, block.stmts),
                    },
                    _ => (block.expr?, block.stmts),
                };
                if !rest.iter().all(|stmt| is_ignorable(tcx, stmt)) {
                    return None;
                }
                last
            }
            ExprKind::DropTemps(inner) | ExprKind::Ret(Some(inner)) => inner,
            ExprKind::Closure(closure) if in_async_fn => {
                in_async_fn = false;
                tcx.hir_body(closure.body).value
            }
            _ => return is_constant(tcx, typeck, expr, false).then_some(expr),
        };
    }
}

fn is_ignorable(tcx: TyCtxt<'_>, stmt: &hir::Stmt<'_>) -> bool {
    match stmt.kind {
        StmtKind::Let(local) => {
            matches!(local.source, LocalSource::AsyncFn)
                || (matches!(local.pat.kind, PatKind::Wild)
                    && local.init.is_some_and(is_local_path))
        }
        StmtKind::Item(_) => true,
        StmtKind::Semi(expr) | StmtKind::Expr(expr) => {
            is_log_macro(tcx, expr.span)
                || matches!(expr.kind, ExprKind::Block(block, None)
                    if block.expr.is_none() && block.stmts.iter().all(|stmt| is_ignorable(tcx, stmt)))
        }
    }
}

/// `x`, `&x`, `(x, y)`: naming parameters only to mark them used.
fn is_local_path(expr: &Expr<'_>) -> bool {
    match expr.kind {
        ExprKind::Path(QPath::Resolved(None, path)) => matches!(path.res, Res::Local(_)),
        ExprKind::AddrOf(_, _, inner) => is_local_path(inner),
        ExprKind::Tup(parts) => parts.iter().all(is_local_path),
        _ => false,
    }
}

fn is_log_macro(tcx: TyCtxt<'_>, span: Span) -> bool {
    span.macro_backtrace().any(|expn| {
        matches!(expn.kind, ExpnKind::Macro(MacroKind::Bang, name) if LOG_MACROS.contains(&name.as_str()))
            && expn
                .macro_def_id
                .is_some_and(|did| LOG_CRATES.contains(&tcx.crate_name(did.krate).as_str()))
    })
}

/// `Ok(())`, `Ok(Vec::new())`, `Ok(vec![])`, `Ok(Default::default())`, `Ok(String::new())`,
/// `Ok(None)`, `Ok(0)`, `Ok(true)`, and bare `Default::default()`, `Vec::new()`,
/// `String::new()`, `None`, `true`, `false`, `0` or `""`.
fn is_constant<'tcx>(
    tcx: TyCtxt<'tcx>,
    typeck: &'tcx TypeckResults<'tcx>,
    expr: &'tcx Expr<'tcx>,
    in_ok: bool,
) -> bool {
    match expr.kind {
        ExprKind::Lit(lit) => match lit.node {
            LitKind::Bool(value) => value || !in_ok,
            LitKind::Int(value, _) => value.get() == 0,
            LitKind::Str(text, _) => !in_ok && text.is_empty(),
            _ => false,
        },
        ExprKind::Tup([]) => in_ok,
        ExprKind::Path(ref qpath) => {
            ctor_of(typeck, qpath, expr.hir_id).is_some_and(|ctor| tcx.is_lang_item(tcx.parent(ctor), LangItem::OptionNone))
        }
        ExprKind::Call(callee, args) => {
            let ExprKind::Path(ref qpath) = callee.kind else {
                return false;
            };
            match args {
                [] => typeck
                    .qpath_res(qpath, callee.hir_id)
                    .opt_def_id()
                    .is_some_and(|did| is_empty_constructor(tcx, did)),
                [inner] if !in_ok => {
                    ctor_of(typeck, qpath, callee.hir_id)
                        .is_some_and(|ctor| tcx.is_lang_item(tcx.parent(ctor), LangItem::ResultOk))
                        && is_constant(tcx, typeck, inner, true)
                }
                _ => false,
            }
        }
        ExprKind::Block(block, None) if block.stmts.is_empty() => {
            block.expr.is_some_and(|inner| is_constant(tcx, typeck, inner, in_ok))
        }
        ExprKind::DropTemps(inner) => is_constant(tcx, typeck, inner, in_ok),
        _ => false,
    }
}

fn ctor_of(typeck: &TypeckResults<'_>, qpath: &QPath<'_>, hir_id: hir::HirId) -> Option<DefId> {
    match typeck.qpath_res(qpath, hir_id) {
        Res::Def(DefKind::Ctor(CtorOf::Variant, _), ctor) => Some(ctor),
        _ => None,
    }
}

/// `Default::default` (or an impl of it), `Vec::new`, `String::new`.
fn is_empty_constructor(tcx: TyCtxt<'_>, did: DefId) -> bool {
    let trait_did = tcx
        .trait_of_assoc(did)
        .or_else(|| tcx.trait_item_of(did).and_then(|item| tcx.trait_of_assoc(item)));
    if trait_did.is_some_and(|trait_did| tcx.is_diagnostic_item(sym::Default, trait_did)) {
        return true;
    }
    if tcx.item_name(did) != sym::new {
        return false;
    }
    let Some(parent) = tcx.opt_parent(did).filter(|&p| matches!(tcx.def_kind(p), DefKind::Impl { .. })) else {
        return false;
    };
    let self_ty = tcx.type_of(parent).instantiate_identity().skip_normalization();
    matches!(self_ty.kind(), ty::Adt(adt, _)
        if tcx.is_diagnostic_item(sym::Vec, adt.did()) || tcx.is_lang_item(adt.did(), LangItem::String))
}

/// A no-op by design: the function, its `impl` self type or its trait is named like a
/// no-op or test double (`NoopSink`, `MockStore`, `null_writer`), or a comment on the
/// function or on the type says it does nothing on purpose.
fn is_deliberate(tcx: TyCtxt<'_>, did: DefId, comments: &[String]) -> bool {
    if says_intent(comments) {
        return true;
    }
    let mut names = vec![tcx.item_name(did).as_str().to_owned()];
    if let Some(parent) = tcx.opt_parent(did)
        && matches!(tcx.def_kind(parent), DefKind::Impl { .. })
    {
        let self_ty = tcx.type_of(parent).instantiate_identity().skip_normalization();
        if let ty::Adt(adt, _) = self_ty.kind() {
            names.push(tcx.item_name(adt.did()).as_str().to_owned());
            if let Some(local) = adt.did().as_local()
                && says_intent(&comments_around(tcx, tcx.def_span(local)))
            {
                return true;
            }
        }
    }
    names.iter().any(|name| is_noop_name(name))
}

/// `NoopSink`, `NoOpSink`, `null_writer`, `MockStore`: split into lowercase words.
fn is_noop_name(name: &str) -> bool {
    let mut words: Vec<String> = Vec::new();
    let mut current = String::new();
    let mut previous_lower = false;
    for ch in name.chars() {
        if (ch == '_' || (ch.is_uppercase() && previous_lower)) && !current.is_empty() {
            words.push(std::mem::take(&mut current));
        }
        previous_lower = ch.is_lowercase() || ch.is_ascii_digit();
        if ch != '_' {
            current.extend(ch.to_lowercase());
        }
    }
    words.push(current);
    words.iter().any(|word| NOOP_WORDS.contains(&word.as_str()))
        || words.windows(2).any(|pair| pair[0] == "no" && pair[1] == "op")
}

/// A function compiled for one `cfg` only (`#[cfg(not(unix))]` on it, its `impl` or a module
/// above it): a platform fallback that has nothing to do there.
fn is_cfg_gated(tcx: TyCtxt<'_>, owner: LocalDefId) -> bool {
    let mut cursor = Some(owner);
    while let Some(local) = cursor {
        let attrs = tcx.hir_attrs(tcx.local_def_id_to_hir_id(local));
        if attrs
            .iter()
            .any(|attr| matches!(attr, Attribute::Parsed(AttributeKind::CfgTrace(_))))
        {
            return true;
        }
        cursor = tcx.opt_local_parent(local);
    }
    false
}

fn says_intent(comments: &[String]) -> bool {
    comments.iter().any(|line| {
        let line = line.to_lowercase();
        INTENT.iter().any(|intent| line.contains(intent))
    })
}

/// The comments inside `span` and in the comment and attribute lines right above it, one
/// trimmed line each.
fn comments_around(tcx: TyCtxt<'_>, span: Span) -> Vec<String> {
    let source_map = tcx.sess.source_map();
    let span = span.source_callsite();
    let lo = source_map.lookup_char_pos(span.lo());
    let hi = source_map.lookup_char_pos(span.hi());
    let Some(src) = lo.file.src.as_deref() else {
        return Vec::new();
    };
    let lines: Vec<&str> = src.lines().collect();
    let mut first = lo.line.saturating_sub(1);
    while first > 0 {
        let above = lines.get(first - 1).map_or("", |line| line.trim_start());
        if above.starts_with("//") || above.starts_with("#[") || above.starts_with("/*") || above.starts_with('*') {
            first -= 1;
        } else {
            break;
        }
    }
    let last = hi.line.min(lines.len());
    lines
        .get(first..last)
        .unwrap_or_default()
        .iter()
        .filter_map(|line| {
            let trimmed = line.trim_start();
            if trimmed.starts_with("/*") || trimmed.starts_with('*') {
                Some(trimmed)
            } else {
                line.find("//").map(|at| &line[at..])
            }
        })
        .map(|comment| comment.trim_start_matches(['/', '*', '!']).trim().to_owned())
        .collect()
}

fn collapse(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}
