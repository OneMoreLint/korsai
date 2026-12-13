//! `log-and-swallow` and `error-source-erasure`: a self-contained walk over the crate's
//! function bodies (closures included) that records errors handled only by logging and
//! continuing, and errors converted in a way that drops their `source()` chain.

use std::path::Path;

use rustc_hir::def::{CtorOf, DefKind, Res};
use rustc_hir::def_id::{DefId, LocalDefId};
use rustc_hir::intravisit::{self, Visitor};
use rustc_attr_ir::LangItem;
use rustc_hir::{
    CoroutineKind, CoroutineSource, Arm, Block, Expr, ExprKind, HirId, LetStmt, MatchSource, Node, PatKind, QPath, Stmt,
    StmtKind,
};
use rustc_middle::hir::nested_filter;
use rustc_middle::ty::print::with_no_trimmed_paths;
use rustc_middle::ty::{self, CallerBoundsIterator, Ty, TyCtxt, TypeckResults};
use rustc_span::{Span, Symbol};

use rustc_infer::infer::TyCtxtInferExt;
use rustc_trait_selection::infer::InferCtxtExt;

use korsai::wire::{CanonicalKey, CrateFacts, RawLogSwallow, RawSourceErasure, Role};

use crate::errors;
use crate::files::{file_name_to_path, relative_path};
use crate::keys::KeyBuilder;

/// Crates whose macros and functions log.
const LOG_CRATES: [&str; 3] = ["log", "tracing", "tracing_core"];

/// Standard-library printing macros, by diagnostic item.
const PRINT_MACROS: [&str; 5] = [
    "eprintln_macro",
    "eprint_macro",
    "println_macro",
    "print_macro",
    "dbg_macro",
];

/// Fills `facts.log_swallows` and `facts.source_erasures` for the crate being compiled.
pub fn extract<'tcx>(tcx: TyCtxt<'tcx>, keys: &KeyBuilder<'_, 'tcx>, ws_root: &Path, facts: &mut CrateFacts) {
    let in_test = facts.role.is_some_and(|role| role != Role::Normal);
    let mut finder = Finder {
        tcx,
        keys,
        ws_root,
        in_test,
        typeck: None,
        swallows: Vec::new(),
        erasures: Vec::new(),
    };
    for owner in tcx.hir_body_owners() {
        if tcx.is_typeck_child(owner.to_def_id())
            || !matches!(tcx.def_kind(owner), DefKind::Fn | DefKind::AssocFn)
            || !tcx.has_typeck_results(owner)
        {
            continue;
        }
        let body = tcx.hir_body_owned_by(owner);
        if body.value.span.from_expansion() {
            continue;
        }
        finder.typeck = Some(tcx.typeck(owner));
        finder.visit_body(body);
    }
    let mut swallows = finder.swallows;
    swallows.sort_by(|a, b| (&a.file, a.line, a.column).cmp(&(&b.file, b.line, b.column)));
    swallows.dedup_by(|a, b| (&a.file, a.line, a.column) == (&b.file, b.line, b.column));
    let mut erasures = finder.erasures;
    erasures.sort_by(|a, b| (&a.file, a.line, a.column).cmp(&(&b.file, b.line, b.column)));
    erasures.dedup_by(|a, b| (&a.file, a.line, a.column) == (&b.file, b.line, b.column));
    facts.log_swallows = swallows;
    facts.source_erasures = erasures;
}

struct Finder<'a, 'tcx> {
    tcx: TyCtxt<'tcx>,
    keys: &'a KeyBuilder<'a, 'tcx>,
    ws_root: &'a Path,
    in_test: bool,
    typeck: Option<&'tcx TypeckResults<'tcx>>,
    swallows: Vec<RawLogSwallow>,
    erasures: Vec<RawSourceErasure>,
}

impl<'tcx> Visitor<'tcx> for Finder<'_, 'tcx> {
    type NestedFilter = nested_filter::OnlyBodies;

    fn maybe_tcx(&mut self) -> Self::MaybeTyCtxt {
        self.tcx
    }

    fn visit_expr(&mut self, expr: &'tcx Expr<'tcx>) {
        if !expr.span.from_expansion()
            && let Some(typeck) = self.typeck
        {
            self.check_expr(typeck, expr);
        }
        intravisit::walk_expr(self, expr);
    }

    fn visit_stmt(&mut self, stmt: &'tcx Stmt<'tcx>) {
        if !stmt.span.from_expansion()
            && let Some(typeck) = self.typeck
            && let StmtKind::Let(local) = stmt.kind
        {
            self.check_let_else(typeck, local);
        }
        intravisit::walk_stmt(self, stmt);
    }
}

/// What an error branch does after logging.
#[derive(Clone, Copy)]
enum Then<'tcx> {
    /// Runs on after the `match` / `if` (the branch has type `()`).
    FallsThrough,
    /// `return value`, or `value` as the branch's tail.
    Value(&'tcx Expr<'tcx>, bool),
    /// `continue` / `break`: skips one iteration on purpose; or falls through to a fallback
    /// after a success path that left early.
    Skips,
}

