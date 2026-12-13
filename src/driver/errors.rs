extern crate rustc_lint_defs;

use rustc_attr_ir::{Attribute, AttributeKind};
use rustc_hir::def::{DefKind, Res};
use rustc_hir::def_id::{DefId, LocalDefId};
use rustc_hir::{
    Arm, Expr, ExprKind, Item, ItemKind, MatchSource, Node, Pat, PatKind, QPath, Stmt, StmtKind,
};
use rustc_lint_defs::Level;
use rustc_lint_defs::builtin::DEAD_CODE;
use rustc_middle::lint::LintLevelSource;
use rustc_middle::ty::{self, GenericArgKind, Ty, TyCtxt, TypeckResults};
use rustc_span::{ExpnKind, MacroKind, Span, Symbol, sym};
use rustc_structures::CrateType;

pub fn is_proc_macro_crate(tcx: TyCtxt<'_>) -> bool {
    tcx.crate_types().contains(&CrateType::ProcMacro)
}

pub fn is_drop_impl(tcx: TyCtxt<'_>, impl_did: DefId) -> bool {
    let Some(tr) = tcx.impl_opt_trait_ref(impl_did) else {
        return false;
    };
    let trait_did = tr.instantiate_identity().skip_normalization().def_id;
    tcx.lang_items().drop_trait() == Some(trait_did)
}

pub fn has_unjustified_allow_dead_code(tcx: TyCtxt<'_>, local_did: LocalDefId) -> bool {
    dead_code_suppression(tcx, local_did) == DeadCodeSuppression::Bare
}

pub fn has_justified_allow_dead_code(tcx: TyCtxt<'_>, local_did: LocalDefId) -> bool {
    matches!(
        dead_code_suppression(tcx, local_did),
        DeadCodeSuppression::Justified | DeadCodeSuppression::CrateRoot { .. }
    )
}

