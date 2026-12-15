//! `log-and-swallow` and `error-source-erasure`: a self-contained walk over the crate's
//! function bodies (closures included) that records errors handled only by logging and
//! continuing, and errors converted in a way that drops their `source()` chain.

use std::path::Path;

use rustc_attr_ir::LangItem;
use rustc_hir::def::{CtorOf, DefKind, Res};
use rustc_hir::def_id::{DefId, LocalDefId};
use rustc_hir::intravisit::{self, Visitor};
use rustc_hir::{
    Arm, Block, CoroutineKind, CoroutineSource, Expr, ExprKind, HirId, LetStmt, MatchSource, Node,
    PatKind, QPath, Stmt, StmtKind,
};
use rustc_middle::hir::nested_filter;
use rustc_middle::ty::print::with_no_trimmed_paths;
use rustc_middle::ty::{self, CallerBoundsIterator, Ty, TyCtxt, TypeckResults};
use rustc_span::{Span, sym};

use rustc_infer::infer::TyCtxtInferExt;
use rustc_trait_selection::infer::InferCtxtExt;

use korsai::models::schema::ActiveModels;
use korsai::wire::{CrateFacts, RawLogSwallow, RawSourceErasure};

use crate::errors;
use crate::files::{span_end, span_location};
use crate::keys::KeyBuilder;
use crate::{paths, types};

/// Fills `facts.log_swallows` and `facts.source_erasures` for the crate being compiled.
pub fn extract<'tcx>(
    tcx: TyCtxt<'tcx>,
    keys: &KeyBuilder<'_, 'tcx>,
    models: &ActiveModels,
    ws_root: &Path,
    facts: &mut CrateFacts,
) {
    facts.log_swallows.clear();
    facts.source_erasures.clear();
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
        let mut finder = Finder {
            tcx,
            keys,
            models,
            ws_root,
            typeck: tcx.typeck(owner),
            facts,
        };
        finder.visit_body(body);
    }
}

struct Finder<'a, 'tcx> {
    tcx: TyCtxt<'tcx>,
    keys: &'a KeyBuilder<'a, 'tcx>,
    models: &'a ActiveModels,
    ws_root: &'a Path,
    typeck: &'tcx TypeckResults<'tcx>,
    facts: &'a mut CrateFacts,
}

impl<'tcx> Visitor<'tcx> for Finder<'_, 'tcx> {
    type NestedFilter = nested_filter::OnlyBodies;

    fn maybe_tcx(&mut self) -> Self::MaybeTyCtxt {
        self.tcx
    }

    fn visit_expr(&mut self, expr: &'tcx Expr<'tcx>) {
        if !expr.span.from_expansion() {
            self.check_expr(expr);
        }
        intravisit::walk_expr(self, expr);
    }

    fn visit_stmt(&mut self, stmt: &'tcx Stmt<'tcx>) {
        if !stmt.span.from_expansion()
            && let StmtKind::Let(local) = stmt.kind
        {
            self.check_let_else(local);
        }
        intravisit::walk_stmt(self, stmt);
    }
}

/// What an error branch does after logging.
#[derive(Clone, Copy)]
enum Then<'tcx> {
    /// Runs on after the `match` / `if` (the branch has type `()`).
    FallsThrough,
    /// `return expr` (`returned: true`), or `expr` as the branch's tail (`returned: false`).
    Value {
        expr: &'tcx Expr<'tcx>,
        returned: bool,
    },
    /// `continue` / `break`: skips one iteration on purpose; or falls through to a fallback
    /// after a success path that left early.
    Skips,
}

struct SwallowSite<'a, 'tcx> {
    site: &'tcx Expr<'tcx>,
    call: &'tcx Expr<'tcx>,
    err_ty: Ty<'tcx>,
    shape: &'a str,
    logger: &'a str,
}

struct Logged<'tcx> {
    inner: &'tcx Expr<'tcx>,
    err_ty: Ty<'tcx>,
    shape: &'static str,
    logger: String,
}