impl<'tcx> Finder<'_, 'tcx> {
    fn check_expr(&mut self, typeck: &'tcx TypeckResults<'tcx>, expr: &'tcx Expr<'tcx>) {
        match expr.kind {
            ExprKind::Match(scrutinee, arms, MatchSource::Normal) => {
                self.check_match(typeck, expr, scrutinee, arms);
            }
            ExprKind::If(cond, then, otherwise) => {
                if let ExprKind::Let(let_expr) = cond.kind {
                    self.check_if_let(typeck, expr, let_expr, then, otherwise);
                }
            }
            ExprKind::MethodCall(seg, receiver, args, _) => {
                let name = seg.ident.as_str();
                match name {
                    "unwrap_or_else" | "or_else" => {
                        self.check_fallback_closure(typeck, expr, receiver, args, name);
                    }
                    "ok" => self.check_logged_ok(typeck, expr, receiver),
                    "map_err" => self.check_map_err(typeck, expr, receiver, args),
                    _ => {}
                }
            }
            _ => {}
        }
    }

    // ---- log-and-swallow ----

    fn check_match(
        &mut self,
        typeck: &'tcx TypeckResults<'tcx>,
        expr: &'tcx Expr<'tcx>,
        scrutinee: &'tcx Expr<'tcx>,
        arms: &'tcx [Arm<'tcx>],
    ) {
        let Some(err_ty) = errors::result_err_ty(self.tcx, typeck.expr_ty_adjusted(scrutinee)) else {
            return;
        };
        if self.benign(typeck, scrutinee, err_ty) || errors::detect_expr(self.tcx, typeck, expr).is_some() {
            return;
        }
        // `Ok(v) => return v, Err(e) => warn!(..)`: the success path leaves, so falling
        // through runs the fallback written after the `match`.
        let ok_leaves = arms
            .iter()
            .any(|arm| !is_err_catch_all(arm.pat) && typeck.expr_ty(arm.body).is_never());
        for arm in arms {
            if arm.guard.is_some() || !is_err_catch_all(arm.pat) {
                continue;
            }
            if let Some((logger, then)) = self.logs_only(arm.body) {
                let then = falls_back(then, ok_leaves);
                self.judge_swallow(typeck, expr, scrutinee, err_ty, "`Err` arm", &logger, then);
            }
        }
    }

    fn check_if_let(
        &mut self,
        typeck: &'tcx TypeckResults<'tcx>,
        expr: &'tcx Expr<'tcx>,
        let_expr: &'tcx rustc_hir::LetExpr<'tcx>,
        then: &'tcx Expr<'tcx>,
        otherwise: Option<&'tcx Expr<'tcx>>,
    ) {
        let Some(err_ty) = errors::result_err_ty(self.tcx, typeck.expr_ty_adjusted(let_expr.init)) else {
            return;
        };
        if self.benign(typeck, let_expr.init, err_ty) {
            return;
        }
        // `if let Err(e) = r { log }` or `if let Ok(v) = r { .. } else { log }`.
        let (branch, shape, ok_leaves) = if is_err_catch_all(let_expr.pat) {
            (then, "`if let Err` branch", false)
        } else if is_variant_pat(self.tcx, typeck, let_expr.pat, LangItem::ResultOk)
            && let Some(otherwise) = otherwise
        {
            (otherwise, "`else` branch of `if let Ok`", typeck.expr_ty(then).is_never())
        } else {
            return;
        };
        if let Some((logger, then)) = self.logs_only(branch) {
            let then = falls_back(then, ok_leaves);
            self.judge_swallow(typeck, expr, let_expr.init, err_ty, shape, &logger, then);
        }
    }

    fn check_let_else(&mut self, typeck: &'tcx TypeckResults<'tcx>, local: &'tcx LetStmt<'tcx>) {
        let (Some(init), Some(els)) = (local.init, local.els) else {
            return;
        };
        if !is_variant_pat(self.tcx, typeck, local.pat, LangItem::ResultOk) {
            return;
        }
        let Some(err_ty) = errors::result_err_ty(self.tcx, typeck.expr_ty_adjusted(init)) else {
            return;
        };
        if self.benign(typeck, init, err_ty) {
            return;
        }
        if let Some((logger, then)) = self.logs_only_block(els, els.span) {
            // `let .. else` must diverge, so only a `return` of a success value can swallow.
            if matches!(then, Then::Value(_, true)) {
                self.judge_swallow(typeck, init, init, err_ty, "`else` block of `let Ok(..) = .. else`", &logger, then);
            }
        }
    }

    /// `r.unwrap_or_else(|e| { log; default })`, `r.or_else(|e| { log; Ok(default) })`.
    fn check_fallback_closure(
        &mut self,
        typeck: &'tcx TypeckResults<'tcx>,
        expr: &'tcx Expr<'tcx>,
        receiver: &'tcx Expr<'tcx>,
        args: &'tcx [Expr<'tcx>],
        method: &str,
    ) {
        let Some(err_ty) = errors::result_err_ty(self.tcx, typeck.expr_ty_adjusted(receiver)) else {
            return;
        };
        if !self.is_result_method(typeck, expr)
            || self.benign(typeck, receiver, err_ty)
            || errors::detect_expr(self.tcx, typeck, expr).is_some()
        {
            return;
        }
        let [closure] = args else {
            return;
        };
        let ExprKind::Closure(closure) = closure.kind else {
            return;
        };
        let body = self.tcx.hir_body(closure.body);
        let Some((logger, then)) = self.logs_only(body.value) else {
            return;
        };
        let Then::Value(value, _) = then else {
            return;
        };
        // `fn f() -> Option<T> { r.unwrap_or_else(|e| { warn!(..); None }) }`: the value
        // is what the function returns, so it must be a success to swallow.
        if self.returned_directly(expr)
            && let Some(kind) = self.propagation(expr.hir_id)
        {
            let success = match kind {
                Propagates::Result => is_lang_ctor(self.tcx, typeck, value, LangItem::ResultOk),
                Propagates::Option => is_lang_ctor(self.tcx, typeck, value, LangItem::OptionSome),
            };
            if !success {
                return;
            }
        }
        let substitute = if method == "or_else" {
            // `or_else` must give back `Ok(..)` to swallow; `Err(..)` re-raises.
            if !is_lang_ctor(self.tcx, typeck, value, LangItem::ResultOk) {
                return;
            }
            Some(snippet(self.tcx, value.span))
        } else {
            success_value(self.tcx, typeck, value)
        };
        let Some(substitute) = substitute else {
            return;
        };
        // A value for one iteration of a loop: the loop decides.
        if self.in_loop(expr.hir_id) {
            return;
        }
        let shape = if method == "or_else" { "`or_else` closure" } else { "`unwrap_or_else` closure" };
        self.record_swallow(typeck, expr, receiver, err_ty, shape, &logger, format!("continues with `{substitute}`"));
    }

    /// `r.inspect_err(|e| log).ok()` / `r.map_err(|e| log).ok()` used as a value.
    fn check_logged_ok(
        &mut self,
        typeck: &'tcx TypeckResults<'tcx>,
        expr: &'tcx Expr<'tcx>,
        receiver: &'tcx Expr<'tcx>,
    ) {
        let ExprKind::MethodCall(seg, inner, [closure], _) = receiver.kind else {
            return;
        };
        let shape = match seg.ident.as_str() {
            "inspect_err" => "`inspect_err` closure before `.ok()`",
            "map_err" => "`map_err` closure before `.ok()`",
            _ => return,
        };
        if !self.is_result_method(typeck, receiver) || !self.is_result_method(typeck, expr) {
            return;
        }
        let Some(err_ty) = errors::result_err_ty(self.tcx, typeck.expr_ty_adjusted(inner)) else {
            return;
        };
        if self.benign(typeck, inner, err_ty) {
            return;
        }
        let ExprKind::Closure(closure) = closure.kind else {
            return;
        };
        let body = self.tcx.hir_body(closure.body);
        let Some((logger, Then::FallsThrough)) = self.logs_only(body.value) else {
            return;
        };
        // `.ok()?` turns the failure into `None` for the caller; `.ok();` as a statement is
        // `silent-error`'s.
        let consumed = match self.tcx.parent_hir_node(expr.hir_id) {
            Node::Expr(Expr { kind: ExprKind::Call(_, _), span, .. }) => span.from_expansion(),
            Node::Expr(Expr { kind: ExprKind::Match(_, _, MatchSource::TryDesugar(_)), .. })
            | Node::Stmt(Stmt { kind: StmtKind::Semi(_), .. }) => true,
            _ => false,
        };
        if consumed || self.returned_directly(expr) {
            return;
        }
        self.record_swallow(typeck, expr, inner, err_ty, shape, &logger, "continues with `None`".to_owned());
    }

    /// Whether the value of `expr` is what its body returns, through blocks only.
    fn returned_directly(&self, expr: &Expr<'_>) -> bool {
        let mut child = expr.hir_id;
        for (parent, node) in self.tcx.hir_parent_iter(expr.hir_id) {
            match node {
                Node::Expr(Expr { kind: ExprKind::Ret(_) | ExprKind::Closure(..), .. }) => return true,
                Node::Expr(Expr { kind: ExprKind::Block(..) | ExprKind::DropTemps(..), .. }) => {}
                Node::Block(block) if block.expr.is_some_and(|tail| tail.hir_id == child) => {}
                _ => return matches!(node, Node::Item(_) | Node::ImplItem(_) | Node::TraitItem(_)),
            }
            child = parent;
        }
        false
    }

    /// Classifies a branch whose statements only log: what it does once it has logged.
    /// `None` when the branch does anything else (computes, records, exits, re-raises).
    fn logs_only(&self, branch: &'tcx Expr<'tcx>) -> Option<(String, Then<'tcx>)> {
        if branch.span.from_expansion() {
            return logging_macro(self.tcx, branch.span).map(|logger| (logger, Then::FallsThrough));
        }
        if !self.no_intent_comment(branch.span) {
            return None;
        }
        match branch.kind {
            ExprKind::Block(block, None) => self.logs_only_block(block, branch.span),
            _ => None,
        }
    }

    fn logs_only_block(
        &self,
        block: &'tcx Block<'tcx>,
        span: Span,
    ) -> Option<(String, Then<'tcx>)> {
        if !self.no_intent_comment(span) {
            return None;
        }
        let mut logger = None;
        let mut then = Then::FallsThrough;
        let count = block.stmts.len();
        for (at, stmt) in block.stmts.iter().enumerate() {
            let last = at + 1 == count && block.expr.is_none();
            match stmt.kind {
                StmtKind::Semi(expr) | StmtKind::Expr(expr) => {
                    if let Some(name) = logging_macro(self.tcx, expr.span) {
                        logger.get_or_insert(name);
                    } else if last {
                        then = terminal(expr)?;
                    } else {
                        return None;
                    }
                }
                StmtKind::Let(local) => {
                    // `let message = format!(..);` before logging it.
                    let init = local.init?;
                    if local.els.is_some() || !is_format(self.tcx, init.span) {
                        return None;
                    }
                }
                StmtKind::Item(_) => {}
            }
        }
        if let Some(tail) = block.expr {
            if let Some(name) = logging_macro(self.tcx, tail.span) {
                logger.get_or_insert(name);
            } else {
                then = terminal(tail).unwrap_or(Then::Value(tail, false));
            }
        }
        logger.map(|logger| (logger, then))
    }

    fn no_intent_comment(&self, span: Span) -> bool {
        let Ok(text) = self.tcx.sess.source_map().span_to_snippet(span) else {
            return true;
        };
        let (_, comments) = errors::split_comments(&text);
        !errors::states_intent(&comments)
    }

    /// Reports `branch` when what it does after logging lets the function go on as if the
    /// call had succeeded, in a function that could have propagated the error.
    #[allow(clippy::too_many_arguments)]
    fn judge_swallow(
        &mut self,
        typeck: &'tcx TypeckResults<'tcx>,
        site: &'tcx Expr<'tcx>,
        call: &'tcx Expr<'tcx>,
        err_ty: Ty<'tcx>,
        shape: &str,
        logger: &str,
        then: Then<'tcx>,
    ) {
        let outcome = match then {
            Then::Skips => return,
            Then::FallsThrough => {
                // Inside a loop, falling through moves on to the next item or attempt: the
                // loop decides (a retry, or a batch that skips what fails).
                if self.in_loop(site.hir_id) {
                    return;
                }
                "continues".to_owned()
            }
            Then::Value(value, explicit) => {
                let returned = explicit || self.returned_directly(site);
                if returned {
                    let Some(kind) = self.propagation(site.hir_id) else {
                        return;
                    };
                    let success = match kind {
                        Propagates::Result => is_lang_ctor(self.tcx, typeck, value, LangItem::ResultOk),
                        Propagates::Option => is_lang_ctor(self.tcx, typeck, value, LangItem::OptionSome),
                    };
                    // `Ok((None, Err(why)))`: the failure goes on as data.
                    if !success || holds_err(self.tcx, typeck, value) {
                        return;
                    }
                    format!("returns `{}`", snippet(self.tcx, value.span))
                } else {
                    // A value for one iteration of a loop: the loop decides, as above.
                    if self.in_loop(site.hir_id) {
                        return;
                    }
                    let Some(substitute) = success_value(self.tcx, typeck, value) else {
                        return;
                    };
                    format!("continues with `{substitute}`")
                }
            }
        };
        self.record_swallow(typeck, site, call, err_ty, shape, logger, outcome);
    }

    #[allow(clippy::too_many_arguments)]
    fn record_swallow(
        &mut self,
        typeck: &'tcx TypeckResults<'tcx>,
        site: &'tcx Expr<'tcx>,
        call: &'tcx Expr<'tcx>,
        err_ty: Ty<'tcx>,
        shape: &str,
        logger: &str,
        outcome: String,
    ) {
        let Some(kind) = self.propagation(site.hir_id) else {
            return;
        };
        let owner = typeck.hir_owner.def_id;
        if errors::explained_by_comment(self.tcx, site.span) || errors::builds_errors(self.tcx, owner) {
            return;
        }
        let Some((file, line, column)) = self.position(site.span) else {
            return;
        };
        let body_owner = self.tcx.hir_enclosing_body_owner(site.hir_id);
        self.swallows.push(RawLogSwallow {
            file,
            line,
            column,
            module: self.keys.module_path(owner.to_def_id()),
            holder: self.holder(owner.to_def_id()),
            shape: shape.to_owned(),
            error: type_text(self.tcx, err_ty),
            call: called(self.tcx, typeck, call),
            logger: logger.to_owned(),
            outcome,
            returns: format!(
                "{} returns `{}`",
                body_owner_name(self.tcx, owner, body_owner),
                match kind {
                    Propagates::Result => "Result",
                    Propagates::Option => "Option",
                }
            ),
            in_test: self.in_test,
        });
    }

    /// Whether the innermost function or closure around `hir_id` returns `Result` or
    /// `Option`, so the error could have been propagated with `?`.
    fn propagation(&self, hir_id: HirId) -> Option<Propagates> {
        let owner = self.tcx.hir_enclosing_body_owner(hir_id);
        let output = body_output(self.tcx, owner)?;
        let ty::Adt(adt, _) = output.kind() else {
            return None;
        };
        if self.tcx.is_diagnostic_item(rustc_span::sym::Result, adt.did()) {
            Some(Propagates::Result)
        } else if self.tcx.is_diagnostic_item(rustc_span::sym::Option, adt.did()) {
            Some(Propagates::Option)
        } else {
            None
        }
    }

    fn in_loop(&self, hir_id: HirId) -> bool {
        for (_, node) in self.tcx.hir_parent_iter(hir_id) {
            match node {
                Node::Expr(Expr { kind: ExprKind::Loop(..), .. }) => return true,
                Node::Expr(Expr { kind: ExprKind::Closure(..), .. })
                | Node::Item(_)
                | Node::ImplItem(_)
                | Node::TraitItem(_) => return false,
                _ => {}
            }
        }
        false
    }

    /// Error types whose failure only means "nothing to do" (`silent-error` skips them too),
    /// and calls whose failure is benign.
    /// Errors not worth reporting when logged: types that are no `std::error::Error`
    /// (`Result<_, &str>` reasons used for control flow), error types whose failure only
    /// means "nothing to do" (`silent-error` skips them too), and calls whose failure is
    /// benign.
    fn benign(&self, typeck: &'tcx TypeckResults<'tcx>, call: &'tcx Expr<'tcx>, err_ty: Ty<'tcx>) -> bool {
        !self.carries_chain(typeck.hir_owner.def_id, err_ty)
            || errors::is_ignored_err_type(self.tcx, err_ty)
            || errors::is_benign_discarded_expr(self.tcx, typeck, call)
    }

    fn is_result_method(&self, typeck: &'tcx TypeckResults<'tcx>, call: &Expr<'_>) -> bool {
        typeck.type_dependent_def_id(call.hir_id).is_some_and(|did| {
            self.tcx.opt_parent(did).is_some_and(|parent| {
                matches!(self.tcx.def_kind(parent), DefKind::Impl { of_trait: false })
                    && matches!(
                        self.tcx.type_of(parent).instantiate_identity().skip_normalization().kind(),
                        ty::Adt(adt, _) if self.tcx.is_diagnostic_item(rustc_span::sym::Result, adt.did())
                    )
            })
        })
    }

    // ---- error-source-erasure ----

    /// `.map_err(|e| X(e.to_string()))`, `.map_err(|e| anyhow!("{e}"))`, ...: the closure
    /// only turns the error into text, and the target error type could have kept it.
    fn check_map_err(
        &mut self,
        typeck: &'tcx TypeckResults<'tcx>,
        expr: &'tcx Expr<'tcx>,
        receiver: &'tcx Expr<'tcx>,
        args: &'tcx [Expr<'tcx>],
    ) {
        let tcx = self.tcx;
        if !self.is_result_method(typeck, expr) {
            return;
        }
        let [closure_expr] = args else {
            return;
        };
        let ExprKind::Closure(closure) = closure_expr.kind else {
            return;
        };
        let (Some(source), Some(target)) = (
            errors::result_err_ty(tcx, typeck.expr_ty_adjusted(receiver)),
            errors::result_err_ty(tcx, typeck.expr_ty(expr)),
        ) else {
            return;
        };
        let owner = typeck.hir_owner.def_id;
        if !self.carries_chain(owner, source) || !self.can_be_kept(owner, source) {
            return;
        }
        let Some(holds) = self.holds_source(target) else {
            return;
        };
        let body = tcx.hir_body(closure.body);
        let [param] = body.params else {
            return;
        };
        let via = match param.pat.kind {
            PatKind::Binding(_, binding, _, None) => {
                let mut uses = Uses { binding, found: Vec::new() };
                uses.visit_expr(body.value);
                let mut via = None;
                for &use_id in &uses.found {
                    match self.classify_use(typeck, use_id, body.value.hir_id) {
                        Use::Text(how) => {
                            via.get_or_insert(how);
                        }
                        Use::Inspects => {}
                        Use::Keeps => return,
                    }
                }
                // `map_err(|_| X::Something)` is left alone: on the corpus it replaced
                // low-information parse errors with a user-facing message, or kept secrets
                // out of the message, every time.
                match via {
                    Some(via) => via,
                    None => return,
                }
            }
            _ => return,
        };
        // `format!("{e:#}")` of an `anyhow::Error` / `eyre::Report` renders its whole chain
        // into the text on purpose.
        let renders_chain = matches!(source.kind(), ty::Adt(adt, _) if is_anyhow_like(tcx, adt.did()))
            && tcx
                .sess
                .source_map()
                .span_to_snippet(closure_expr.span)
                .is_ok_and(|text| text.contains(":#}") || text.contains(":#?}"));
        if renders_chain {
            return;
        }
        if errors::explained_by_comment(tcx, expr.span) || !self.no_intent_comment(closure_expr.span) {
            return;
        }
        let Some((file, line, column)) = self.position(expr.span) else {
            return;
        };
        let owner = owner.to_def_id();
        self.erasures.push(RawSourceErasure {
            file,
            line,
            column,
            module: self.keys.module_path(owner),
            holder: self.holder(owner),
            error: type_text(tcx, source),
            call: called(tcx, typeck, receiver),
            target: type_text(tcx, target),
            via,
            holds,
            in_test: self.in_test,
        });
    }

    /// How one use of the closure's error parameter treats the error.
    fn classify_use(&self, typeck: &'tcx TypeckResults<'tcx>, use_id: HirId, root: HirId) -> Use {
        let tcx = self.tcx;
        let mut child = use_id;
        for (parent, node) in tcx.hir_parent_iter(use_id) {
            if child == root {
                return Use::Keeps;
            }
            let Node::Expr(expr) = node else {
                return Use::Keeps;
            };
            if let Some(how) = formatting_macro(tcx, expr.span) {
                return Use::Text(how);
            }
            match expr.kind {
                ExprKind::AddrOf(..) | ExprKind::DropTemps(_) => {}
                ExprKind::MethodCall(_, receiver, ..) if receiver.hir_id == child => {
                    let Some(did) = typeck.type_dependent_def_id(expr.hir_id) else {
                        return Use::Keeps;
                    };
                    if is_to_string(tcx, did) {
                        return Use::Text("`to_string()`".to_owned());
                    }
                    // `e.kind()`, `e.status()`: reads data off the error; `e.into()` keeps it.
                    let output = typeck.expr_ty(expr);
                    return if self.carries_chain(typeck.hir_owner.def_id, output)
                        || matches!(tcx.item_name(did).as_str(), "into" | "from")
                    {
                        Use::Keeps
                    } else {
                        Use::Inspects
                    };
                }
                ExprKind::Call(callee, call_args) if call_args.iter().any(|arg| arg.hir_id == child) => {
                    return match fn_def(typeck, callee) {
                        Some(did) if is_error_msg(tcx, did) => {
                            Use::Text(format!("`{}`", with_no_trimmed_paths!(tcx.def_path_str(did))))
                        }
                        _ => Use::Keeps,
                    };
                }
                _ => return Use::Keeps,
            }
            child = parent;
        }
        Use::Keeps
    }

    /// The error type has a chain to lose: it implements `std::error::Error`, or is
    /// `anyhow::Error` / `eyre::Report` / `Box<dyn Error>`.
    fn carries_chain(&self, owner: LocalDefId, ty: Ty<'tcx>) -> bool {
        let tcx = self.tcx;
        match ty.kind() {
            ty::Ref(_, inner, _) => self.carries_chain(owner, inner),
            ty::Dynamic(preds, ..) => preds
                .principal_def_id()
                .is_some_and(|did| tcx.is_diagnostic_item(Symbol::intern("Error"), did)),
            ty::Param(param) => {
                let error = tcx.get_diagnostic_item(Symbol::intern("Error"));
                tcx.param_env(owner)
                    .caller_bounds()
                    .trait_clauses(tcx)
                    .with_self_ty(ty)
                    .iter()
                    .any(|clause| Some(clause.skip_binder().def_id()) == error)
                    && matches!(ty.kind(), ty::Param(p) if p.index == param.index)
            }
            ty::Adt(adt, args) if adt.is_box() => self.carries_chain(owner, args.type_at(0)),
            ty::Adt(..) => is_chain_type(tcx, ty),
            _ => false,
        }
    }

    /// Whether a chain-keeping container could take the error: `anyhow::Error`,
    /// `Box<dyn Error + Send + Sync>` and `io::Error::other` need it `Send + Sync + 'static`.
    /// A borrowed error (`ParseError<'a>`) or one holding an `Rc` can only be kept as text.
    fn can_be_kept(&self, owner: LocalDefId, ty: Ty<'tcx>) -> bool {
        let tcx = self.tcx;
        let borrows = ty.walk().any(|arg| match arg.kind() {
            ty::GenericArgKind::Type(part) => match part.kind() {
                ty::Ref(..) => true,
                ty::Adt(adt, _) => tcx.generics_of(adt.did()).own_counts().lifetimes > 0,
                _ => false,
            },
            ty::GenericArgKind::Lifetime(_) | ty::GenericArgKind::Const(_) => false,
        });
        if borrows {
            return false;
        }
        let infcx = tcx.infer_ctxt().build(ty::TypingMode::non_body_analysis());
        let param_env = tcx.param_env(owner);
        [tcx.get_diagnostic_item(rustc_span::sym::Send), tcx.lang_items().sync_trait()]
            .into_iter()
            .all(|tr| {
                tr.is_some_and(|tr| {
                    infcx
                        .type_implements_trait(tr, [ty], param_env)
                        .must_apply_modulo_regions()
                })
            })
    }

    /// Evidence that the target error type could have held the error as its source, or
    /// `None`: text-only targets (`String`, foreign error types built from a message such
    /// as `serde::de::Error::custom`, `PyErr`, `JsValue`) are a boundary where only text
    /// survives.
    fn holds_source(&self, target: Ty<'tcx>) -> Option<String> {
        let tcx = self.tcx;
        let ty::Adt(adt, args) = target.kind() else {
            return None;
        };
        let name = with_no_trimmed_paths!(tcx.def_path_str(adt.did()));
        if adt.is_box() {
            let inner = args.type_at(0);
            return matches!(inner.kind(), ty::Dynamic(..))
                .then(|| format!("`{}` can hold the error itself", type_text(tcx, target)));
        }
        if is_anyhow_like(tcx, adt.did()) {
            return Some(format!("`{name}` keeps the cause chain with `.context(..)` / `.with_context(..)`"));
        }
        if is_io_error(tcx, adt.did()) {
            return Some(format!("`{name}` can wrap the error as its source (`std::io::Error::other(e)`)"));
        }
        if !self.keys.is_workspace_def(adt.did()) {
            return None;
        }
        for variant in adt.variants() {
            for field in &variant.fields {
                let field_ty = field.ty(tcx, args).skip_normalization();
                if self.field_holds_error(field_ty) {
                    let owner = if adt.is_enum() {
                        format!("{name}::{}", variant.name)
                    } else {
                        name.clone()
                    };
                    let held = if field.name.as_str().starts_with(|c: char| c.is_ascii_digit()) {
                        String::new()
                    } else {
                        format!(" in `{}`", field.name)
                    };
                    return Some(format!(
                        "`{owner}` holds a `{}`{held}, so `{name}` can carry a source",
                        type_text(tcx, field_ty)
                    ));
                }
            }
        }
        None
    }

    fn field_holds_error(&self, ty: Ty<'tcx>) -> bool {
        let tcx = self.tcx;
        match ty.kind() {
            ty::Dynamic(preds, ..) => preds
                .principal_def_id()
                .is_some_and(|did| tcx.is_diagnostic_item(Symbol::intern("Error"), did)),
            ty::Adt(adt, args)
                if adt.is_box()
                    || tcx.is_diagnostic_item(rustc_span::sym::Option, adt.did())
                    || tcx.is_diagnostic_item(rustc_span::sym::Arc, adt.did())
                    || tcx.is_diagnostic_item(rustc_span::sym::Rc, adt.did()) =>
            {
                self.field_holds_error(args.type_at(0))
            }
            ty::Adt(..) => is_chain_type(tcx, ty),
            _ => false,
        }
    }

    // ---- shared ----

    fn holder(&self, mut did: DefId) -> Option<CanonicalKey> {
        loop {
            if let Some(key) = self.keys.key_for_def(did) {
                return Some(key);
            }
            did = self.tcx.opt_parent(did)?;
            if matches!(self.tcx.def_kind(did), DefKind::Mod) {
                return None;
            }
        }
    }

    fn position(&self, span: Span) -> Option<(String, u32, u32)> {
        let loc = self.tcx.sess.source_map().lookup_char_pos(span.lo());
        let abs = file_name_to_path(&loc.file.name)?;
        let rel = relative_path(self.ws_root, &abs)?;
        let line = u32::try_from(loc.line).unwrap_or(u32::MAX).max(1);
        let column = u32::try_from(loc.col_display + 1).unwrap_or(u32::MAX);
        Some((rel, line, column))
    }
}

