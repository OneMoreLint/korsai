use rustc_hir::{BindingMode, ByRef, Expr, HirId, Mutability, Node, PatKind};
use rustc_middle::ty::TyCtxt;

/// The initializer of an immutable local that a `let` statement binds by name.
pub fn immutable_let_init(tcx: TyCtxt<'_>, local: HirId) -> Option<&Expr<'_>> {
    let Node::Pat(binding) = tcx.hir_node(local) else {
        return None;
    };
    let PatKind::Binding(BindingMode(ByRef::No, Mutability::Not), _, _, None) = binding.kind else {
        return None;
    };
    match tcx.parent_hir_node(binding.hir_id) {
        Node::LetStmt(statement) => statement.init,
        _ => None,
    }
}
