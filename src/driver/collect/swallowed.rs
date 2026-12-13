//! Errors the code discards without a trace (judged by `errors::check_stmt`/`check_expr`).

use rustc_hir::{self as hir, Expr, ExprKind, MatchSource, StmtKind};
use rustc_span::Span;

use korsai::wire::{CrateFacts, RawSwallowedError};

use crate::errors;
use crate::walk::{Collector, Cx};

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

    fn record(&mut self, cx: &mut Cx<'_, '_>, span: Span, kind: &'static str) {
        let Some(site) = cx.position(span) else {
            return;
        };
        self.swallowed.push(RawSwallowedError {
            file: site.file,
            line: site.line,
            column: site.column,
            module: cx.scope.module(),
            holder: cx.scope.holder(),
            kind: kind.to_owned(),
            in_test: cx.scope.test,
        });
    }
}

impl<'tcx> Collector<'tcx> for SwallowedErrors {
    fn stmt(&mut self, cx: &mut Cx<'_, 'tcx>, stmt: &'tcx hir::Stmt<'tcx>) {
        if Self::judged(cx, stmt.span)
            && let Some(typeck) = cx.scope.typeck_of(stmt.hir_id)
            && let Some(kind) = errors::check_stmt(cx.tcx, typeck, stmt)
        {
            // `fallible().ok();` is reported at the `.ok()` that discards the error.
            let span = match stmt.kind {
                StmtKind::Semi(Expr {
                    kind: ExprKind::MethodCall(_, _, [], method),
                    ..
                }) => *method,
                _ => stmt.span,
            };
            self.record(cx, span, kind);
        }
    }

    fn expr(&mut self, cx: &mut Cx<'_, 'tcx>, expr: &'tcx Expr<'tcx>) {
        if Self::judged(cx, expr.span)
            && let Some(typeck) = cx.scope.typeck_of(expr.hir_id)
            && let Some(kind) = errors::check_expr(cx.tcx, typeck, expr)
        {
            // At the `unwrap_or*` call, or at the arm that drops the error.
            let span = match expr.kind {
                ExprKind::MethodCall(.., method) => method,
                ExprKind::Match(_, arms, MatchSource::Normal) => arms
                    .iter()
                    .find(|arm| errors::silent_err_arm(cx.tcx, arm).is_some())
                    .map_or(expr.span, |arm| arm.span),
                _ => expr.span,
            };
            self.record(cx, span, kind);
        }
    }

    fn finish(self: Box<Self>, facts: &mut CrateFacts) {
        facts.swallowed_errors = self.swallowed;
    }
}
