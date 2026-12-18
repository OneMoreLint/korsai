//! `serde_json::Value`: its `Index` returns `Value::Null` for a missing key, an index past
//! the end or a value of another kind, and its `IndexMut` with a string key panics only on a
//! value that is neither an object nor null.

use rustc_attr_ir::LangItem;
use rustc_hir::def::{CtorOf, DefKind, Res};
use rustc_hir::intravisit::{self, Visitor};
use rustc_hir::{Expr, ExprKind, HirId, Mutability, Node, QPath};
use rustc_middle::hir::nested_filter;
use rustc_middle::ty::{self, Ty, TyCtxt, TypeckResults};

use super::places::{let_init, shared_use};

/// `expr`, an index into a `serde_json::Value`, cannot panic: it reads, or it writes with a
/// string key into a local that holds an object or null and that only string keys write to.
pub fn never_panics<'tcx>(
    tcx: TyCtxt<'tcx>,
    typeck: &TypeckResults<'tcx>,
    expr: &Expr<'_>,
    base: &Expr<'_>,
    index: &Expr<'_>,
) -> bool {
    if !is_value(tcx, typeck.expr_ty(base)) {
        return false;
    }
    let writes = typeck
        .type_dependent_def_id(expr.hir_id)
        .is_some_and(|method| tcx.trait_of_assoc(method) == tcx.lang_items().index_mut_trait());
    !writes || string_key(tcx, typeck.expr_ty(index)) && holds_object(tcx, typeck, base)
}

fn is_value(tcx: TyCtxt<'_>, ty: Ty<'_>) -> bool {
    matches!(ty.peel_refs().kind(), ty::Adt(adt, _) if is_value_def(tcx, adt.did()))
}

fn is_value_def(tcx: TyCtxt<'_>, def_id: rustc_hir::def_id::DefId) -> bool {
    tcx.crate_name(def_id.krate).as_str() == "serde_json"
        && tcx.item_name(def_id).as_str() == "Value"
}

fn string_key(tcx: TyCtxt<'_>, ty: Ty<'_>) -> bool {
    match ty.peel_refs().kind() {
        ty::Str => true,
        ty::Adt(adt, _) => tcx.is_lang_item(adt.did(), LangItem::String),
        _ => false,
    }
}

/// `base` is a local that `let` binds to `Value::Object(..)` or `Value::Null` (what
/// `json!({..})` and `json!(null)` write), and no code reassigns it, borrows it mutably or
/// indexes it with anything but a string.
fn holds_object<'tcx>(tcx: TyCtxt<'tcx>, typeck: &TypeckResults<'tcx>, base: &Expr<'_>) -> bool {
    let ExprKind::Path(QPath::Resolved(None, path)) = base.kind else {
        return false;
    };
    let Res::Local(local) = path.res else {
        return false;
    };
    if !let_init(tcx, local).is_some_and(|init| object_or_null(tcx, typeck, init)) {
        return false;
    }
    let owner = tcx.hir_enclosing_body_owner(local);
    let Some(root) = tcx.typeck_root_def_id(owner.to_def_id()).as_local() else {
        return false;
    };
    let mut uses = Writes {
        tcx,
        typeck,
        local,
        other: false,
    };
    uses.visit_expr(tcx.hir_body_owned_by(root).value);
    !uses.other
}

fn object_or_null(tcx: TyCtxt<'_>, typeck: &TypeckResults<'_>, init: &Expr<'_>) -> bool {
    let constructor = match init.kind {
        ExprKind::Call(callee, [_]) => callee,
        _ => init,
    };
    let ExprKind::Path(qpath) = &constructor.kind else {
        return false;
    };
    let Res::Def(DefKind::Ctor(CtorOf::Variant, _), ctor) =
        typeck.qpath_res(qpath, constructor.hir_id)
    else {
        return false;
    };
    let variant = tcx.parent(ctor);
    matches!(tcx.item_name(variant).as_str(), "Object" | "Null")
        && is_value_def(tcx, tcx.parent(variant))
}

/// Finds a use of `local` that could make it hold something other than an object.
struct Writes<'a, 'tcx> {
    tcx: TyCtxt<'tcx>,
    typeck: &'a TypeckResults<'tcx>,
    local: HirId,
    other: bool,
}

impl<'tcx> Visitor<'tcx> for Writes<'_, 'tcx> {
    type NestedFilter = nested_filter::OnlyBodies;

    fn maybe_tcx(&mut self) -> Self::MaybeTyCtxt {
        self.tcx
    }

    fn visit_expr(&mut self, expr: &'tcx Expr<'tcx>) {
        if self.other {
            return;
        }
        if let ExprKind::Path(QPath::Resolved(None, path)) = expr.kind
            && path.res == Res::Local(self.local)
        {
            self.other |= !self.keeps_object(expr);
            if self.other {
                return;
            }
        }
        intravisit::walk_expr(self, expr);
    }
}

impl Writes<'_, '_> {
    /// A read, a move out of the local, or an index with a string key.
    fn keeps_object(&self, expr: &Expr<'_>) -> bool {
        match self.tcx.parent_hir_node(expr.hir_id) {
            Node::Expr(Expr {
                kind: ExprKind::Index(base, index, _),
                ..
            }) if base.hir_id == expr.hir_id => string_key(self.tcx, self.typeck.expr_ty(index)),
            Node::Expr(Expr {
                kind:
                    ExprKind::Assign(..)
                    | ExprKind::AssignOp(..)
                    | ExprKind::AddrOf(_, Mutability::Mut, _)
                    | ExprKind::Match(..)
                    | ExprKind::Let(..),
                ..
            }) => false,
            _ => {
                shared_use(self.tcx, self.typeck, expr)
                    || self.typeck.expr_adjustments(expr).is_empty()
            }
        }
    }
}
