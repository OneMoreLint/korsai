//! Facts about the values that calls of workspace functions pass.

use std::collections::HashMap;

use rustc_ast::LitKind;
use rustc_hir::def::{DefKind, Res};
use rustc_hir::def_id::DefId;
use rustc_hir::{self as hir, BindingMode, Expr, ExprKind, HirId, PatKind, QPath, StmtKind};
use rustc_middle::ty::{self, TyCtxt};

use korsai::wire::{BoolArgVia, CrateFacts, RawBoolArg};

use crate::walk::{Call, Collector, Cx};

/// Calls of workspace functions, by what their arguments are.
#[derive(Default)]
pub struct CallSites {
    bool_args: Vec<RawBoolArg>,
    /// Immutable locals bound to a `bool` written in the code.
    bool_locals: HashMap<HirId, BoolArgVia>,
}

impl<'tcx> Collector<'tcx> for CallSites {
    fn stmt(&mut self, cx: &mut Cx<'_, 'tcx>, stmt: &'tcx hir::Stmt<'tcx>) {
        let StmtKind::Let(local) = stmt.kind else {
            return;
        };
        if let PatKind::Binding(BindingMode::NONE, hir_id, _, None) = local.pat.kind
            && let Some(init) = local.init
            && init.span.ctxt() == local.span.ctxt()
            && self.written_bool(cx, init).is_some()
        {
            self.bool_locals.insert(hir_id, BoolArgVia::Local);
        }
    }

    fn call(&mut self, cx: &mut Cx<'_, 'tcx>, call: &Call<'tcx>) {
        if !cx.keys.is_workspace_def(call.def_id) || cx.sites.written_by_another_package(call.span)
        {
            return;
        }
        let Some(callee) = cx.keys.key_for_def(call.def_id) else {
            return;
        };
        let tcx = cx.tcx;
        let inputs = tcx
            .fn_sig(call.def_id)
            .instantiate_identity()
            .skip_normalization()
            .skip_binder()
            .inputs();
        let names = tcx.fn_arg_idents(call.def_id);
        // A method call's arguments leave out the receiver, which the signature counts.
        let offset = usize::from(call.receiver.is_some());
        for (index, arg) in call.args.iter().enumerate() {
            let param_index = index + offset;
            if !inputs
                .get(param_index)
                .is_some_and(|ty| matches!(ty.kind(), ty::Bool))
                || arg.span.ctxt() != call.expr.span.ctxt()
            {
                continue;
            }
            let Some(via) = self.written_bool(cx, arg) else {
                continue;
            };
            let Some(param_name) = names
                .get(param_index)
                .copied()
                .flatten()
                .map(|ident| ident.name.to_string())
                .filter(|name| name != "_")
            else {
                continue;
            };
            let Ok(code) = tcx.sess.source_map().span_to_snippet(arg.span) else {
                continue;
            };
            let Ok(param_index) = u32::try_from(param_index) else {
                continue;
            };
            let Some(site) = cx.position(call.span.to(call.expr.span)) else {
                continue;
            };
            self.bool_args.push(RawBoolArg {
                file: site.file,
                line: site.line,
                column: site.column,
                end: site.end,
                module: cx.scope.module(),
                holder: cx.scope.holder(),
                callee: callee.clone(),
                param_index,
                param_name,
                code,
                via,
                test: cx.scope.test,
            });
        }
    }

    fn finish(self: Box<Self>, facts: &mut CrateFacts) {
        facts.bool_args = self.bool_args;
    }
}

impl CallSites {
    /// How `expr` is a `bool` written in the code: a literal, a local bound to one, or a
    /// constant of this crate whose value is one. A value that comes from data is none of these.
    fn written_bool(&self, cx: &Cx<'_, '_>, expr: &Expr<'_>) -> Option<BoolArgVia> {
        match &expr.kind {
            ExprKind::Lit(lit) if matches!(lit.node, LitKind::Bool(_)) => Some(BoolArgVia::Literal),
            ExprKind::Path(qpath) => {
                let res = match qpath {
                    QPath::Resolved(None, path) => path.res,
                    _ => cx
                        .scope
                        .typeck_of(expr.hir_id)?
                        .qpath_res(qpath, expr.hir_id),
                };
                match res {
                    Res::Local(hir_id) => self.bool_locals.get(&hir_id).copied(),
                    Res::Def(DefKind::Const | DefKind::AssocConst, def_id) => {
                        literal_const(cx.tcx, def_id).then_some(BoolArgVia::Const)
                    }
                    _ => None,
                }
            }
            _ => None,
        }
    }
}

/// A constant of this crate, outside a trait, whose value is a `bool` literal.
fn literal_const(tcx: TyCtxt<'_>, def_id: DefId) -> bool {
    let Some(local) = def_id.as_local() else {
        return false;
    };
    if tcx.def_kind(tcx.parent(def_id)) == DefKind::Trait {
        return false;
    }
    tcx.hir_maybe_body_owned_by(local).is_some_and(|body| {
        matches!(body.value.kind, ExprKind::Lit(lit) if matches!(lit.node, LitKind::Bool(_)))
            && !body.value.span.from_expansion()
    })
}