/// The crate-root `#![allow(..)]` without a reason that silences `dead_code` at this item, as the
/// attribute's span and the lint name it allows (`dead_code`, `unused`, `warnings`).
pub fn crate_root_dead_code_allow(tcx: TyCtxt<'_>, local_did: LocalDefId) -> Option<(Span, String)> {
    match dead_code_suppression(tcx, local_did) {
        DeadCodeSuppression::CrateRoot { span, lint } => Some((span, lint.as_str().to_owned())),
        _ => None,
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum DeadCodeSuppression {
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

/// Classifies the effective `dead_code` level at an item, the way the compiler resolves it.
fn dead_code_suppression(tcx: TyCtxt<'_>, local_did: LocalDefId) -> DeadCodeSuppression {
    let hir_id = tcx.local_def_id_to_hir_id(local_did);
    let spec = tcx.lint_level_spec_at_node(DEAD_CODE, hir_id);
    if !matches!(spec.level(), Level::Allow | Level::Expect) {
        return DeadCodeSuppression::None;
    }
    let (span, reason, lint) = match spec.src {
        LintLevelSource::Default => return DeadCodeSuppression::None,
        LintLevelSource::CommandLine(..) => return DeadCodeSuppression::Justified,
        LintLevelSource::Node { span, reason, name } => (span, reason, name.name),
    };
    if reason.is_some() {
        return DeadCodeSuppression::Justified;
    }
    let holder = std::iter::once(hir_id)
        .chain(tcx.hir_parent_id_iter(hir_id))
        .find(|&id| declares_lint_at(tcx.hir_attrs(id), span));
    let Some(holder) = holder else {
        // The level comes from an attribute we cannot place (e.g. one a macro wrote).
        return DeadCodeSuppression::Justified;
    };
    let attrs = tcx.hir_attrs(holder);
    let crate_root = matches!(tcx.hir_node(holder), Node::Crate(_));
    let module_level = matches!(
        tcx.hir_node(holder),
        Node::Item(Item { kind: ItemKind::Mod(..), .. })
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

fn declares_lint_at(attrs: &[Attribute], span: Span) -> bool {
    attrs.iter().any(|attr| match attr {
        Attribute::Parsed(AttributeKind::LintCheck(checks)) => {
            checks.iter().any(|check| check.lint_span == span)
        }
        _ => false,
    })
}

/// Whether the item is gated by `#[cfg(..)]`.
fn has_cfg_attr(attrs: &[Attribute]) -> bool {
    attrs
        .iter()
        .any(|attr| matches!(attr, Attribute::Parsed(AttributeKind::CfgTrace(_))))
}

pub fn is_entry_or_ffi(
    tcx: TyCtxt<'_>,
    local_did: LocalDefId,
    is_extern_abi: bool,
    name: &str,
    span: Span,
) -> bool {
    if is_extern_abi || name == "main" || span_from_ffi_attr_macro(tcx, span) {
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
        Attribute::Tool { item, .. } => item.path.segments.last().is_some_and(|seg| {
            matches!(
                seg.as_str(),
                "wasm_bindgen" | "command" | "napi" | "pyfunction" | "pymethods" | "ctor" | "dtor"
            )
        }),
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
            && matches!(
                name.as_str(),
                "wasm_bindgen" | "command" | "napi" | "pyfunction" | "pymethods" | "ctor" | "dtor"
            )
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
    if is_async
        && let Some(future_out) = async_output_ty(tcx, output)
    {
        output = future_out;
    }
    let Some(err_ty) = result_err_ty(tcx, output) else {
        return false;
    };
    is_string_type(tcx, err_ty)
}

fn async_output_ty<'tcx>(tcx: TyCtxt<'tcx>, ty: Ty<'tcx>) -> Option<Ty<'tcx>> {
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

fn is_string_type<'tcx>(tcx: TyCtxt<'tcx>, ty: Ty<'tcx>) -> bool {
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
                return args.iter().any(|arg| {
                    matches!(arg.kind(), GenericArgKind::Type(inner) if matches!(inner.kind(), ty::Str))
                });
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
    let mut ty_args = args.iter().filter_map(|arg| match arg.kind() {
        GenericArgKind::Type(t) => Some(t),
        _ => None,
    });
    let _ok = ty_args.next()?;
    ty_args.next()
}

pub fn is_ignored_err_type<'tcx>(tcx: TyCtxt<'tcx>, err_ty: Ty<'tcx>) -> bool {
    match err_ty.kind() {
        ty::Never | ty::Int(_) | ty::Uint(_) | ty::Bool => true,
        ty::Adt(adt, _) => {
            let krate = tcx.crate_name(adt.did().krate);
            let name = tcx.item_name(adt.did());
            (krate.as_str() == "core" && name.as_str() == "Infallible")
                || matches!(
                    name.as_str(),
                    "StripPrefixError"
                        | "VarError"
                        | "TryFromIntError"
                        | "AccessError"
                        | "SendError"
                        | "TrySendError"
                )
                || (matches!(krate.as_str(), "core" | "std")
                    && name.as_str() == "Error"
                    && is_fmt_error(tcx, adt.did()))
        }
        _ => false,
    }
}

fn is_fmt_error(tcx: TyCtxt<'_>, def_id: DefId) -> bool {
    let mut cursor = tcx.opt_parent(def_id);
    while let Some(parent) = cursor {
        if matches!(tcx.def_kind(parent), DefKind::Mod)
            && !parent.is_crate_root()
            && tcx.item_name(parent).as_str() == "fmt"
        {
            return true;
        }
        cursor = tcx.opt_parent(parent);
    }
    false
}

/// Checks statements for `let _ = result_expr;` and `result_expr.ok();`.
pub fn check_stmt<'tcx>(
    tcx: TyCtxt<'tcx>,
    typeck: &TypeckResults<'tcx>,
    stmt: &'tcx Stmt<'tcx>,
) -> Option<&'static str> {
    if stmt.span.from_expansion() {
        return None;
    }
    match stmt.kind {
        StmtKind::Let(local) => {
            if matches!(local.pat.kind, PatKind::Wild)
                && let Some(init) = local.init
                && !init.span.from_expansion()
                && let Some(err_ty) = result_err_ty(tcx, typeck.expr_ty_adjusted(init))
                && !is_ignored_err_type(tcx, err_ty)
                && !is_benign_discarded_expr(tcx, typeck, init)
            {
                return Some("let _ = <Result>");
            }
        }
        StmtKind::Semi(expr) => {
            if let ExprKind::MethodCall(seg, receiver, args, _) = expr.kind
                && seg.ident.as_str() == "ok"
                && args.is_empty()
                && let Some(err_ty) = result_err_ty(tcx, typeck.expr_ty_adjusted(receiver))
                && !is_ignored_err_type(tcx, err_ty)
                && !is_benign_discarded_expr(tcx, typeck, receiver)
            {
                return Some("Result::ok() discarded");
            }
        }
        _ => {}
    }
    None
}

/// Checks expressions for `Result::unwrap_or[_default|_else(|_| ...)]` and silent `Err(_) => {}` arms.
pub fn check_expr<'tcx>(
    tcx: TyCtxt<'tcx>,
    typeck: &TypeckResults<'tcx>,
    expr: &'tcx Expr<'tcx>,
) -> Option<&'static str> {
    if expr.span.from_expansion() {
        return None;
    }
    match expr.kind {
        ExprKind::MethodCall(seg, receiver, args, _) => {
            let name = seg.ident.as_str();
            if !matches!(name, "unwrap_or_default" | "unwrap_or" | "unwrap_or_else") {
                return None;
            }
            let err_ty = result_err_ty(tcx, typeck.expr_ty_adjusted(receiver))?;
            if is_ignored_err_type(tcx, err_ty)
                || is_benign_fallback_receiver(tcx, typeck, receiver)
            {
                return None;
            }
            match name {
                "unwrap_or_default" => Some("Result::unwrap_or_default()"),
                "unwrap_or" => {
                    if err_ty.is_unit()
                        && args.first().is_some_and(|arg| is_error_sentinel_expr(arg))
                    {
                        return None;
                    }
                    Some("Result::unwrap_or()")
                }
                "unwrap_or_else" => {
                    let arg = args.first()?;
                    if closure_ignores_param(tcx, arg) {
                        Some("Result::unwrap_or_else(|_| ...)")
                    } else {
                        None
                    }
                }
                _ => None,
            }
        }
        ExprKind::Match(scrutinee, arms, MatchSource::Normal) => {
            let err_ty = result_err_ty(tcx, typeck.expr_ty_adjusted(scrutinee))?;
            if is_ignored_err_type(tcx, err_ty) {
                return None;
            }
            if arms.iter().any(is_silent_err_arm) {
                return Some("Err(_) => {}");
            }
            None
        }
        _ => None,
    }
}

fn peel_await_and_drop<'tcx>(mut expr: &'tcx Expr<'tcx>) -> &'tcx Expr<'tcx> {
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

fn is_benign_discarded_expr<'tcx>(
    tcx: TyCtxt<'tcx>,
    typeck: &TypeckResults<'tcx>,
    expr: &'tcx Expr<'tcx>,
) -> bool {
    let expr = peel_await_and_drop(expr);
    match expr.kind {
        ExprKind::MethodCall(seg, receiver, _, _) => {
            let method = seg.ident.as_str();
            if method == "flush" {
                return true;
            }
            if matches!(method, "write_all" | "write" | "write_fmt") {
                return is_stdio_ty(tcx, typeck.expr_ty_adjusted(receiver));
            }
            if matches!(method, "send" | "try_send") {
                return is_channel_sender_ty(tcx, typeck.expr_ty_adjusted(receiver));
            }
            false
        }
        ExprKind::Call(callee, _) => {
            if let ExprKind::Path(ref qpath) = callee.kind
                && typeck.hir_owner == callee.hir_id.owner
                && let Res::Def(DefKind::Fn | DefKind::AssocFn, did) =
                    typeck.qpath_res(qpath, callee.hir_id)
            {
                let krate = tcx.crate_name(did.krate);
                let name = tcx.item_name(did);
                if krate.as_str() == "js_sys" && name.as_str() == "set" {
                    return true;
                }
            }
            false
        }
        _ => false,
    }
}