#[derive(Clone, Copy)]
enum Propagates {
    Result,
    Option,
}

enum Use {
    /// The error is turned into text (`to_string()`, `format!`, `anyhow!("{e}")`, `Error::msg`).
    Text(String),
    /// Data is read off the error (`e.kind()`).
    Inspects,
    /// The error itself is passed on: its chain may survive.
    Keeps,
}

struct Uses {
    binding: HirId,
    found: Vec<HirId>,
}

impl<'tcx> Visitor<'tcx> for Uses {

    fn visit_expr(&mut self, expr: &'tcx Expr<'tcx>) {
        if let ExprKind::Path(QPath::Resolved(None, path)) = expr.kind
            && path.res == Res::Local(self.binding)
        {
            self.found.push(expr.hir_id);
        }
        intravisit::walk_expr(self, expr);
    }
}

/// Whether `value` builds an `Err(..)` somewhere inside.
fn holds_err<'tcx>(tcx: TyCtxt<'tcx>, typeck: &'tcx TypeckResults<'tcx>, value: &'tcx Expr<'tcx>) -> bool {
    struct Finder<'a, 'tcx> {
        tcx: TyCtxt<'tcx>,
        typeck: &'a TypeckResults<'tcx>,
        found: bool,
    }
    impl<'tcx> Visitor<'tcx> for Finder<'_, 'tcx> {
        fn visit_expr(&mut self, expr: &'tcx Expr<'tcx>) {
            self.found |= is_lang_ctor(self.tcx, self.typeck, expr, LangItem::ResultErr);
            if !self.found {
                intravisit::walk_expr(self, expr);
            }
        }
    }
    let mut finder = Finder { tcx, typeck, found: false };
    finder.visit_expr(value);
    finder.found
}

