use rustc_hir::def_id::DefId;
use rustc_hir::{Expr, ExprKind, HirId, Node};
use rustc_span::Span;

use korsai::wire::{CrateFacts, RawDispatch, RawMacroBody, RawPanicSite, WirePanicKind, WireSpan};

use crate::panics::bounds::Bounds;
use crate::panics::{self, Bound};
use crate::walk::{Call, Collector, Cx};
use crate::{errors, hir_util};

/// Places in production code that panic, and calls of trait methods that run a workspace
/// implementation: with the references, they are the call graph from public functions to
/// panics.
#[derive(Default)]
pub struct Panics {
    sites: Vec<RawPanicSite>,
    dispatches: Vec<RawDispatch>,
}

impl Panics {
    fn site(&mut self, cx: &mut Cx<'_, '_>, at: HirId, span: Span, hit: panics::PanickingCall) {
        let Some(site) = cx.position(span) else {
            return;
        };
        let written_in = panics::written_by_workspace_macro(cx.tcx, span, |def_id| {
            cx.keys.is_workspace_def(def_id)
        })
        .and_then(|(body, name)| {
            let at = cx.sites.text_position(body)?;
            Some(RawMacroBody {
                name,
                file: at.file,
                line: at.line,
                column: at.column,
                end: at.end,
            })
        });
        self.sites.push(RawPanicSite {
            file: site.file,
            line: site.line,
            column: site.column,
            end: site.end,
            module: cx.scope.module(),
            holder: cx.scope.holder(),
            kind: hit.kind,
            call: hit.call,
            error_type: hit.error_type,
            expect_with_reason: hit.expect_with_reason,
            const_input: hit.const_input,
            written_in,
            closure: enclosing_closure(cx, at),
            cfg_features: cx.scope.cfg_features(),
        });
    }

    fn dispatch(&mut self, cx: &Cx<'_, '_>, callee: DefId) {
        if let Some(holder) = cx.scope.holder()
            && let Some(callee) = cx.keys.key_for_def(callee)
        {
            self.dispatches.push(RawDispatch { holder, callee });
        }
    }
}

fn enclosing_closure(cx: &Cx<'_, '_>, at: HirId) -> Option<WireSpan> {
    let span = cx
        .tcx
        .hir_parent_iter(at)
        .find_map(|(_, node)| match node {
            Node::Expr(Expr {
                kind: ExprKind::Closure(_),
                span,
                ..
            }) => Some(Some(*span)),
            Node::Item(_) | Node::ImplItem(_) | Node::TraitItem(_) => Some(None),
            _ => None,
        })??;
    cx.sites.wire_span(span)
}

fn skipped(cx: &Cx<'_, '_>, span: Span) -> bool {
    cx.scope.is_test()
        || cx.scope.debug_only()
        || errors::is_proc_macro_crate(cx.tcx)
        || panics::from_dependency_macro(cx.tcx, span, |def_id| cx.keys.is_workspace_def(def_id))
}

impl<'tcx> Collector<'tcx> for Panics {
    fn call(&mut self, cx: &mut Cx<'_, 'tcx>, call: &Call<'tcx>) {
        let written = |span| panics::as_expanded(cx.tcx, call.expr, span);
        if skipped(cx, written(call.expr.span)) {
            return;
        }
        if let Some(hit) = panics::panicking_call(
            cx.tcx,
            cx.scope.typeck_of(call.expr.hir_id),
            call.def_id,
            call.expr,
            cx.models,
        ) {
            if !panics::in_const_context(cx.tcx, call.expr.hir_id) {
                let span = written(call.span.to(call.expr.span));
                self.site(cx, call.expr.hir_id, span, hit);
            }
            return;
        }
        let args_at = match call.expr.kind {
            ExprKind::Call(callee, _) => callee.hir_id,
            _ => call.expr.hir_id,
        };
        if let Some(typeck) = cx.scope.typeck_of(args_at)
            && let Some(callee) =
                hir_util::resolve_workspace_impl(cx.tcx, cx.keys, typeck, call.def_id, args_at)
        {
            self.dispatch(cx, callee);
        }
    }

    fn expr(&mut self, cx: &mut Cx<'_, 'tcx>, expr: &'tcx Expr<'tcx>) {
        let ExprKind::Index(base, index, _) = expr.kind else {
            return;
        };
        let span = panics::index_as_expanded(cx.tcx, expr);
        if skipped(cx, span) {
            return;
        }
        let Some(typeck) = cx.scope.typeck_of(expr.hir_id) else {
            return;
        };
        let full_range = panics::is_full_range(cx.tcx, typeck.expr_ty(index));
        if let Some(def_id) = typeck.type_dependent_def_id(expr.hir_id) {
            if let Some(callee) =
                hir_util::resolve_workspace_impl(cx.tcx, cx.keys, typeck, def_id, expr.hir_id)
            {
                self.dispatch(cx, callee);
                return;
            }
            if full_range || panics::json::never_panics(cx.tcx, typeck, expr, base, index) {
                return;
            }
        } else if full_range
            || !panics::panicking_index(cx.tcx, typeck.expr_ty_adjusted(base), index)
        {
            return;
        }
        let bounds = Bounds {
            tcx: cx.tcx,
            typeck,
            at: expr,
            models: cx.models,
        };
        if panics::in_const_context(cx.tcx, expr.hir_id)
            || panics::searched_index(cx.tcx, typeck, base, index, Bound::Below, cx.models)
            || panics::proofs::index_proven(cx.tcx, typeck, base, index, cx.models)
                && bounds.no_wrap(index)
            || bounds.index_fits(base, index)
            || bounds.newtype_index_fits(base, index)
        {
            return;
        }
        self.site(
            cx,
            expr.hir_id,
            span,
            panics::PanickingCall {
                kind: WirePanicKind::Indexing,
                call: "indexing".to_owned(),
                error_type: None,
                expect_with_reason: false,
                const_input: false,
            },
        );
    }

    fn finish(self: Box<Self>, facts: &mut CrateFacts) {
        facts.panic_sites = self.sites;
        facts.dispatches.extend(self.dispatches);
    }
}
