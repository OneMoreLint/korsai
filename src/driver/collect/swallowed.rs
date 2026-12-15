//! Errors the code discards without a trace (judged by `errors::check_stmt`/`check_expr`).

use rustc_hir::{self as hir, Expr, ExprKind, MatchSource, StmtKind};
use rustc_middle::ty::Ty;
use rustc_span::Span;

use korsai::wire::{CrateFacts, RawSwallowedError};

use crate::errors;
use crate::files::one_line;
use crate::types;
use crate::walk::{Collector, Cx};

/// How much of a discard the finding quotes.
const QUOTED: usize = 60;

#[derive(Default)]
pub struct SwallowedErrors {
    swallowed: Vec<RawSwallowedError>,
}

impl SwallowedErrors {
    /// Production code outside `drop` and `saturating_*` functions, which have no way, or no
    /// wish, to report an error; written in this package.
    fn judged(cx: &Cx<'_, '_>, span: Span) -> bool {
        let scope = cx.scope;
        !scope.test
            && !scope.in_drop
            && !scope.in_saturating
            && !cx.sites.written_by_another_package(span)
    }

    /// A discard reported at `at` (underlined from there to its end) that reads as `code`.
    fn record<'tcx>(&mut self, cx: &mut Cx<'_, 'tcx>, at: Span, code: Span, error: Ty<'tcx>) {
        let Some(site) = cx.position(at) else {
            return;
        };
        self.swallowed.push(RawSwallowedError {
            file: site.file,
            line: site.line,
            column: site.column,
            end: site.end,
            module: cx.scope.module(),
            holder: cx.scope.holder(),
            // The discard is in a file of this crate, written by hand: its source is at hand.
            code: one_line(cx.tcx, code, QUOTED).unwrap_or_default(),
            error: types::path_text(cx.tcx, error),
            in_test: cx.scope.test,
            cfg_features: cx.scope.cfg_features.clone(),
        });
    }
}

impl<'tcx> Collector<'tcx> for SwallowedErrors {
    fn stmt(&mut self, cx: &mut Cx<'_, 'tcx>, stmt: &'tcx hir::Stmt<'tcx>) {
        if Self::judged(cx, stmt.span)
            && let Some(typeck) = cx.scope.typeck_of(stmt.hir_id)
            && let Some(error) = errors::check_stmt(cx.tcx, typeck, stmt, cx.models)
        {
            // `fallible().ok();` is reported at the `.ok()` that discards the error; a `let`
            // reads up to its value, without the `;`.
            let (at, code) = match stmt.kind {
                StmtKind::Semi(
                    expr @ Expr {
                        kind: ExprKind::MethodCall(_, _, [], method),
                        ..
                    },
                ) => (method.with_hi(expr.span.hi()), expr.span),
                StmtKind::Semi(expr) => (expr.span, expr.span),
                StmtKind::Let(hir::LetStmt {
                    init: Some(init), ..
                }) => {
                    let span = stmt.span.with_hi(init.span.source_callsite().hi());
                    (span, span)
                }
                _ => (stmt.span, stmt.span),
            };
            self.record(cx, at, code, error);
        }
    }

    fn expr(&mut self, cx: &mut Cx<'_, 'tcx>, expr: &'tcx Expr<'tcx>) {
        if Self::judged(cx, expr.span)
            && let Some(typeck) = cx.scope.typeck_of(expr.hir_id)
            && let Some(error) = errors::check_expr(cx.tcx, typeck, expr, cx.models)
        {
            // From the `unwrap_or*` call to its end, the arm that drops the error, or the
            // `if let Ok(..) = fallible()` head.
            let (at, code) = match expr.kind {
                ExprKind::MethodCall(.., method) => (method.with_hi(expr.span.hi()), expr.span),
                ExprKind::Match(_, arms, MatchSource::Normal) => {
                    let arm = arms
                        .iter()
                        .find(|arm| errors::silent_err_arm(cx.tcx, arm))
                        .map_or(expr.span, |arm| arm.span);
                    (arm, arm)
                }
                ExprKind::If(
                    Expr {
                        kind: ExprKind::Let(head),
                        ..
                    },
                    ..,
                ) => {
                    let span = expr.span.with_hi(head.init.span.source_callsite().hi());
                    (span, span)
                }
                _ => (expr.span, expr.span),
            };
            self.record(cx, at, code, error);
        }
    }

    fn finish(self: Box<Self>, facts: &mut CrateFacts) {
        facts.swallowed_errors = self.swallowed;
    }
}