fn falls_back(then: Then<'_>, ok_leaves: bool) -> Then<'_> {
    if ok_leaves && matches!(then, Then::FallsThrough) {
        Then::Skips
    } else {
        then
    }
}

/// `return v`, `continue`, `break`: how a branch ends after logging. `None` for any other
/// statement (the branch does more than log).
fn terminal<'tcx>(expr: &'tcx Expr<'tcx>) -> Option<Then<'tcx>> {
    match expr.kind {
        ExprKind::Ret(Some(value)) => Some(Then::Value(value, true)),
        ExprKind::Ret(None) => Some(Then::FallsThrough),
        ExprKind::Continue(_) | ExprKind::Break(..) => Some(Then::Skips),
        _ => None,
    }
}

/// `Err(e)` / `Err(_)`: the arm takes every error.
fn is_err_catch_all(pat: &rustc_hir::Pat<'_>) -> bool {
    let PatKind::TupleStruct(ref qpath, [only], _) = pat.kind else {
        return false;
    };
    let last = match qpath {
        QPath::Resolved(_, path) => path.segments.last().map(|s| s.ident.as_str()),
        QPath::TypeRelative(_, seg) => Some(seg.ident.as_str()),
    };
    last == Some("Err") && matches!(only.kind, PatKind::Wild | PatKind::Binding(_, _, _, None))
}

fn is_variant_pat<'tcx>(
    tcx: TyCtxt<'tcx>,
    typeck: &TypeckResults<'tcx>,
    pat: &rustc_hir::Pat<'_>,
    item: LangItem,
) -> bool {
    let PatKind::TupleStruct(ref qpath, ..) = pat.kind else {
        return false;
    };
    ctor_variant(tcx, typeck.qpath_res(qpath, pat.hir_id)) == tcx.lang_items().get(item)
}