impl<'tcx> Finder<'_, 'tcx> {
    fn check_expr(&mut self, expr: &'tcx Expr<'tcx>) {
        match expr.kind {
            ExprKind::Match(scrutinee, arms, MatchSource::Normal) => {
                self.check_match(expr, scrutinee, arms);
                self.check_err_arms(expr, scrutinee, arms);
            }
            ExprKind::If(cond, then, otherwise) => {
                if let ExprKind::Let(let_expr) = cond.kind {
                    self.check_if_let(expr, let_expr, then, otherwise);
                    self.check_if_let_err(expr, let_expr, then);
                }
            }
            ExprKind::MethodCall(seg, receiver, args, _) => {
                let name = seg.ident.as_str();
                match name {
                    "unwrap_or_else" | "or_else"
                        if !errors::logged_result(self.tcx, receiver, self.models) =>
                    {
                        self.check_fallback_closure(expr, receiver, args, name);
                    }
                    "unwrap_or_else" | "unwrap_or" | "unwrap_or_default" => {
                        self.check_logged_fallback(expr, receiver, args, name);
                    }
                    "ok" => self.check_logged_ok(expr, receiver),
                    "map_err" => self.check_map_err(expr, receiver, args),
                    _ => {}
                }
            }
            _ => {}
        }
    }

    // ---- log-and-swallow ----

    fn check_match(
        &mut self,
        expr: &'tcx Expr<'tcx>,
        scrutinee: &'tcx Expr<'tcx>,
        arms: &'tcx [Arm<'tcx>],
    ) {
        let Some(err_ty) = self.notable_err_ty(scrutinee) else {
            return;
        };
        if errors::detect_expr(self.tcx, self.typeck, expr, self.models).is_some() {
            return;
        }
        // `Ok(v) => return v, Err(e) => warn!(..)`: the success path leaves, so falling
        // through runs the fallback written after the `match`.
        let ok_leaves = arms
            .iter()
            .any(|arm| !is_err_catch_all(arm.pat) && self.typeck.expr_ty(arm.body).is_never());
        for arm in arms {
            if arm.guard.is_some()
                || !is_err_catch_all(arm.pat)
                || self.comment_above(arm.span, self.typeck.hir_owner.def_id)
            {
                continue;
            }
            if let Some((logger, after)) = self.logs_only(arm.body) {
                let swallow = SwallowSite {
                    site: expr,
                    call: scrutinee,
                    err_ty,
                    shape: "`Err` arm",
                    logger: &logger,
                };
                self.judge_swallow(&swallow, falls_back(after, ok_leaves));
            }
        }
    }

    fn check_if_let(
        &mut self,
        expr: &'tcx Expr<'tcx>,
        let_expr: &'tcx rustc_hir::LetExpr<'tcx>,
        then: &'tcx Expr<'tcx>,
        otherwise: Option<&'tcx Expr<'tcx>>,
    ) {
        let Some(err_ty) = self.notable_err_ty(let_expr.init) else {
            return;
        };
        // `if let Err(e) = r { log }` or `if let Ok(v) = r { .. } else { log }`.
        let (branch, shape, ok_leaves) = if is_err_catch_all(let_expr.pat) {
            (then, "`if let Err` branch", false)
        } else if is_variant_pat(self.tcx, self.typeck, let_expr.pat, LangItem::ResultOk)
            && let Some(otherwise) = otherwise
        {
            (
                otherwise,
                "`else` branch of `if let Ok`",
                self.typeck.expr_ty(then).is_never(),
            )
        } else {
            return;
        };
        if let Some((logger, after)) = self.logs_only(branch) {
            let swallow = SwallowSite {
                site: expr,
                call: let_expr.init,
                err_ty,
                shape,
                logger: &logger,
            };
            self.judge_swallow(&swallow, falls_back(after, ok_leaves));
        }
    }

    fn check_let_else(&mut self, local: &'tcx LetStmt<'tcx>) {
        let Some(init) = local.init else {
            return;
        };
        // `let _ = r.inspect_err(|e| warn!(..));`
        if local.els.is_none() && matches!(local.pat.kind, PatKind::Wild) {
            self.check_logged_discard(init, init);
            return;
        }
        let Some(els) = local.els else {
            return;
        };
        if !is_variant_pat(self.tcx, self.typeck, local.pat, LangItem::ResultOk) {
            return;
        }
        let Some(err_ty) = self.notable_err_ty(init) else {
            return;
        };
        // `let .. else` must diverge, so only a `return` of a success value can swallow.
        if let Some((logger, after @ Then::Value { returned: true, .. })) =
            self.logs_only_block(els, els.span)
        {
            let swallow = SwallowSite {
                site: init,
                call: init,
                err_ty,
                shape: "`else` block of `let Ok(..) = .. else`",
                logger: &logger,
            };
            self.judge_swallow(&swallow, after);
        }
    }

    /// `r.unwrap_or_else(|e| { log; default })`, `r.or_else(|e| { log; Ok(default) })`.
    fn check_fallback_closure(
        &mut self,
        expr: &'tcx Expr<'tcx>,
        receiver: &'tcx Expr<'tcx>,
        args: &'tcx [Expr<'tcx>],
        method: &str,
    ) {
        let Some(err_ty) = self.notable_err_ty(receiver) else {
            return;
        };
        if !self.is_result_method(expr)
            || errors::detect_expr(self.tcx, self.typeck, expr, self.models).is_some()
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
        let Some((logger, Then::Value { expr: value, .. })) = self.logs_only(body.value) else {
            return;
        };
        if method == "unwrap_or_else" {
            let swallow = SwallowSite {
                site: expr,
                call: receiver,
                err_ty,
                shape: "`unwrap_or_else` closure",
                logger: &logger,
            };
            self.judge_swallow(
                &swallow,
                Then::Value {
                    expr: value,
                    returned: false,
                },
            );
        } else if is_lang_ctor(self.tcx, self.typeck, value, LangItem::ResultOk) {
            // `or_else` must give back `Ok(..)` to swallow; `Err(..)` re-raises.
            let swallow = SwallowSite {
                site: expr,
                call: receiver,
                err_ty,
                shape: "`or_else` closure",
                logger: &logger,
            };
            if self.returned_directly(expr) {
                self.judge_swallow(
                    &swallow,
                    Then::Value {
                        expr: value,
                        returned: true,
                    },
                );
            } else {
                self.judge_substitute(&swallow, &snippet(self.tcx, value.span));
            }
        }
    }

    /// `r.map_err(|e| log).unwrap_or_default()`, `.unwrap_or(x)`, `.unwrap_or_else(|()| x)`.
    fn check_logged_fallback(
        &mut self,
        expr: &'tcx Expr<'tcx>,
        receiver: &'tcx Expr<'tcx>,
        args: &'tcx [Expr<'tcx>],
        method: &str,
    ) {
        if !self.is_result_method(expr) {
            return;
        }
        let Some(logged) = self.logged(receiver) else {
            return;
        };
        let value = match (method, args) {
            ("unwrap_or_default", []) => Some("Default::default()".to_owned()),
            ("unwrap_or", [value]) => success_value(self.tcx, self.typeck, value),
            ("unwrap_or_else", [closure]) => match closure.kind {
                ExprKind::Closure(closure) => {
                    success_value(self.tcx, self.typeck, self.tcx.hir_body(closure.body).value)
                }
                _ => None,
            },
            _ => None,
        };
        let Some(value) = value else {
            return;
        };
        let shape = format!("{} before `.{method}()`", logged.shape);
        let swallow = SwallowSite {
            site: expr,
            call: logged.inner,
            err_ty: logged.err_ty,
            shape: &shape,
            logger: &logged.logger,
        };
        self.judge_substitute(&swallow, &value);
    }

    /// `r.inspect_err(|e| log).ok()` / `r.map_err(|e| log).ok()`, used as a value or as a
    /// statement.
    fn check_logged_ok(&mut self, expr: &'tcx Expr<'tcx>, receiver: &'tcx Expr<'tcx>) {
        if !self.is_result_method(expr) {
            return;
        }
        // `.ok()?` turns the failure into `None` for the caller.
        match self.tcx.parent_hir_node(expr.hir_id) {
            Node::Expr(Expr {
                kind: ExprKind::Call(_, _),
                span,
                ..
            }) if span.from_expansion() => return,
            Node::Expr(Expr {
                kind: ExprKind::Match(_, _, MatchSource::TryDesugar(_)),
                ..
            }) => return,
            Node::Stmt(Stmt {
                kind: StmtKind::Semi(_),
                ..
            }) => {
                self.check_logged_discard(expr, receiver);
                return;
            }
            _ => {}
        }
        if self.returned_directly(expr) {
            return;
        }
        let Some(logged) = self.logged(receiver) else {
            return;
        };
        let shape = format!("{} before `.ok()`", logged.shape);
        let swallow = SwallowSite {
            site: expr,
            call: logged.inner,
            err_ty: logged.err_ty,
            shape: &shape,
            logger: &logged.logger,
        };
        self.judge_substitute(&swallow, "None");
    }

    /// `r.inspect_err(|e| log).ok();`, `let _ = r.map_err(|e| log);`: logged, then dropped.
    fn check_logged_discard(&mut self, site: &'tcx Expr<'tcx>, result: &'tcx Expr<'tcx>) {
        let Some(logged) = self.logged(result) else {
            return;
        };
        let swallow = SwallowSite {
            site,
            call: logged.inner,
            err_ty: logged.err_ty,
            shape: logged.shape,
            logger: &logged.logger,
        };
        self.judge_swallow(&swallow, Then::FallsThrough);
    }

    fn notable_err_ty(&self, call: &'tcx Expr<'tcx>) -> Option<Ty<'tcx>> {
        let err_ty = errors::result_err_ty(self.tcx, self.typeck.expr_ty_adjusted(call))?;
        (!self.benign(call, err_ty)).then_some(err_ty)
    }

    /// `r.map_err(|e| log)` / `r.inspect_err(|e| log)` whose closure only logs: `r`, its
    /// error type, the shape and the logging macro.
    fn logged(&self, expr: &'tcx Expr<'tcx>) -> Option<Logged<'tcx>> {
        let ExprKind::MethodCall(seg, inner, [closure], _) = expr.kind else {
            return None;
        };
        let shape = match seg.ident.as_str() {
            "map_err" => "`map_err` closure",
            "inspect_err" => "`inspect_err` closure",
            _ => return None,
        };
        if !self.is_result_method(expr) || self.has_comment(closure.span) {
            return None;
        }
        let ExprKind::Closure(closure) = closure.kind else {
            return None;
        };
        let body = self.tcx.hir_body(closure.body);
        let Some((logger, Then::FallsThrough)) = self.logs_only(body.value) else {
            return None;
        };
        let err_ty = self.notable_err_ty(inner)?;
        Some(Logged {
            inner,
            err_ty,
            shape,
            logger,
        })
    }

    /// Whether the value of `expr` is what its body returns: through blocks, and as the
    /// tail of a `match` arm or an `if` branch.
    fn returned_directly(&self, expr: &Expr<'_>) -> bool {
        let mut child = expr.hir_id;
        for (parent, node) in self.tcx.hir_parent_iter(expr.hir_id) {
            match node {
                Node::Expr(Expr {
                    kind: ExprKind::Ret(_) | ExprKind::Closure(..),
                    ..
                }) => return true,
                Node::Expr(Expr {
                    kind: ExprKind::Block(..) | ExprKind::DropTemps(..),
                    ..
                }) => {}
                Node::Block(block) if block.expr.is_some_and(|tail| tail.hir_id == child) => {}
                Node::Arm(arm) if arm.body.hir_id == child => {}
                Node::Expr(Expr {
                    kind: ExprKind::Match(scrutinee, _, MatchSource::Normal),
                    ..
                }) if scrutinee.hir_id != child => {}
                Node::Expr(Expr {
                    kind: ExprKind::If(cond, _, Some(_)),
                    ..
                }) if cond.hir_id != child => {}
                _ => return matches!(node, Node::Item(_) | Node::ImplItem(_) | Node::TraitItem(_)),
            }
            child = parent;
        }
        false
    }

    /// Classifies a branch whose statements only log: what it does once it has logged.
    /// `None` when the branch does anything else (computes, records, exits, re-raises), or
    /// carries a comment.
    fn logs_only(&self, branch: &'tcx Expr<'tcx>) -> Option<(String, Then<'tcx>)> {
        if branch.span.from_expansion() {
            return errors::logging_macro(
                self.tcx,
                branch.span,
                errors::LogFilter::Problems,
                self.models,
            )
            .map(|logger| (logger, Then::FallsThrough));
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
        if self.has_comment(span) {
            return None;
        }
        let mut logger = None;
        let mut after = Then::FallsThrough;
        let count = block.stmts.len();
        for (at, stmt) in block.stmts.iter().enumerate() {
            let last = at + 1 == count && block.expr.is_none();
            match stmt.kind {
                StmtKind::Semi(expr) | StmtKind::Expr(expr) => {
                    if let Some(name) = errors::logging_macro(
                        self.tcx,
                        expr.span,
                        errors::LogFilter::Problems,
                        self.models,
                    ) {
                        logger.get_or_insert(name);
                    } else if last {
                        after = terminal(expr)?;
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
            if let Some(name) = errors::logging_macro(
                self.tcx,
                tail.span,
                errors::LogFilter::Problems,
                self.models,
            ) {
                logger.get_or_insert(name);
            } else {
                after = terminal(tail).unwrap_or(Then::Value {
                    expr: tail,
                    returned: false,
                });
            }
        }
        logger.map(|logger| (logger, after))
    }

    /// Any comment in `span` (but a suppression, left to the suppression pass): the
    /// author wrote down why the branch only logs.
    fn has_comment(&self, span: Span) -> bool {
        self.tcx
            .sess
            .source_map()
            .span_to_snippet(span)
            .is_ok_and(|text| says_something(&errors::split_comments(&text).comments))
    }

    /// A plain `//` comment on the line above `span`, inside the function `owner` (one above
    /// its signature speaks of the function).
    fn comment_above(&self, span: Span, owner: LocalDefId) -> bool {
        let source_map = self.tcx.sess.source_map();
        let (Ok(first), Ok(signature)) = (
            source_map.lookup_line(span.lo()),
            source_map.lookup_line(self.tcx.def_span(owner).lo()),
        ) else {
            return false;
        };
        first
            .line
            .checked_sub(1)
            .filter(|&line| line > signature.line)
            .and_then(|line| first.sf.get_line(line))
            .is_some_and(|text| {
                let text = text.trim_start();
                !text.starts_with("///")
                    && !text.starts_with("//!")
                    && text.strip_prefix("//").is_some_and(says_something)
            })
    }

    /// A stated intent near `site`: a plain comment on the line above it or above the
    /// statement holding it, or a doc comment of the function that speaks of failure.
    fn intent_stated(&self, site: &Expr<'_>, owner: LocalDefId) -> bool {
        let stmt_span = self
            .tcx
            .hir_parent_iter(site.hir_id)
            .take_while(|(_, node)| {
                !matches!(node, Node::Item(_) | Node::ImplItem(_) | Node::TraitItem(_))
            })
            .find_map(|(_, node)| match node {
                Node::Stmt(stmt) => Some(stmt.span),
                Node::LetStmt(local) => Some(local.span),
                _ => None,
            });
        self.comment_above(site.span, owner)
            || stmt_span.is_some_and(|span| self.comment_above(span, owner))
            || doc_speaks_of_failure(&self.doc_comment(owner))
    }

    /// The `///` lines above the function's signature.
    fn doc_comment(&self, owner: LocalDefId) -> String {
        let source_map = self.tcx.sess.source_map();
        let Ok(first) = source_map.lookup_line(self.tcx.def_span(owner).lo()) else {
            return String::new();
        };
        let mut lines = Vec::new();
        let mut line = first.line;
        while let Some(above) = line.checked_sub(1).and_then(|at| first.sf.get_line(at)) {
            let text = above.trim();
            if let Some(doc) = text.strip_prefix("///") {
                lines.push(doc.trim().to_owned());
            } else if !text.starts_with("#[") {
                break;
            }
            line -= 1;
        }
        lines.reverse();
        lines.join("\n")
    }

    /// Reports `swallow` when what it does after logging lets the function go on as if the
    /// call had succeeded, in a function that could have propagated the error.
    fn judge_swallow(&mut self, swallow: &SwallowSite<'_, 'tcx>, after: Then<'tcx>) {
        match after {
            Then::Skips => {}
            Then::FallsThrough => {
                // Inside a loop, falling through moves on to the next item or attempt: the
                // loop decides (a retry, or a batch that skips what fails).
                if !self.in_loop(swallow.site.hir_id)
                    && self.main_effect(swallow.site, swallow.call)
                {
                    self.record_swallow(swallow, "continues".to_owned());
                }
            }
            Then::Value {
                expr: value,
                returned,
            } => {
                if returned || self.returned_directly(swallow.site) {
                    // `Ok((None, Err(why)))`: the failure goes on as data.
                    if is_lang_ctor(self.tcx, self.typeck, value, LangItem::ResultOk)
                        && !holds_err(self.tcx, self.typeck, value)
                    {
                        let outcome = format!("returns `{}`", snippet(self.tcx, value.span));
                        self.record_swallow(swallow, outcome);
                    }
                } else if let Some(substitute) = success_value(self.tcx, self.typeck, value) {
                    self.judge_substitute(swallow, &substitute);
                }
            }
        }
    }

    /// A stand-in value the code goes on with: reported unless one iteration of a loop gets
    /// it (the loop decides, as above) or more fallible work follows.
    fn judge_substitute(&mut self, swallow: &SwallowSite<'_, 'tcx>, substitute: &str) {
        if !self.in_loop(swallow.site.hir_id) && self.main_effect(swallow.site, swallow.call) {
            self.record_swallow(swallow, format!("continues with `{substitute}`"));
        }
    }

    /// Whether the swallowed call is the function's main effect: no other fallible work (a
    /// `?`, or a call returning `Result`) runs after it, so the function's `Ok(..)` reports
    /// this call's success. A call followed by more fallible work is a step among others
    /// (an optional extra, one step of a polling pass, a cache refresh), whose failure the
    /// function may well survive.
    fn main_effect(&self, site: &'tcx Expr<'tcx>, call: &'tcx Expr<'tcx>) -> bool {
        let tcx = self.tcx;
        if !self.unconditional(site.hir_id) {
            return false;
        }
        // A `Result` kept in a local (`let (a, b) = join!(..)`) was made where it was bound.
        let start = if let ExprKind::Path(QPath::Resolved(None, path)) =
            errors::peel_await_and_drop(call).kind
            && let Res::Local(binding) = path.res
        {
            tcx.hir_parent_iter(binding)
                .find_map(|(_, node)| match node {
                    Node::LetStmt(local) => Some(local.span.hi()),
                    Node::Param(param) => Some(param.span.hi()),
                    _ => None,
                })
                .unwrap_or_else(|| site.span.lo())
        } else {
            site.span.lo()
        };
        let owner = tcx.hir_enclosing_body_owner(site.hir_id);
        let body = tcx.hir_body_owned_by(owner);
        let mut later = Fallible {
            tcx,
            typeck: self.typeck,
            start,
            site: site.span,
            found: false,
        };
        later.visit_expr(body.value);
        !later.found
    }

    /// Whether `hir_id` runs on every path through its body: not in an `if` branch or a
    /// `match` arm (a step taken only when there is something to do is an extra).
    fn unconditional(&self, hir_id: HirId) -> bool {
        let mut child = hir_id;
        for (parent, node) in self.tcx.hir_parent_iter(hir_id) {
            match node {
                Node::Arm(_) => return false,
                Node::Expr(Expr {
                    kind: ExprKind::If(cond, ..),
                    ..
                }) if cond.hir_id != child => return false,
                Node::Expr(Expr {
                    kind: ExprKind::Closure(..),
                    ..
                })
                | Node::Item(_)
                | Node::ImplItem(_)
                | Node::TraitItem(_) => return true,
                _ => {}
            }
            child = parent;
        }
        true
    }

    fn record_swallow(&mut self, swallow: &SwallowSite<'_, 'tcx>, outcome: String) {
        if !self.propagates(swallow.site.hir_id) {
            return;
        }
        let owner = self.typeck.hir_owner.def_id;
        if errors::explained_by_comment(self.tcx, swallow.site.span)
            || errors::builds_errors(self.tcx, owner, self.models)
            || self.intent_stated(swallow.site, owner)
        {
            return;
        }
        let (Some(file), line, column) = span_location(self.tcx, self.ws_root, swallow.site.span)
        else {
            return;
        };
        let body_owner = self.tcx.hir_enclosing_body_owner(swallow.site.hir_id);
        self.facts.log_swallows.push(RawLogSwallow {
            file,
            line,
            column,
            end: span_end(self.tcx, swallow.site.span),
            module: self.keys.module_path(owner.to_def_id()),
            holder: self.keys.holder(owner.to_def_id()),
            shape: swallow.shape.to_owned(),
            error: types::path_text(self.tcx, swallow.err_ty),
            call: called(self.tcx, self.typeck, swallow.call),
            logger: swallow.logger.to_owned(),
            outcome,
            returns: format!(
                "{} returns `Result`",
                body_owner_name(self.tcx, owner, body_owner)
            ),
        });
    }

    /// Whether the innermost function or closure around `hir_id` returns `Result`, so the
    /// error could have been propagated with `?`. (`Option` is no error channel: `None`
    /// cannot carry the failure.)
    fn propagates(&self, hir_id: HirId) -> bool {
        let owner = self.tcx.hir_enclosing_body_owner(hir_id);
        body_output(self.tcx, owner).is_some_and(|output| {
            matches!(output.kind(), ty::Adt(adt, _) if self.tcx.is_diagnostic_item(sym::Result, adt.did()))
        })
    }

    fn in_loop(&self, hir_id: HirId) -> bool {
        for (_, node) in self.tcx.hir_parent_iter(hir_id) {
            match node {
                Node::Expr(Expr {
                    kind: ExprKind::Loop(..),
                    ..
                }) => return true,
                Node::Expr(Expr {
                    kind: ExprKind::Closure(..),
                    ..
                })
                | Node::Item(_)
                | Node::ImplItem(_)
                | Node::TraitItem(_) => return false,
                _ => {}
            }
        }
        false
    }

    /// Errors not worth reporting when logged: types that are no `std::error::Error`
    /// (`Result<_, &str>` reasons used for control flow), error types whose failure only
    /// means "nothing to do" (`silent-error` skips them too), and calls whose failure is
    /// benign.
    fn benign(&self, call: &'tcx Expr<'tcx>, err_ty: Ty<'tcx>) -> bool {
        !self.carries_chain(self.typeck.hir_owner.def_id, err_ty)
            || errors::is_ignored_err_type(self.tcx, err_ty, self.models)
            || errors::is_benign_discarded_expr(self.tcx, self.typeck, call, self.models)
    }

    fn is_result_method(&self, call: &Expr<'_>) -> bool {
        self.typeck
            .type_dependent_def_id(call.hir_id)
            .and_then(|did| inherent_impl_adt(self.tcx, did))
            .is_some_and(|adt| self.tcx.is_diagnostic_item(sym::Result, adt))
    }

    // ---- error-source-erasure ----

    /// `.map_err(|e| X(e.to_string()))`, `.map_err(|e| anyhow!("{e}"))`, ...: the closure
    /// only turns the error into text, and the target error type could have kept it.
    fn check_map_err(
        &mut self,
        expr: &'tcx Expr<'tcx>,
        receiver: &'tcx Expr<'tcx>,
        args: &'tcx [Expr<'tcx>],
    ) {
        if !self.is_result_method(expr) {
            return;
        }
        let [closure_expr] = args else {
            return;
        };
        let ExprKind::Closure(closure) = closure_expr.kind else {
            return;
        };
        let (Some(source), Some(target)) = (
            errors::result_err_ty(self.tcx, self.typeck.expr_ty_adjusted(receiver)),
            errors::result_err_ty(self.tcx, self.typeck.expr_ty(expr)),
        ) else {
            return;
        };
        let body = self.tcx.hir_body(closure.body);
        // `map_err(|_| X::Something)` is left alone: on the corpus it replaced
        // low-information parse errors with a user-facing message, or kept secrets out of
        // the message, every time.
        let [param] = body.params else {
            return;
        };
        let PatKind::Binding(_, binding, _, None) = param.pat.kind else {
            return;
        };
        let conversion = Conversion {
            site: expr.span,
            call: receiver,
            source,
            target: Some(target),
            binding,
            scope: body.value,
            text: closure_expr.span,
            shape: "`map_err`",
        };
        self.judge_erasure(&conversion);
    }

    /// `Err(e) => Err(anyhow!("read: {e}"))`, `Err(e) => return Err(X(e.to_string()))`,
    /// `Err(e) => bail!("{e}")`: an `Err` arm that rebuilds the error from its text.
    fn check_err_arms(
        &mut self,
        expr: &'tcx Expr<'tcx>,
        scrutinee: &'tcx Expr<'tcx>,
        arms: &'tcx [Arm<'tcx>],
    ) {
        let Some(source) = errors::result_err_ty(self.tcx, self.typeck.expr_ty_adjusted(scrutinee))
        else {
            return;
        };
        for arm in arms {
            if arm.guard.is_some() || arm.span.from_expansion() || expr.span.from_expansion() {
                continue;
            }
            let Some(binding) = err_binding(self.tcx, self.typeck, arm.pat) else {
                continue;
            };
            let conversion = Conversion {
                site: arm.span,
                call: scrutinee,
                source,
                target: None,
                binding,
                scope: arm.body,
                text: arm.body.span.source_callsite(),
                shape: "the `Err` arm",
            };
            self.judge_erasure(&conversion);
        }
    }

    /// `if let Err(e) = r { return Err(anyhow!("{e}")) }`.
    fn check_if_let_err(
        &mut self,
        expr: &'tcx Expr<'tcx>,
        let_expr: &'tcx rustc_hir::LetExpr<'tcx>,
        then: &'tcx Expr<'tcx>,
    ) {
        let Some(source) =
            errors::result_err_ty(self.tcx, self.typeck.expr_ty_adjusted(let_expr.init))
        else {
            return;
        };
        let Some(binding) = err_binding(self.tcx, self.typeck, let_expr.pat) else {
            return;
        };
        let conversion = Conversion {
            site: expr.span,
            call: let_expr.init,
            source,
            target: None,
            binding,
            scope: then,
            text: then.span.source_callsite(),
            shape: "the `if let Err` branch",
        };
        self.judge_erasure(&conversion);
    }

    /// Reports a conversion whose only uses of the error turn it into text that becomes an
    /// error type able to keep the error itself.
    fn judge_erasure(&mut self, conversion: &Conversion<'tcx>) {
        let tcx = self.tcx;
        let owner = self.typeck.hir_owner.def_id;
        let source = conversion.source;
        if !self.carries_chain(owner, source) || !self.can_be_kept(owner, source) {
            return;
        }
        let mut uses = Uses {
            binding: conversion.binding,
            found: Vec::new(),
        };
        uses.visit_expr(conversion.scope);
        let root = conversion.scope.hir_id;
        let mut text_use = None;
        for &use_id in &uses.found {
            // `warn!("{e}")` beside the conversion only reports it.
            if self.in_logging_macro(use_id, root) {
                continue;
            }
            match self.classify_use(use_id, root) {
                Use::Text(how, at) => {
                    // An `Err` arm must hand the text to an `Err(..)` it builds.
                    let target = conversion.target.or_else(|| self.err_built_from(at, root));
                    if let Some(target) = target {
                        text_use.get_or_insert((how, at, target));
                    }
                }
                Use::Inspects => {}
                Use::Keeps => return,
            }
        }
        let Some((via, at, target)) = text_use else {
            return;
        };
        let sink = self.text_sink(at, root);
        // `redact(&e.to_string())`: the text is worked on before it becomes the error.
        if sink.is_some_and(|sink| errors::is_string_type(tcx, self.typeck.expr_ty(sink))) {
            return;
        }
        let Some(holds) = self
            .holds_source(owner, target, source)
            .or_else(|| sink.and_then(|sink| self.sibling_taking_error(sink)))
        else {
            return;
        };
        // `format!("{e:#}")` of an `anyhow::Error` / `eyre::Report` renders its whole chain
        // into the text on purpose.
        let renders_chain = matches!(source.kind(), ty::Adt(adt, _) if is_anyhow_like(tcx, adt.did(), self.models))
            && tcx
                .sess
                .source_map()
                .span_to_snippet(conversion.text)
                .is_ok_and(|snippet| snippet.contains(":#}") || snippet.contains(":#?}"));
        if renders_chain
            || errors::explained_by_comment(tcx, conversion.site)
            || self.has_intent_comment(conversion.text)
        {
            return;
        }
        let (Some(file), line, column) = span_location(tcx, self.ws_root, conversion.site) else {
            return;
        };
        let owner = owner.to_def_id();
        self.facts.source_erasures.push(RawSourceErasure {
            file,
            line,
            column,
            end: span_end(tcx, conversion.site),
            module: self.keys.module_path(owner),
            holder: self.keys.holder(owner),
            error: types::path_text(tcx, source),
            call: called(tcx, self.typeck, conversion.call),
            target: types::path_text(tcx, target),
            via,
            holds,
            shape: conversion.shape.to_owned(),
        });
    }

    fn has_intent_comment(&self, span: Span) -> bool {
        self.tcx
            .sess
            .source_map()
            .span_to_snippet(span)
            .is_ok_and(|text| errors::states_intent(&errors::split_comments(&text).comments))
    }

    /// Whether the use sits in the arguments of a logging macro, below `root`.
    fn in_logging_macro(&self, use_id: HirId, root: HirId) -> bool {
        for (parent, node) in self.tcx.hir_parent_iter(use_id) {
            let Node::Expr(expr) = node else {
                return false;
            };
            if errors::logging_macro(self.tcx, expr.span, errors::LogFilter::Any, self.models)
                .is_some()
            {
                return true;
            }
            if parent == root {
                return false;
            }
        }
        false
    }

    /// The error type of the `Err(..)` built around the text made at `at`, below `root`
    /// (by source position: macros such as `anyhow!` pass the text through locals).
    fn err_built_from(&self, at: HirId, root: HirId) -> Option<Ty<'tcx>> {
        let text = self.tcx.hir_span(at).source_callsite();
        for (id, node) in self.tcx.hir_parent_iter(at) {
            if let Node::Expr(expr) = node
                && let ExprKind::Call(_, [arg]) = expr.kind
                && arg.span.source_callsite().contains(text)
                && is_lang_ctor(self.tcx, self.typeck, expr, LangItem::ResultErr)
            {
                return Some(self.typeck.expr_ty(arg));
            }
            if id == root {
                return None;
            }
        }
        None
    }

    /// The call the text made at `at` is first handed to (`X::custom_str(&text)`,
    /// `redact(&text)`), past the formatting macro's own code, borrows and method calls on
    /// the text itself.
    fn text_sink(&self, at: HirId, root: HirId) -> Option<&'tcx Expr<'tcx>> {
        let mut text = self.tcx.hir_span(at).source_callsite();
        for (id, node) in self.tcx.hir_parent_iter(at) {
            let span = self.tcx.hir_span(id);
            if !span.from_expansion() {
                let Node::Expr(expr) = node else {
                    return None;
                };
                let holds = |part: &Expr<'_>| part.span.source_callsite().contains(text);
                match expr.kind {
                    ExprKind::AddrOf(..) | ExprKind::DropTemps(_) => {}
                    ExprKind::MethodCall(_, receiver, ..) if holds(receiver) => {}
                    ExprKind::MethodCall(_, _, args, _) if args.iter().any(holds) => {
                        return Some(expr);
                    }
                    ExprKind::Call(callee, args) if args.iter().any(holds) => {
                        return errors::fn_def(self.typeck, callee).map(|_| expr);
                    }
                    _ => return None,
                }
                text = span;
            }
            if id == root {
                return None;
            }
        }
        None
    }

    /// `TransportErrorKind::custom_str(&text)` where the same type's
    /// `custom(err: impl Error + Send + Sync)` builds the same error from the error itself:
    /// an associated function without `self` whose one parameter is bounded by
    /// `std::error::Error` or `Into<Box<dyn Error ..>>`, returning the same type.
    fn sibling_taking_error(&self, sink: &'tcx Expr<'tcx>) -> Option<String> {
        let tcx = self.tcx;
        let did = match sink.kind {
            ExprKind::Call(callee, _) => errors::fn_def(self.typeck, callee),
            ExprKind::MethodCall(..) => self.typeck.type_dependent_def_id(sink.hir_id),
            _ => None,
        }?;
        let self_adt = inherent_impl_adt(tcx, did)?;
        let output_adt = |fn_did: DefId| match tcx
            .fn_sig(fn_did)
            .instantiate_identity()
            .skip_normalization()
            .skip_binder()
            .output()
            .kind()
        {
            ty::Adt(adt, _) => Some(adt.did()),
            _ => None,
        };
        let made = output_adt(did)?;
        let error = errors::error_trait(tcx)?;
        let into = tcx.get_diagnostic_item(sym::Into);
        for &other_impl in tcx.inherent_impls(self_adt) {
            for item in tcx.associated_items(other_impl).in_definition_order() {
                if !item.is_fn()
                    || item.is_method()
                    || item.def_id == did
                    || output_adt(item.def_id) != Some(made)
                {
                    continue;
                }
                let sig = tcx
                    .fn_sig(item.def_id)
                    .instantiate_identity()
                    .skip_normalization()
                    .skip_binder();
                let [input] = sig.inputs() else {
                    continue;
                };
                if matches!(input.kind(), ty::Param(_))
                    && self.param_takes_error(item.def_id, *input, error, into)
                {
                    return Some(format!(
                        "`{}` builds it from the error itself",
                        with_no_trimmed_paths!(tcx.def_path_str(item.def_id))
                    ));
                }
            }
        }
        None
    }

    fn param_takes_error(
        &self,
        fn_did: DefId,
        input: Ty<'tcx>,
        error: DefId,
        into: Option<DefId>,
    ) -> bool {
        self.tcx
            .param_env(fn_did)
            .caller_bounds()
            .trait_clauses(self.tcx)
            .with_self_ty(input)
            .iter()
            .any(|clause| {
                let clause = clause.skip_binder();
                let tr = clause.def_id();
                tr == error
                    || (Some(tr) == into
                        && clause
                            .trait_ref
                            .args
                            .types()
                            .nth(1)
                            .is_some_and(|boxed| self.field_holds_error(boxed)))
            })
    }

    /// How one use of the error binding treats the error.
    fn classify_use(&self, use_id: HirId, root: HirId) -> Use {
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
                return Use::Text(how, expr.hir_id);
            }
            match expr.kind {
                ExprKind::AddrOf(..) | ExprKind::DropTemps(_) => {}
                ExprKind::MethodCall(_, receiver, ..) if receiver.hir_id == child => {
                    let Some(did) = self.typeck.type_dependent_def_id(expr.hir_id) else {
                        return Use::Keeps;
                    };
                    if is_to_string(tcx, did) {
                        return Use::Text("`to_string()`".to_owned(), expr.hir_id);
                    }
                    // `e.into()` keeps the error; `e.into_inner()`, `e.root_cause()` give
                    // back an error, followed further; `e.kind()`, `e.status()` read data off
                    // it.
                    if matches!(tcx.item_name(did).as_str(), "into" | "from") {
                        return Use::Keeps;
                    }
                    if !self.carries_chain(self.typeck.hir_owner.def_id, self.typeck.expr_ty(expr))
                    {
                        return Use::Inspects;
                    }
                }
                ExprKind::Call(callee, call_args)
                    if call_args.iter().any(|arg| arg.hir_id == child) =>
                {
                    return match errors::fn_def(self.typeck, callee) {
                        Some(did) if is_error_msg(tcx, did, self.models) => Use::Text(
                            format!("`{}`", with_no_trimmed_paths!(tcx.def_path_str(did))),
                            expr.hir_id,
                        ),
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
                .and_then(|did| tcx.get_diagnostic_name(did))
                .is_some_and(|name| name.as_str() == "Error"),
            ty::Param(_) => {
                let error = errors::error_trait(tcx);
                tcx.param_env(owner)
                    .caller_bounds()
                    .trait_clauses(tcx)
                    .with_self_ty(ty)
                    .iter()
                    .any(|clause| Some(clause.skip_binder().def_id()) == error)
            }
            ty::Adt(adt, args) if adt.is_box() => self.carries_chain(owner, args.type_at(0)),
            ty::Adt(..) => is_chain_type(tcx, ty, self.models),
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
        [
            tcx.get_diagnostic_item(sym::Send),
            tcx.lang_items().sync_trait(),
        ]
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
    fn holds_source(
        &self,
        owner: LocalDefId,
        target: Ty<'tcx>,
        source: Ty<'tcx>,
    ) -> Option<String> {
        let tcx = self.tcx;
        let ty::Adt(adt, args) = target.kind() else {
            return None;
        };
        let name = with_no_trimmed_paths!(tcx.def_path_str(adt.did()));
        if adt.is_box() {
            let inner = args.type_at(0);
            return matches!(inner.kind(), ty::Dynamic(..)).then(|| {
                format!(
                    "`{}` can hold the error itself",
                    types::path_text(tcx, target)
                )
            });
        }
        if is_anyhow_like(tcx, adt.did(), self.models) {
            return Some(format!(
                "`{name}` keeps the cause chain with `.context(..)` / `.with_context(..)`"
            ));
        }
        if is_io_error(tcx, adt.did()) {
            return Some(format!(
                "`{name}` can wrap the error as its source (`std::io::Error::other(e)`)"
            ));
        }
        if !self.keys.is_workspace_def(adt.did()) {
            return None;
        }
        for variant in adt.variants() {
            for field in &variant.fields {
                let field_ty = field.ty(tcx, args).skip_normalization();
                if self.field_holds_error(field_ty)
                    && (self.field_accepts(owner, field_ty, source)
                        || self.has_source_to_keep(source))
                {
                    let owner = if adt.is_enum() {
                        format!("{name}::{}", variant.name)
                    } else {
                        name.clone()
                    };
                    let held = if field
                        .name
                        .as_str()
                        .starts_with(|c: char| c.is_ascii_digit())
                    {
                        String::new()
                    } else {
                        format!(" in `{}`", field.name)
                    };
                    return Some(format!(
                        "`{owner}` holds a `{}`{held}, so `{name}` can carry a source",
                        types::path_text(tcx, field_ty)
                    ));
                }
            }
        }
        None
    }

    /// The field could keep the erased error itself: the error converts into the type the field
    /// holds (`Box<dyn Error>`, its own type, a type it has a `From` for). A variant that holds
    /// an unrelated error type is no evidence for the variant that receives the text.
    fn field_accepts(&self, owner: LocalDefId, field_ty: Ty<'tcx>, source: Ty<'tcx>) -> bool {
        let tcx = self.tcx;
        let held = match field_ty.kind() {
            ty::Adt(adt, args)
                if tcx.is_diagnostic_item(sym::Option, adt.did())
                    || tcx.is_diagnostic_item(sym::Arc, adt.did())
                    || tcx.is_diagnostic_item(sym::Rc, adt.did()) =>
            {
                args.type_at(0)
            }
            _ => field_ty,
        };
        let Some(into) = tcx.get_diagnostic_item(sym::Into) else {
            return false;
        };
        let infcx = tcx.infer_ctxt().build(ty::TypingMode::non_body_analysis());
        infcx
            .type_implements_trait(into, [source, held], tcx.param_env(owner))
            .must_apply_modulo_regions()
    }

    /// The erased error is a workspace type that holds an error itself, so the chain below it is
    /// ours to keep. A leaf error (a syntax error, `Utf8Error`) has none.
    fn has_source_to_keep(&self, source: Ty<'tcx>) -> bool {
        let tcx = self.tcx;
        let ty::Adt(adt, args) = source.kind() else {
            return false;
        };
        self.keys.is_workspace_def(adt.did())
            && adt
                .all_fields()
                .any(|field| self.field_holds_error(field.ty(tcx, args).skip_normalization()))
    }

    fn field_holds_error(&self, ty: Ty<'tcx>) -> bool {
        let tcx = self.tcx;
        match ty.kind() {
            ty::Dynamic(preds, ..) => preds
                .principal_def_id()
                .and_then(|did| tcx.get_diagnostic_name(did))
                .is_some_and(|name| name.as_str() == "Error"),
            ty::Adt(adt, args)
                if adt.is_box()
                    || tcx.is_diagnostic_item(sym::Option, adt.did())
                    || tcx.is_diagnostic_item(sym::Arc, adt.did())
                    || tcx.is_diagnostic_item(sym::Rc, adt.did()) =>
            {
                self.field_holds_error(args.type_at(0))
            }
            ty::Adt(..) => is_chain_type(tcx, ty, self.models),
            _ => false,
        }
    }
}

/// One place where an error may be rebuilt from its text: a `map_err` closure or an `Err`
/// branch.
struct Conversion<'tcx> {
    /// Where it is reported.
    site: Span,
    /// The expression the error comes from.
    call: &'tcx Expr<'tcx>,
    source: Ty<'tcx>,
    /// The error type built (`map_err`'s); `None` for a branch, where it is the `Err(..)`
    /// built from the text.
    target: Option<Ty<'tcx>>,
    /// The error's binding and the code that sees it.
    binding: HirId,
    scope: &'tcx Expr<'tcx>,
    /// The source searched for comments and `{e:#}`.
    text: Span,
    shape: &'static str,
}

enum Use {
    /// The error is turned into text (`to_string()`, `format!`, `anyhow!("{e}")`, `Error::msg`)
    /// by the expression given.
    Text(String, HirId),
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
fn holds_err<'tcx>(
    tcx: TyCtxt<'tcx>,
    typeck: &'tcx TypeckResults<'tcx>,
    value: &'tcx Expr<'tcx>,
) -> bool {
    struct HasErr<'a, 'tcx> {
        tcx: TyCtxt<'tcx>,
        typeck: &'a TypeckResults<'tcx>,
        found: bool,
    }
    impl<'tcx> Visitor<'tcx> for HasErr<'_, 'tcx> {
        fn visit_expr(&mut self, expr: &'tcx Expr<'tcx>) {
            self.found |= is_lang_ctor(self.tcx, self.typeck, expr, LangItem::ResultErr);
            if !self.found {
                intravisit::walk_expr(self, expr);
            }
        }
    }
    let mut finder = HasErr {
        tcx,
        typeck,
        found: false,
    };
    finder.visit_expr(value);
    finder.found
}

/// Fallible work in a body after `start`, outside `site`: a `?`, or a call or `.await`
/// giving a `Result` (but `Ok(..)` / `Err(..)` and adapters of a `Result` or `Option` such as
/// `map_err` or `context`).
struct Fallible<'a, 'tcx> {
    tcx: TyCtxt<'tcx>,
    typeck: &'a TypeckResults<'tcx>,
    start: rustc_span::BytePos,
    site: Span,
    found: bool,
}

impl<'tcx> Visitor<'tcx> for Fallible<'_, 'tcx> {
    fn visit_expr(&mut self, expr: &'tcx Expr<'tcx>) {
        // `?` on the swallowed result itself: no further work.
        if self.found
            || matches!(expr.kind, ExprKind::Match(Expr { kind: ExprKind::Call(_, [inner]), .. }, _, MatchSource::TryDesugar(_))
                if self.site.contains(inner.span))
        {
            return;
        }
        let at = expr.span.source_callsite();
        if at.lo() >= self.start && !self.site.contains(at) && self.fallible(expr) {
            self.found = true;
            return;
        }
        intravisit::walk_expr(self, expr);
    }
}

impl<'tcx> Fallible<'_, 'tcx> {
    fn fallible(&self, expr: &'tcx Expr<'tcx>) -> bool {
        let is_result = |ty: Ty<'tcx>| matches!(ty.kind(), ty::Adt(adt, _) if self.tcx.is_diagnostic_item(sym::Result, adt.did()));
        match expr.kind {
            ExprKind::Match(_, _, MatchSource::TryDesugar(_)) => true,
            ExprKind::Match(_, _, MatchSource::AwaitDesugar) => {
                is_result(self.typeck.expr_ty(expr))
            }
            ExprKind::Call(..) => {
                is_result(self.typeck.expr_ty(expr))
                    && !is_lang_ctor(self.tcx, self.typeck, expr, LangItem::ResultOk)
                    && !is_lang_ctor(self.tcx, self.typeck, expr, LangItem::ResultErr)
            }
            ExprKind::MethodCall(_, receiver, ..) => {
                let receiver = self.typeck.expr_ty_adjusted(receiver).peel_refs();
                is_result(self.typeck.expr_ty(expr))
                    && !matches!(receiver.kind(), ty::Adt(adt, _)
                        if self.tcx.is_diagnostic_item(sym::Result, adt.did())
                            || self.tcx.is_diagnostic_item(sym::Option, adt.did()))
            }
            _ => false,
        }
    }
}

/// Comment text with words in it, other than a suppression.
fn says_something(comment: &str) -> bool {
    !errors::is_suppression(comment) && comment.chars().any(char::is_alphanumeric)
}

/// Words of a doc comment that describe what happens on failure (at the start of a word).
const FAILURE_WORDS: [&str; 15] = [
    "fail",
    "error",
    "panic",
    "unread",
    "not read",
    "unavailable",
    "missing",
    "without",
    "fallback",
    "fall back",
    "falls back",
    "best effort",
    "best-effort",
    "ignor",
    "warn",
];

/// Whether a function's doc comment says what a failure does ("a failed read keeps the last
/// price"), outside its `# Errors` / `# Panics` sections, which document what is propagated.
fn doc_speaks_of_failure(doc: &str) -> bool {
    let mut prose = String::new();
    let mut in_section = false;
    for line in doc.lines() {
        if let Some(heading) = line.strip_prefix('#') {
            let heading = heading.trim_start_matches('#').trim();
            in_section = matches!(heading, "Errors" | "Panics");
            continue;
        }
        if !in_section {
            prose.push_str(&line.to_lowercase());
            prose.push('\n');
        }
    }
    FAILURE_WORDS.iter().any(|word| {
        prose.match_indices(word).any(|(at, _)| {
            !prose[..at]
                .chars()
                .next_back()
                .is_some_and(char::is_alphanumeric)
        })
    })
}

/// `Err(e)` of `Result`: the binding of the error.
fn err_binding<'tcx>(
    tcx: TyCtxt<'tcx>,
    typeck: &TypeckResults<'tcx>,
    pat: &rustc_hir::Pat<'_>,
) -> Option<HirId> {
    let PatKind::TupleStruct(_, [only], _) = pat.kind else {
        return None;
    };
    let PatKind::Binding(_, binding, _, None) = only.kind else {
        return None;
    };
    is_variant_pat(tcx, typeck, pat, LangItem::ResultErr).then_some(binding)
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
        ExprKind::Ret(Some(value)) => Some(Then::Value {
            expr: value,
            returned: true,
        }),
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

fn is_lang_ctor<'tcx>(
    tcx: TyCtxt<'tcx>,
    typeck: &TypeckResults<'tcx>,
    expr: &Expr<'_>,
    item: LangItem,
) -> bool {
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
fn success_value<'tcx>(
    tcx: TyCtxt<'tcx>,
    typeck: &TypeckResults<'tcx>,
    expr: &'tcx Expr<'tcx>,
) -> Option<String> {
    constant_like(tcx, typeck, expr, 0).then(|| snippet(tcx, expr.span))
}

