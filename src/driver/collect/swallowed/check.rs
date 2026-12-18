//! Statement and expression heuristics for `silent-error`: discarding `Result`s via `let _`,
//! unused `_x`, `drop()`, `.ok()`, `unwrap_or*`, silent `Err(_)` arms, and `if let Ok(..)`
//! without `else`.

use rustc_attr_ir::LangItem;
use rustc_hir::def::{DefKind, Res};
use rustc_hir::intravisit::{self, Visitor};
use rustc_hir::{
    Arm, Block, BodyId, Expr, ExprKind, HirId, MatchSource, Node, Pat, PatKind, QPath, Stmt,
    StmtKind,
};
use rustc_middle::hir::nested_filter;
use rustc_middle::ty::{self, Ty, TyCtxt, TypeckResults};
use rustc_span::{Span, sym};

use korsai::models::schema::ActiveModels;

use crate::errors::{
    self, LogFilter, builds_errors, closure_logs, explained_by_comment, in_module,
    is_benign_discarded_expr, is_ignored_err_type, logged_result, result_err_ty, states_intent,
};
use crate::files::{SplitSource, split_comments};
use crate::panics::places::Place;
use crate::{hir_util, paths};

/// Checks statements for `let _ = result_expr;`, `let _x = result_expr;` with `_x` never used,
/// `drop(result_expr);` and `result_expr.ok();`. Gives the error type discarded.
pub fn check_stmt<'tcx>(
    tcx: TyCtxt<'tcx>,
    typeck: &'tcx TypeckResults<'tcx>,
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
    typeck: &'tcx TypeckResults<'tcx>,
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
    typeck: &'tcx TypeckResults<'tcx>,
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
    typeck: &'tcx TypeckResults<'tcx>,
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
    typeck: &'tcx TypeckResults<'tcx>,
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
                    !(hir_util::is_lang_ctor(tcx, typeck, arg, LangItem::ResultErr)
                        || (err_ty.is_unit() && is_error_sentinel_expr(arg)))
                }
                "unwrap_or_else" => {
                    let arg = args.first()?;
                    closure_ignores_param(tcx, arg) && !closure_returns_err(tcx, typeck, arg)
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
                .any(|arm| silent_err_arm(tcx, typeck, arm))
                .then_some(err_ty)
        }
        ExprKind::If(cond, _, None) => {
            let ExprKind::Let(let_expr) = cond.kind else {
                return None;
            };
            let init = hir_util::peel_await_and_drop(let_expr.init);
            // `if let Some(g) = m.lock().ok()` drops a `PoisonError` just like `if let Ok(g)`.
            let (variant, init, via_ok) = match init.kind {
                ExprKind::MethodCall(seg, receiver, [], _)
                    if seg.ident.as_str() == "ok"
                        && hir_util::is_variant_pat(
                            tcx,
                            typeck,
                            let_expr.pat,
                            LangItem::OptionSome,
                        ) =>
                {
                    (LangItem::OptionSome, receiver, true)
                }
                _ => (LangItem::ResultOk, let_expr.init, false),
            };
            if !hir_util::is_variant_pat(tcx, typeck, let_expr.pat, variant)
                || !matches!(
                    hir_util::peel_await_and_drop(init).kind,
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
fn is_deliberate<'tcx>(
    tcx: TyCtxt<'tcx>,
    typeck: &TypeckResults<'tcx>,
    hir_id: HirId,
    span: Span,
    models: &ActiveModels,
) -> bool {
    explained_by_comment(tcx, span)
        || on_error_path(tcx, typeck, hir_id)
        || builds_errors(tcx, typeck.hir_owner.def_id, models)
}

/// Cleanup whose failure is dropped because the block is about to return another error
/// (`let _ = self.resolve_pending(m); return Err(..)`), or inside an error handler closure
/// (`.inspect_err(|_| { let _ = rollback(); })`).
fn on_error_path<'tcx>(tcx: TyCtxt<'tcx>, typeck: &TypeckResults<'tcx>, hir_id: HirId) -> bool {
    let mut child = hir_id;
    let mut innermost_block = true;
    for (parent, node) in tcx.hir_parent_iter(hir_id).take(16) {
        match node {
            Node::Block(block) if innermost_block => {
                innermost_block = false;
                if returns_err_after(tcx, typeck, block, child) {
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

fn returns_err_after<'tcx>(
    tcx: TyCtxt<'tcx>,
    typeck: &TypeckResults<'tcx>,
    block: &Block<'_>,
    child: HirId,
) -> bool {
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
        ExprKind::Ret(Some(value)) => {
            hir_util::is_lang_ctor(tcx, typeck, value, LangItem::ResultErr)
        }
        _ => hir_util::is_lang_ctor(tcx, typeck, expr, LangItem::ResultErr),
    })
}

/// `std::sync::PoisonError`: another holder panicked under the lock, so the data it guards may be
/// half updated. `try_lock` reports `TryLockError`, whose `WouldBlock` is a normal outcome.
fn is_poison_error<'tcx>(tcx: TyCtxt<'tcx>, ty: Ty<'tcx>) -> bool {
    let ty::Adt(adt, _) = ty.kind() else {
        return false;
    };
    paths::is_std_crate(tcx, adt.did().krate) && tcx.item_name(adt.did()).as_str() == "PoisonError"
}

/// `std::io::Error`, the standard parse errors, and modeled third-party I/O, network, database and
/// parse errors: the failures an `if let Ok(..)` without `else` hides from the user.
fn is_io_or_parse_error<'tcx>(tcx: TyCtxt<'tcx>, ty: Ty<'tcx>, models: &ActiveModels) -> bool {
    let ty::Adt(adt, _) = ty.kind() else {
        return false;
    };
    let name = tcx.item_name(adt.did());
    let name = name.as_str();
    if paths::is_std_crate(tcx, adt.did().krate) {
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

/// `if let Ok(entries) = fs::read_dir(dir) { .. }`: walk what exists; a missing directory
/// means there is nothing to do.
fn lists_a_directory<'tcx>(
    tcx: TyCtxt<'tcx>,
    typeck: &TypeckResults<'tcx>,
    expr: &'tcx Expr<'tcx>,
) -> bool {
    let expr = hir_util::peel_await_and_drop(expr);
    hir_util::call_def_id(typeck, expr).is_some_and(|did| {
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
fn is_used_after<'tcx>(tcx: TyCtxt<'tcx>, stmt: &Stmt<'tcx>, binding: HirId, name: &str) -> bool {
    let Node::Block(block) = tcx.parent_hir_node(stmt.hir_id) else {
        return true;
    };
    let rest_stmts = block
        .stmts
        .iter()
        .position(|later| later.hir_id == stmt.hir_id)
        .map_or(&[][..], |idx| &block.stmts[idx + 1..]);
    hir_util::has_local_use_in_tail(tcx, binding, rest_stmts, block.expr)
        || tcx
            .sess
            .source_map()
            .span_to_snippet(stmt.span.between(block.span.shrink_to_hi()))
            .is_ok_and(|rest| mentions(&rest, name))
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
    let Some(handle) =
        Place::of(hir_util::peel_await_and_drop(awaited)).filter(|p| p.fields.is_empty())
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

/// A fallback evaluated directly as an argument of a diagnostic logging macro (`log`/`tracing`/
/// `eprintln!`/`dbg!`) is diagnostic formatting only and cannot affect program behavior.
/// (`println!`/`print!` are intentionally excluded because they write program stdout.)
fn in_log_macro(tcx: TyCtxt<'_>, hir_id: HirId, models: &ActiveModels) -> bool {
    for (_, node) in tcx.hir_parent_iter(hir_id).take(32) {
        match node {
            Node::Item(_) | Node::ImplItem(_) | Node::TraitItem(_) => return false,
            Node::Expr(parent) => {
                if matches!(parent.kind, ExprKind::Closure(_)) && !parent.span.from_expansion() {
                    return false;
                }
                if errors::logging_macro(tcx, parent.span, LogFilter::Diagnostic, models).is_some()
                {
                    return true;
                }
            }
            _ => {}
        }
    }
    false
}

/// `r.as_ref().map(..).unwrap_or_default()` (or `p.read.as_ref()...`) only borrows the place;
/// when that same place is handled later in the enclosing block (`match p.read`, `r?`,
/// `return r`, ...), its error is not lost.
fn borrowed_result_handled_later<'tcx>(
    tcx: TyCtxt<'tcx>,
    typeck: &'tcx TypeckResults<'tcx>,
    expr: &'tcx Expr<'tcx>,
    mut receiver: &'tcx Expr<'tcx>,
) -> bool {
    let mut place = None;
    for _ in 0..8 {
        receiver = hir_util::peel_await_and_drop(receiver);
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
    typeck: &'tcx TypeckResults<'tcx>,
    place: &'a Place,
    found: bool,
}

impl<'tcx> Visitor<'tcx> for HandledPlaceUse<'_, 'tcx> {
    type NestedFilter = nested_filter::OnlyBodies;

    fn maybe_tcx(&mut self) -> Self::MaybeTyCtxt {
        self.tcx
    }

    fn visit_nested_body(&mut self, id: BodyId) {
        let owner = self.tcx.hir_body_owner_def_id(id);
        let root = self.tcx.typeck_root_def_id_local(owner);
        if !self.tcx.has_typeck_results(root) {
            return;
        }
        let outer = self.typeck;
        self.typeck = self.tcx.typeck_body(id);
        self.visit_body(self.tcx.hir_body(id));
        self.typeck = outer;
    }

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
fn local_use_handles_result<'tcx>(
    tcx: TyCtxt<'tcx>,
    typeck: &TypeckResults<'tcx>,
    hir_id: HirId,
) -> bool {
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
                    return !arms.iter().any(|arm| silent_err_arm(tcx, typeck, arm));
                }
                ExprKind::Let(let_expr) if let_expr.init.hir_id == child => {
                    if let Node::Expr(Expr {
                        kind: ExprKind::If(_, _, None),
                        ..
                    }) = tcx.parent_hir_node(parent)
                    {
                        return !hir_util::is_variant_pat(
                            tcx,
                            typeck,
                            let_expr.pat,
                            LangItem::ResultOk,
                        );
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
        expr = hir_util::peel_await_and_drop(expr);
        match expr.kind {
            ExprKind::MethodCall(seg, receiver, _, _) => {
                let name = seg.ident.as_str();
                if matches!(name, "map" | "and_then" | "map_err") {
                    expr = receiver;
                    continue;
                }
                if let Some(did) = typeck.type_dependent_def_id(expr.hir_id) {
                    if matches!(name, "canonicalize" | "metadata" | "symlink_metadata")
                        && tcx.crate_name(did.krate) == sym::std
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
                if let Some(did) = paths::fn_def(typeck, callee) {
                    let krate = tcx.crate_name(did.krate);
                    let name = tcx.item_name(did);
                    if krate == sym::std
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
    let last = match qpath {
        QPath::Resolved(_, path) => path.segments.last().map(|s| s.ident.as_str()),
        QPath::TypeRelative(_, seg) => Some(seg.ident.as_str()),
    };
    last.is_some_and(|name| {
        let lower = name.to_ascii_lowercase();
        lower.contains("error") || lower.contains("invalid") || lower.contains("unknown")
    })
}

/// `|_| Err(..)`: the failure of an outer wrapper (a join, a budget) becomes a typed error.
fn closure_returns_err<'tcx>(
    tcx: TyCtxt<'tcx>,
    typeck: &TypeckResults<'tcx>,
    expr: &Expr<'_>,
) -> bool {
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
    hir_util::is_lang_ctor(tcx, typeck, value, LangItem::ResultErr)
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

/// `Err(_) => {}` / `=> ()` / `=> continue`, and `Err(_) => return Ok(..)` /
/// `return Default::default()`, which turn a failure into success. Judged on HIR plus source
/// comments/compiled-out macros, so a logging macro that expands to nothing or a comment stating
/// intent makes the arm deliberate.
/// (`Err(_) => return None` is left alone: in a function returning `Option`, `None` already
/// is the failure.)
pub fn silent_err_arm<'tcx>(
    tcx: TyCtxt<'tcx>,
    typeck: &TypeckResults<'tcx>,
    arm: &Arm<'tcx>,
) -> bool {
    if arm.guard.is_some() || !hir_util::is_variant_pat(tcx, typeck, arm.pat, LangItem::ResultErr) {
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
    if is_empty_or_continue_body(arm.body) {
        // Guard against a logging macro that expanded to nothing in HIR (`{ trace!("..."); }`).
        return matches!(inner, "" | "()" | "{}" | "continue" | "continue;");
    }
    // Single `return value` in HIR; ensure no compiled-out macro preceded `return` in source.
    let starts_with_return = inner
        .strip_prefix("return")
        .is_some_and(|rest| !rest.starts_with(|c: char| c.is_alphanumeric() || c == '_'));
    if !starts_with_return {
        return false;
    }
    returned_value(arm.body).is_some_and(|value| {
        hir_util::is_lang_ctor(tcx, typeck, value, LangItem::ResultOk)
            || is_default_call(tcx, typeck, value)
    })
}

fn is_empty_or_continue_body(body: &Expr<'_>) -> bool {
    match body.kind {
        ExprKind::Tup([]) | ExprKind::Continue(_) => true,
        ExprKind::Block(block, None) => match (block.stmts, block.expr) {
            ([], None) => true,
            ([], Some(tail)) => is_empty_or_continue_body(tail),
            ([stmt], None) => match stmt.kind {
                StmtKind::Semi(expr) | StmtKind::Expr(expr) => is_empty_or_continue_body(expr),
                _ => false,
            },
            _ => false,
        },
        _ => false,
    }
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

fn is_default_call(tcx: TyCtxt<'_>, typeck: &TypeckResults<'_>, expr: &Expr<'_>) -> bool {
    let ExprKind::Call(callee, []) = expr.kind else {
        return false;
    };
    let Some(did) = paths::fn_def(typeck, callee) else {
        return false;
    };
    let trait_did = tcx.trait_of_assoc(did).or_else(|| {
        tcx.trait_item_of(did)
            .and_then(|item| tcx.trait_of_assoc(item))
    });
    trait_did.is_some_and(|tr| tcx.is_diagnostic_item(sym::Default, tr))
}