fn is_lang_ctor<'tcx>(tcx: TyCtxt<'tcx>, typeck: &TypeckResults<'tcx>, expr: &Expr<'_>, item: LangItem) -> bool {
    let callee = match expr.kind {
        ExprKind::Call(callee, _) => callee,
        _ => expr,
    };
    let ExprKind::Path(ref qpath) = callee.kind else {
        return false;
    };
    typeck.hir_owner == callee.hir_id.owner
        && ctor_variant(tcx, typeck.qpath_res(qpath, callee.hir_id)) == tcx.lang_items().get(item)
}

fn ctor_variant(tcx: TyCtxt<'_>, res: Res) -> Option<DefId> {
    match res {
        Res::Def(DefKind::Ctor(CtorOf::Variant, _), ctor) => Some(tcx.parent(ctor)),
        Res::Def(DefKind::Variant, variant) => Some(variant),
        _ => None,
    }
}

/// A value that stands in for the missing result without computing anything: a literal, a
/// constant or local, `None`, `Default::default()`, a no-argument `new()` / `default()` /
/// `empty()`, `vec![]`, or a tuple, array, struct, `Ok`/`Some`, `.to_string()` /
/// `.to_owned()` / `.clone()` / `.into()` of those.
fn success_value<'tcx>(tcx: TyCtxt<'tcx>, typeck: &TypeckResults<'tcx>, expr: &'tcx Expr<'tcx>) -> Option<String> {
    constant_like(tcx, typeck, expr, 0).then(|| snippet(tcx, expr.span))
}