fn is_stdio_ty<'tcx>(tcx: TyCtxt<'tcx>, mut ty: Ty<'tcx>) -> bool {
    while let ty::Ref(_, inner, _) = ty.kind() {
        ty = inner;
    }
    let ty::Adt(adt, _) = ty.kind() else {
        return false;
    };
    tcx.crate_name(adt.did().krate).as_str() == "std"
        && matches!(
            tcx.item_name(adt.did()).as_str(),
            "Stdout" | "Stderr" | "StdoutLock" | "StderrLock"
        )
}

fn is_channel_sender_ty<'tcx>(tcx: TyCtxt<'tcx>, mut ty: Ty<'tcx>) -> bool {
    while let ty::Ref(_, inner, _) = ty.kind() {
        ty = inner;
    }
    let ty::Adt(adt, _) = ty.kind() else {
        return false;
    };
    matches!(
        tcx.item_name(adt.did()).as_str(),
        "Sender" | "SyncSender" | "UnboundedSender"
    )
}

fn is_benign_fallback_receiver<'tcx>(
    tcx: TyCtxt<'tcx>,
    typeck: &TypeckResults<'tcx>,
    mut expr: &'tcx Expr<'tcx>,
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
                if matches!(name, "canonicalize" | "metadata" | "symlink_metadata")
                    && let Some(did) = typeck.type_dependent_def_id(expr.hir_id)
                    && tcx.crate_name(did.krate).as_str() == "std"
                {
                    return true;
                }
                return false;
            }
            ExprKind::Call(callee, args) => {
                if let ExprKind::Path(ref qpath) = callee.kind
                    && typeck.hir_owner == callee.hir_id.owner
                    && let Res::Def(DefKind::Fn | DefKind::AssocFn, did) =
                        typeck.qpath_res(qpath, callee.hir_id)
                {
                    let krate = tcx.crate_name(did.krate);
                    let name = tcx.item_name(did);
                    if krate.as_str() == "std"
                        && matches!(
                            name.as_str(),
                            "available_parallelism" | "canonicalize" | "metadata" | "symlink_metadata"
                        )
                    {
                        return true;
                    }
                    if krate.as_str() == "serde_json"
                        && matches!(name.as_str(), "to_string" | "to_string_pretty" | "to_vec")
                        && args.first().is_some_and(|arg| is_serde_json_value(tcx, typeck, arg))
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
    let mut ty = typeck.expr_ty_adjusted(expr);
    while let ty::Ref(_, inner, _) = ty.kind() {
        ty = inner;
    }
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
    let seg = match qpath {
        QPath::Resolved(_, path) => path.segments.last().map(|s| s.ident.as_str()),
        QPath::TypeRelative(_, seg) => Some(seg.ident.as_str()),
    };
    seg.is_some_and(|name| {
        let lower = name.to_ascii_lowercase();
        lower.contains("error") || lower.contains("invalid") || lower.contains("unknown")
    })
}

fn closure_ignores_param(tcx: TyCtxt<'_>, expr: &Expr<'_>) -> bool {
    let ExprKind::Closure(closure) = expr.kind else {
        return false;
    };
    let body = tcx.hir_body(closure.body);
    let Some(param) = body.params.first() else {
        return false;
    };
    pat_is_ignored(param.pat)
}

fn pat_is_ignored(pat: &Pat<'_>) -> bool {
    match pat.kind {
        PatKind::Wild => true,
        PatKind::Binding(_, _, ident, None) => ident.as_str().starts_with('_'),
        _ => false,
    }
}

fn is_silent_err_arm(arm: &Arm<'_>) -> bool {
    if arm.guard.is_some() {
        return false;
    }
    let PatKind::TupleStruct(ref qpath, subpats, _) = arm.pat.kind else {
        return false;
    };
    let is_err = match qpath {
        QPath::Resolved(_, path) => path.segments.last().is_some_and(|s| s.ident.as_str() == "Err"),
        QPath::TypeRelative(_, seg) => seg.ident.as_str() == "Err",
    };
    if !is_err || !matches!(subpats, [only] if pat_is_ignored(only)) {
        return false;
    }
    is_empty_or_noop_expr(arm.body)
}

fn is_empty_or_noop_expr(expr: &Expr<'_>) -> bool {
    match expr.kind {
        ExprKind::Tup([]) | ExprKind::Continue(_) => true,
        ExprKind::Block(block, _) => {
            block.stmts.is_empty()
                && block
                    .expr
                    .is_none_or(|tail| matches!(tail.kind, ExprKind::Tup([]) | ExprKind::Continue(_)))
        }
        _ => false,
    }
}
