use rustc_hir::def_id::DefId;
use rustc_hir::{Expr, ExprKind, HirId, Node};
use rustc_middle::ty;
use rustc_span::Span;

use korsai::wire::{CrateFacts, RawDispatch, RawMacroBody, RawPanicSite, WirePanicKind, WireSpan};

use crate::panics::bounds::Bounds;
use crate::panics::{self, Bound};
use crate::walk::{Call, Collector, Cx};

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
            written_in,
            closure: enclosing_closure(cx, at),
            cfg_features: cx.scope.cfg_features.clone(),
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

/// By Rust's orphan rule, an impl of `trait_did` for `args` can live in a workspace crate
/// only if either the trait or some type/alias/fn/closure/trait-object in `args` is a
/// workspace definition. Skipping `Instance::try_resolve` otherwise avoids expensive trait
/// selection on std/dependency calls.
fn may_resolve_in_workspace<'tcx>(
    cx: &Cx<'_, 'tcx>,
    def_id: DefId,
    args: ty::GenericArgs<'tcx>,
) -> bool {
    let Some(trait_did) = cx.tcx.trait_of_assoc(def_id) else {
        return false;
    };
    if cx.keys.is_workspace_def(trait_did) {
        return true;
    }
    args.iter().any(|arg| {
        arg.walk().any(|part| {
            let Some(ty) = part.as_type() else {
                return false;
            };
            match ty.kind() {
                ty::Adt(adt, _) => cx.keys.is_workspace_def(adt.did()),
                ty::Dynamic(preds, ..) => preds
                    .iter()
                    .any(|pred| cx.keys.is_workspace_def(pred.def_id())),
                ty::Alias(_, alias) => {
                    let did = match alias.kind {
                        ty::AliasTyKind::Projection { def_id }
                        | ty::AliasTyKind::Inherent { def_id }
                        | ty::AliasTyKind::Opaque { def_id }
                        | ty::AliasTyKind::Free { def_id } => def_id,
                    };
                    cx.keys.is_workspace_def(did)
                }
                ty::FnDef(did, _)
                | ty::Closure(did, _)
                | ty::Coroutine(did, _)
                | ty::CoroutineClosure(did, _)
                | ty::Foreign(did) => cx.keys.is_workspace_def(did),
                _ => false,
            }
        })
    })
}

/// Resolves a trait method call to a concrete workspace impl method when monomorphizable.
pub fn resolve_workspace_dispatch<'tcx>(cx: &Cx<'_, 'tcx>, call: &Call<'tcx>) -> Option<DefId> {
    let args_at = match call.expr.kind {
        ExprKind::Call(callee, _) => callee.hir_id,
        _ => call.expr.hir_id,
    };
    let typeck = cx.scope.typeck_of(args_at)?;
    let args = typeck.node_args_opt(args_at)?;
    if !may_resolve_in_workspace(cx, call.def_id, args) {
        return None;
    }
    let callee = panics::resolved_impl(cx.tcx, call.def_id, args)?;
    cx.keys.is_workspace_def(callee).then_some(callee)
}

fn enclosing_closure(cx: &mut Cx<'_, '_>, at: HirId) -> Option<WireSpan> {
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
    let site = cx.position(span)?;
    Some(WireSpan {
        line: site.line,
        column: site.column,
        end: site.end,
    })
}

fn skipped(cx: &Cx<'_, '_>, span: Span) -> bool {
    cx.scope.test
        || cx.scope.debug_only
        || panics::from_dependency_macro(cx.tcx, span, |def_id| cx.keys.is_workspace_def(def_id))
}

impl<'tcx> Collector<'tcx> for Panics {
    fn call(&mut self, cx: &mut Cx<'_, 'tcx>, call: &Call<'tcx>) {
        if skipped(cx, call.expr.span) {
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
                self.site(cx, call.expr.hir_id, call.span.to(call.expr.span), hit);
            }
            return;
        }
        if let Some(callee) = resolve_workspace_dispatch(cx, call) {
            self.dispatch(cx, callee);
        }
    }

    fn expr(&mut self, cx: &mut Cx<'_, 'tcx>, expr: &'tcx Expr<'tcx>) {
        let ExprKind::Index(base, index, _) = expr.kind else {
            return;
        };
        if skipped(cx, expr.span) {
            return;
        }
        let Some(typeck) = cx.scope.typeck_of(expr.hir_id) else {
            return;
        };
        let full_range = panics::is_full_range(cx.tcx, typeck.expr_ty(index));
        if let Some(def_id) = typeck.type_dependent_def_id(expr.hir_id) {
            let resolved = typeck
                .node_args_opt(expr.hir_id)
                .filter(|&args| may_resolve_in_workspace(cx, def_id, args))
                .and_then(|args| panics::resolved_impl(cx.tcx, def_id, args));
            if let Some(callee) = resolved.filter(|&callee| cx.keys.is_workspace_def(callee)) {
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
            expr.span,
            panics::PanickingCall {
                kind: WirePanicKind::Indexing,
                call: "indexing".to_owned(),
                error_type: None,
                expect_with_reason: false,
            },
        );
    }

    fn finish(self: Box<Self>, facts: &mut CrateFacts) {
        facts.panic_sites = self.sites;
        facts.dispatches = self.dispatches;
    }
}