fn constant_like<'tcx>(
    tcx: TyCtxt<'tcx>,
    typeck: &TypeckResults<'tcx>,
    expr: &'tcx Expr<'tcx>,
    depth: u32,
) -> bool {
    if depth > 4 {
        return false;
    }
    let all = |exprs: &'tcx [Expr<'tcx>]| {
        exprs
            .iter()
            .all(|e| constant_like(tcx, typeck, e, depth + 1))
    };
    if expr.span.from_expansion() {
        // `vec![]`, `String::new()` written through a macro: only an empty `vec![]`.
        return is_macro_named(tcx, expr.span, "vec_macro")
            && snippet(tcx, expr.span).replace(' ', "") == "vec![]";
    }
    match expr.kind {
        ExprKind::Lit(_) => true,
        ExprKind::Path(ref qpath) => matches!(
            typeck.qpath_res(qpath, expr.hir_id),
            Res::Local(_)
                | Res::Def(
                    DefKind::Const
                        | DefKind::AssocConst
                        | DefKind::Static { .. }
                        | DefKind::Ctor(_, rustc_hir::def::CtorKind::Const),
                    _
                )
        ),
        ExprKind::Tup(exprs) | ExprKind::Array(exprs) => all(exprs),
        ExprKind::AddrOf(_, _, inner) => constant_like(tcx, typeck, inner, depth + 1),
        ExprKind::Struct(_, fields, rustc_hir::StructTailExpr::None) => fields
            .iter()
            .all(|field| constant_like(tcx, typeck, field.expr, depth + 1)),
        ExprKind::Call(callee, args) => {
            if let ExprKind::Path(ref qpath) = callee.kind
                && let Res::Def(DefKind::Ctor(..), _) = typeck.qpath_res(qpath, callee.hir_id)
            {
                return all(args);
            }
            args.is_empty()
                && errors::fn_def(typeck, callee).is_some_and(|did| {
                    matches!(tcx.item_name(did).as_str(), "default" | "new" | "empty")
                })
        }
        ExprKind::MethodCall(seg, receiver, [], _) => {
            matches!(
                seg.ident.as_str(),
                "to_string" | "to_owned" | "clone" | "into"
            ) && constant_like(tcx, typeck, receiver, depth + 1)
        }
        _ => false,
    }
}