fn constant_like<'tcx>(tcx: TyCtxt<'tcx>, typeck: &TypeckResults<'tcx>, expr: &'tcx Expr<'tcx>, depth: u32) -> bool {
    if depth > 4 {
        return false;
    }
    let all = |exprs: &'tcx [Expr<'tcx>]| exprs.iter().all(|e| constant_like(tcx, typeck, e, depth + 1));
    if expr.span.from_expansion() {
        // `vec![]`, `String::new()` written through a macro: only an empty `vec![]`.
        return is_macro_named(tcx, expr.span, "vec_macro") && snippet(tcx, expr.span).replace(' ', "") == "vec![]";
    }
    match expr.kind {
        ExprKind::Lit(_) => true,
        ExprKind::Path(ref qpath) => matches!(
            typeck.qpath_res(qpath, expr.hir_id),
            Res::Local(_)
                | Res::Def(
                    DefKind::Const | DefKind::AssocConst | DefKind::Static { .. } | DefKind::Ctor(_, rustc_hir::def::CtorKind::Const),
                    _
                )
        ),
        ExprKind::Tup(exprs) | ExprKind::Array(exprs) => all(exprs),
        ExprKind::AddrOf(_, _, inner) => constant_like(tcx, typeck, inner, depth + 1),
        ExprKind::Struct(_, fields, rustc_hir::StructTailExpr::None) => {
            fields.iter().all(|field| constant_like(tcx, typeck, field.expr, depth + 1))
        }
        ExprKind::Call(callee, args) => {
            if let ExprKind::Path(ref qpath) = callee.kind
                && let Res::Def(DefKind::Ctor(..), _) = typeck.qpath_res(qpath, callee.hir_id)
            {
                return all(args);
            }
            args.is_empty()
                && fn_def(typeck, callee).is_some_and(|did| {
                    matches!(tcx.item_name(did).as_str(), "default" | "new" | "empty")
                })
        }
        ExprKind::MethodCall(seg, receiver, [], _) => {
            matches!(seg.ident.as_str(), "to_string" | "to_owned" | "clone" | "into")
                && constant_like(tcx, typeck, receiver, depth + 1)
        }
        _ => false,
    }
}