fn inherent_impl_self_ty(tcx: TyCtxt<'_>, assoc_did: DefId) -> Option<Ty<'_>> {
    let parent = tcx.opt_parent(assoc_did)?;
    matches!(tcx.def_kind(parent), DefKind::Impl { of_trait: false }).then(|| {
        tcx.type_of(parent)
            .instantiate_identity()
            .skip_normalization()
    })
}

fn inherent_impl_adt(tcx: TyCtxt<'_>, assoc_did: DefId) -> Option<DefId> {
    match inherent_impl_self_ty(tcx, assoc_did)?.kind() {
        ty::Adt(adt, _) => Some(adt.did()),
        _ => None,
    }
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
            .and_then(|did| tcx.get_diagnostic_name(did))
            .is_some_and(|name| name.as_str() == item)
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
    tcx.get_diagnostic_name(did)
        .is_some_and(|name| name.as_str() == "to_string_method")
        || tcx
            .trait_of_assoc(did)
            .and_then(|tr| tcx.get_diagnostic_name(tr))
            .is_some_and(|name| name.as_str() == "ToString")
}

/// `anyhow::Error::msg` / `eyre::Report::msg`: builds an error from a message only.
fn is_error_msg(tcx: TyCtxt<'_>, did: DefId, models: &ActiveModels) -> bool {
    tcx.item_name(did).as_str() == "msg"
        && inherent_impl_adt(tcx, did).is_some_and(|adt| is_anyhow_like(tcx, adt, models))
}

fn is_anyhow_like(tcx: TyCtxt<'_>, did: DefId, models: &ActiveModels) -> bool {
    paths::lookup_set(tcx, did, &models.silent_error.error_containers).is_some()
}

fn is_io_error(tcx: TyCtxt<'_>, did: DefId) -> bool {
    errors::STD.contains(&tcx.crate_name(did.krate).as_str())
        && tcx.item_name(did).as_str() == "Error"
        && errors::in_module(tcx, did, "io")
}

/// A concrete type implementing `std::error::Error`, or a modeled error container (`anyhow::Error`, `eyre::Report`).
fn is_chain_type<'tcx>(tcx: TyCtxt<'tcx>, ty: Ty<'tcx>, models: &ActiveModels) -> bool {
    matches!(ty.kind(), ty::Adt(..))
        && !errors::is_string_type(tcx, ty)
        && errors::is_error_type(tcx, ty, models)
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
            let sig = tcx
                .fn_sig(owner)
                .instantiate_identity()
                .skip_normalization()
                .skip_binder();
            Some(sig.output())
        }
        DefKind::Closure => {
            let ty = tcx
                .type_of(owner)
                .instantiate_identity()
                .skip_normalization();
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
fn called<'tcx>(
    tcx: TyCtxt<'tcx>,
    typeck: &TypeckResults<'tcx>,
    expr: &'tcx Expr<'tcx>,
) -> Option<String> {
    let mut expr = expr;
    for _ in 0..8 {
        expr = match expr.kind {
            ExprKind::DropTemps(inner) | ExprKind::AddrOf(_, _, inner) => inner,
            // `read(path).map(..)`: the error comes from `read`.
            ExprKind::MethodCall(seg, receiver, ..)
                if matches!(
                    seg.ident.as_str(),
                    "map" | "map_err" | "and_then" | "inspect" | "inspect_err"
                ) =>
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
        ExprKind::Call(callee, _) => errors::fn_def(typeck, callee),
        ExprKind::Path(QPath::Resolved(None, path)) => {
            return matches!(path.res, Res::Local(_))
                .then(|| format!("`{}`", snippet(tcx, expr.span)));
        }
        _ => None,
    }?;
    // `str::parse`, `std::fs::File::open`: name an inherent method by its type.
    if let Some(self_ty) = inherent_impl_self_ty(tcx, did) {
        return Some(format!(
            "{}::{}",
            types::path_text(tcx, self_ty),
            tcx.item_name(did)
        ));
    }
    Some(with_no_trimmed_paths!(tcx.def_path_str(did)))
}

/// The source of `span` on one line, shortened; `..` when the source is not available (a
/// span in another crate's macro).
fn snippet(tcx: TyCtxt<'_>, span: Span) -> String {
    let Ok(text) = tcx
        .sess
        .source_map()
        .span_to_snippet(span.source_callsite())
    else {
        return "..".to_owned();
    };
    let mut flat = String::with_capacity(text.len().min(40));
    for word in text.split_whitespace() {
        if !flat.is_empty() {
            flat.push(' ');
        }
        flat.push_str(word);
    }
    if flat.chars().nth(40).is_some()
        && let Some((cutoff, _)) = flat.char_indices().nth(37)
    {
        flat.truncate(cutoff);
        flat.push_str("...");
    }
    flat
}