fn fn_def(typeck: &TypeckResults<'_>, callee: &Expr<'_>) -> Option<DefId> {
    let ExprKind::Path(ref qpath) = callee.kind else {
        return None;
    };
    if typeck.hir_owner != callee.hir_id.owner {
        return None;
    }
    match typeck.qpath_res(qpath, callee.hir_id) {
        Res::Def(DefKind::Fn | DefKind::AssocFn, did) => Some(did),
        _ => None,
    }
}

/// The outermost logging macro `span` was expanded from that reports a problem: `warn!` or
/// `error!` of `log` or `tracing`, or std's `eprintln!` / `println!` / `eprint!` / `print!` /
/// `dbg!`.
fn logging_macro(tcx: TyCtxt<'_>, mut span: Span) -> Option<String> {
    let mut found = None;
    for _ in 0..16 {
        if !span.from_expansion() {
            break;
        }
        let expn = span.ctxt().outer_expn_data();
        if let Some(did) = expn.macro_def_id {
            let krate = tcx.crate_name(did.krate);
            if LOG_CRATES.contains(&krate.as_str()) {
                // `debug!` / `info!` / `trace!` say the outcome is expected; `log!` /
                // `event!` carry their level as an argument.
                let name = tcx.item_name(did);
                found = matches!(name.as_str(), "warn" | "error").then(|| format!("{krate}::{name}!"));
            } else if PRINT_MACROS
                .iter()
                .any(|item| tcx.is_diagnostic_item(Symbol::intern(item), did))
            {
                found = Some(format!("{}!", tcx.item_name(did)));
            }
        }
        span = expn.call_site;
    }
    found
}

/// `format!(..)` written by the user (by the macro's diagnostic item).
fn is_format(tcx: TyCtxt<'_>, span: Span) -> bool {
    is_macro_named(tcx, span, "format_macro")
}

fn is_macro_named(tcx: TyCtxt<'_>, span: Span, item: &str) -> bool {
    span.from_expansion()
        && span
            .ctxt()
            .outer_expn_data()
            .macro_def_id
            .is_some_and(|did| tcx.is_diagnostic_item(Symbol::intern(item), did))
}

/// When `span` is code a `format_args!` expansion generated (an argument being formatted),
/// the macro the user wrote: `format!`, `anyhow!`, `eyre!`, `format_args!`, ...
fn formatting_macro(tcx: TyCtxt<'_>, mut span: Span) -> Option<String> {
    let mut formats = false;
    let mut outer = None;
    for _ in 0..16 {
        if !span.from_expansion() {
            break;
        }
        let expn = span.ctxt().outer_expn_data();
        if let Some(did) = expn.macro_def_id {
            formats |= errors::STD.contains(&tcx.crate_name(did.krate).as_str())
                && matches!(
                    tcx.item_name(did).as_str(),
                    "format_args" | "format_args_nl" | "const_format_args"
                );
            outer = Some(did);
        }
        span = expn.call_site;
    }
    let outer = outer.filter(|_| formats)?;
    let krate = tcx.crate_name(outer.krate);
    let name = tcx.item_name(outer);
    Some(if errors::STD.contains(&krate.as_str()) {
        format!("`{name}!`")
    } else {
        format!("`{krate}::{name}!`")
    })
}

/// `ToString::to_string`, the method or its trait's.
fn is_to_string(tcx: TyCtxt<'_>, did: DefId) -> bool {
    tcx.is_diagnostic_item(Symbol::intern("to_string_method"), did)
        || tcx
            .trait_of_assoc(did)
            .is_some_and(|tr| tcx.is_diagnostic_item(Symbol::intern("ToString"), tr))
}

/// `anyhow::Error::msg` / `eyre::Report::msg`: builds an error from a message only.
fn is_error_msg(tcx: TyCtxt<'_>, did: DefId) -> bool {
    tcx.item_name(did).as_str() == "msg"
        && tcx.opt_parent(did).is_some_and(|imp| {
            matches!(tcx.def_kind(imp), DefKind::Impl { of_trait: false })
                && matches!(
                    tcx.type_of(imp).instantiate_identity().skip_normalization().kind(),
                    ty::Adt(adt, _) if is_anyhow_like(tcx, adt.did())
                )
        })
}

fn is_anyhow_like(tcx: TyCtxt<'_>, did: DefId) -> bool {
    matches!(
        (tcx.crate_name(did.krate).as_str(), tcx.item_name(did).as_str()),
        ("anyhow", "Error") | ("eyre", "Report")
    )
}

fn is_io_error(tcx: TyCtxt<'_>, did: DefId) -> bool {
    errors::STD.contains(&tcx.crate_name(did.krate).as_str())
        && tcx.item_name(did).as_str() == "Error"
        && errors::in_module(tcx, did, "io")
}

/// A concrete type implementing `std::error::Error`, or `anyhow::Error` / `eyre::Report`.
fn is_chain_type<'tcx>(tcx: TyCtxt<'tcx>, ty: Ty<'tcx>) -> bool {
    let ty::Adt(adt, _) = ty.kind() else {
        return false;
    };
    is_anyhow_like(tcx, adt.did()) || (!errors::is_string_type(tcx, ty) && errors::is_error_type(tcx, ty))
}

/// How the note names the body whose return type allows `?`.
fn body_owner_name(tcx: TyCtxt<'_>, owner: LocalDefId, body_owner: LocalDefId) -> &'static str {
    if body_owner == owner {
        return "it";
    }
    match tcx.coroutine_kind(body_owner) {
        Some(CoroutineKind::Desugared(_, CoroutineSource::Fn)) => "it",
        Some(_) => "the `async` block",
        None => "the closure",
    }
}

/// The return type of a function, closure or `async` body.
fn body_output(tcx: TyCtxt<'_>, owner: LocalDefId) -> Option<Ty<'_>> {
    match tcx.def_kind(owner) {
        DefKind::Fn | DefKind::AssocFn => {
            let sig = tcx.fn_sig(owner).instantiate_identity().skip_normalization().skip_binder();
            Some(sig.output())
        }
        DefKind::Closure => {
            let ty = tcx.type_of(owner).instantiate_identity().skip_normalization();
            match ty.kind() {
                ty::Closure(_, args) => Some(args.as_closure().sig().skip_binder().output()),
                ty::Coroutine(_, args) => Some(args.as_coroutine().return_ty()),
                _ => None,
            }
        }
        _ => None,
    }
}

/// The function or method the error came from, by its resolved path.
fn called<'tcx>(tcx: TyCtxt<'tcx>, typeck: &TypeckResults<'tcx>, expr: &'tcx Expr<'tcx>) -> Option<String> {
    let mut expr = expr;
    for _ in 0..8 {
        expr = match expr.kind {
            ExprKind::DropTemps(inner) | ExprKind::AddrOf(_, _, inner) => inner,
            // `read(path).map(..)`: the error comes from `read`.
            ExprKind::MethodCall(seg, receiver, ..)
                if matches!(seg.ident.as_str(), "map" | "map_err" | "and_then" | "inspect" | "inspect_err") =>
            {
                receiver
            }
            ExprKind::Match(scrutinee, _, MatchSource::AwaitDesugar) => match scrutinee.kind {
                ExprKind::Call(_, [inner]) => inner,
                _ => scrutinee,
            },
            _ => break,
        };
    }
    let did = match expr.kind {
        ExprKind::MethodCall(..) => typeck.type_dependent_def_id(expr.hir_id),
        ExprKind::Call(callee, _) => fn_def(typeck, callee),
        ExprKind::Path(QPath::Resolved(None, path)) => {
            return matches!(path.res, Res::Local(_)).then(|| format!("`{}`", snippet(tcx, expr.span)));
        }
        _ => None,
    }?;
    // `str::parse`, `std::fs::File::open`: name an inherent method by its type.
    if let Some(parent) = tcx.opt_parent(did)
        && matches!(tcx.def_kind(parent), DefKind::Impl { of_trait: false })
    {
        let self_ty = tcx.type_of(parent).instantiate_identity().skip_normalization();
        return Some(format!("{}::{}", type_text(tcx, self_ty), tcx.item_name(did)));
    }
    Some(with_no_trimmed_paths!(tcx.def_path_str(did)))
}

fn type_text<'tcx>(tcx: TyCtxt<'tcx>, ty: Ty<'tcx>) -> String {
    with_no_trimmed_paths!(match ty.kind() {
        ty::Adt(adt, _) if !adt.is_box() => tcx.def_path_str(adt.did()),
        _ => ty.to_string(),
    })
}

/// The source of `span` on one line, shortened; `..` when the source is not available (a
/// span in another crate's macro).
fn snippet(tcx: TyCtxt<'_>, span: Span) -> String {
    let Ok(text) = tcx.sess.source_map().span_to_snippet(span.source_callsite()) else {
        return "..".to_owned();
    };
    let flat: String = text.split_whitespace().collect::<Vec<_>>().join(" ");
    if flat.chars().count() > 40 {
        let short: String = flat.chars().take(37).collect();
        format!("{short}...")
    } else {
        flat
    }
}
