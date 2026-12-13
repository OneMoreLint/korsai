use rustc_hir::def::Res;
use rustc_hir::def_id::DefId;
use rustc_hir::intravisit::{self, Visitor};
use rustc_hir::{
    BinOpKind, BindingMode, BorrowKind, ByRef, Expr, ExprKind, HirId, Mutability, Node, PatKind,
    QPath, UnOp,
};
use rustc_middle::hir::nested_filter;
use rustc_middle::ty::{self, Ty, TyCtxt, TypeckResults};
use rustc_span::{BytePos, Span, Symbol, sym};

use crate::paths;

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

const LENS: &[&str] = &[
    "core::slice::len",
    "alloc::vec::Vec::len",
    "alloc::collections::VecDeque::len",
];

/// The methods of a `VecDeque` that borrow it mutably and keep the number of its elements.
const KEEPS_LENGTH: &[&str] = &[
    "alloc::collections::VecDeque::get_mut",
    "alloc::collections::VecDeque::iter_mut",
    "alloc::collections::VecDeque::front_mut",
    "alloc::collections::VecDeque::back_mut",
    "alloc::collections::VecDeque::swap",
];

/// A local variable and the fields read from it, such as `self.items`.
#[derive(PartialEq, Eq)]
pub struct Place {
    pub local: HirId,
    pub fields: Vec<Symbol>,
}

impl Place {
    pub fn of(expr: &Expr<'_>) -> Option<Place> {
        match expr.kind {
            ExprKind::Path(QPath::Resolved(None, path)) => match path.res {
                Res::Local(local) => Some(Place {
                    local,
                    fields: Vec::new(),
                }),
                _ => None,
            },
            ExprKind::Field(base, field) => {
                let mut place = Place::of(base)?;
                place.fields.push(field.name);
                Some(place)
            }
            ExprKind::AddrOf(_, _, inner) | ExprKind::Unary(UnOp::Deref, inner) => Place::of(inner),
            _ => None,
        }
    }

    /// One place contains the other, so a change through one can change the other.
    pub fn overlaps(&self, other: &Place) -> bool {
        self.local == other.local && self.fields.iter().zip(&other.fields).all(|(a, b)| a == b)
    }
}

/// A slice or a `Vec`, behind any references. A `str` is left out: a cut after
/// its first byte can still fall inside a character.
pub fn is_sequence(tcx: TyCtxt<'_>, ty: Ty<'_>) -> bool {
    match ty.peel_refs().kind() {
        ty::Slice(_) => true,
        ty::Adt(adt, _) => tcx.is_diagnostic_item(sym::Vec, adt.did()),
        _ => false,
    }
}

/// The place of `place.len()`.
pub fn length_of<'tcx>(
    tcx: TyCtxt<'tcx>,
    typeck: &TypeckResults<'tcx>,
    expr: &Expr<'_>,
) -> Option<Place> {
    let ExprKind::MethodCall(_, receiver, [], _) = expr.kind else {
        return None;
    };
    let def_id = typeck.type_dependent_def_id(expr.hir_id)?;
    paths::lookup(tcx, def_id, LENS, |path| path)?;
    Place::of(receiver)
}

/// The innermost loop or closure around a node, which may run it again after the place
/// changed.
fn repeating_scope(tcx: TyCtxt<'_>, hir_id: HirId) -> Option<HirId> {
    tcx.hir_parent_iter(hir_id).find_map(|(id, node)| {
        matches!(
            node,
            Node::Expr(Expr {
                kind: ExprKind::Loop(..) | ExprKind::Closure(..),
                ..
            })
        )
        .then_some(id)
    })
}

pub fn same_loop(tcx: TyCtxt<'_>, search: HirId, call: HirId) -> bool {
    repeating_scope(tcx, search) == repeating_scope(tcx, call)
}

/// No code written between the end of `search` and the start of `call` uses `place`, or a
/// place that contains it or that it contains, other than through a shared borrow or in a way
/// that keeps the length of a slice, an array or a `Vec`: indexing, or a method of a slice.
pub fn unchanged_between<'tcx>(
    tcx: TyCtxt<'tcx>,
    typeck: &TypeckResults<'tcx>,
    place: &Place,
    search: Span,
    call: &Expr<'_>,
) -> bool {
    if search.from_expansion() || call.span.from_expansion() || search.hi() > call.span.lo() {
        return false;
    }
    let owner = tcx.hir_enclosing_body_owner(place.local);
    let Some(root) = tcx.typeck_root_def_id(owner.to_def_id()).as_local() else {
        return false;
    };
    let body = tcx.hir_body_owned_by(root);
    let mut uses = PlaceUses {
        tcx,
        typeck,
        place,
        from: search.hi(),
        to: call.span.lo(),
        call_branches: branches(tcx, call.hir_id).collect(),
        changed: false,
    };
    uses.visit_expr(body.value);
    !uses.changed
}

/// `place` holds at `at` what it held when `read` ran: by the rules of [`unchanged_between`],
/// no code between them changes it, and no code changes it in a loop or a closure that holds
/// `at` but not `read`, which can run `at` again after such a change.
pub fn stable_between<'tcx>(
    tcx: TyCtxt<'tcx>,
    typeck: &TypeckResults<'tcx>,
    place: &Place,
    read: &Expr<'_>,
    at: &'tcx Expr<'tcx>,
) -> bool {
    if tcx
        .hir_parent_id_iter(read.hir_id)
        .any(|id| id == at.hir_id)
    {
        return unchanged_within(tcx, typeck, place, read.span.hi(), at);
    }
    if !unchanged_between(tcx, typeck, place, read.span, at) {
        return false;
    }
    let outermost = tcx
        .hir_parent_iter(at.hir_id)
        .filter_map(|(_, node)| match node {
            Node::Expr(scope)
                if matches!(scope.kind, ExprKind::Loop(..) | ExprKind::Closure(..)) =>
            {
                Some(scope)
            }
            _ => None,
        })
        .take_while(|scope| {
            !tcx.hir_parent_id_iter(read.hir_id)
                .any(|id| id == scope.hir_id)
        })
        .last();
    outermost.is_none_or(|scope| {
        unchanged_within(tcx, typeck, place, scope.span.source_callsite().lo(), scope)
    })
}

/// No code written inside `scope` from `from` on changes `place`, by the rules of
/// [`unchanged_between`].
fn unchanged_within<'tcx>(
    tcx: TyCtxt<'tcx>,
    typeck: &TypeckResults<'tcx>,
    place: &Place,
    from: BytePos,
    scope: &'tcx Expr<'tcx>,
) -> bool {
    let mut uses = PlaceUses {
        tcx,
        typeck,
        place,
        from,
        to: scope.span.source_callsite().hi(),
        call_branches: Vec::new(),
        changed: false,
    };
    uses.visit_expr(scope);
    !uses.changed
}

/// The conditions that hold or fail whenever `expr` runs: the left side of a `&&` or a `||`
/// that `expr` is on the right of (`true` for `&&`), and the condition of an `if` that `expr`
/// is a branch of (`true` for the `then` branch). The walk stops at the enclosing closure or
/// item.
pub fn dominating(tcx: TyCtxt<'_>, expr: HirId) -> impl Iterator<Item = (&Expr<'_>, bool)> {
    let mut child = expr;
    tcx.hir_parent_iter(expr)
        .take_while(|(_, node)| {
            !matches!(
                node,
                Node::Expr(Expr {
                    kind: ExprKind::Closure(..),
                    ..
                }) | Node::Item(_)
                    | Node::ImplItem(_)
                    | Node::TraitItem(_)
            )
        })
        .filter_map(move |(id, node)| {
            let below = std::mem::replace(&mut child, id);
            match node {
                Node::Expr(Expr {
                    kind: ExprKind::Binary(op, left, right),
                    ..
                }) if right.hir_id == below => match op.node {
                    BinOpKind::And => Some((*left, true)),
                    BinOpKind::Or => Some((*left, false)),
                    _ => None,
                },
                Node::Expr(Expr {
                    kind: ExprKind::If(condition, then, otherwise),
                    ..
                }) => {
                    if then.hir_id == below {
                        Some((*condition, true))
                    } else if otherwise.is_some_and(|otherwise| otherwise.hir_id == below) {
                        Some((*condition, false))
                    } else {
                        None
                    }
                }
                _ => None,
            }
        })
}

struct PlaceUses<'a, 'tcx> {
    tcx: TyCtxt<'tcx>,
    typeck: &'a TypeckResults<'tcx>,
    place: &'a Place,
    from: BytePos,
    to: BytePos,
    /// The match arms and `if` branches the call sits in, by the expression they belong to.
    call_branches: Vec<(HirId, HirId)>,
    changed: bool,
}

impl<'tcx> Visitor<'tcx> for PlaceUses<'_, 'tcx> {
    type NestedFilter = nested_filter::OnlyBodies;

    fn maybe_tcx(&mut self) -> Self::MaybeTyCtxt {
        self.tcx
    }

    fn visit_expr(&mut self, expr: &'tcx Expr<'tcx>) {
        if self.changed {
            return;
        }
        if let ExprKind::Path(QPath::Resolved(None, path)) = expr.kind
            && path.res == Res::Local(self.place.local)
            && (expr.span.from_expansion()
                || (expr.span.lo() >= self.from && expr.span.hi() <= self.to))
            && !self.other_branch(expr.hir_id)
        {
            let (outer, used) = widest_place(self.tcx, expr, self.place.local);
            self.changed = used.overlaps(self.place) && !shared_use(self.tcx, self.typeck, outer);
        }
        intravisit::walk_expr(self, expr);
    }
}

impl PlaceUses<'_, '_> {
    /// `hir_id` sits in another arm or branch of a `match` or an `if` than the call, so the
    /// two never run in one pass.
    fn other_branch(&self, hir_id: HirId) -> bool {
        branches(self.tcx, hir_id).any(|(owner, branch)| {
            self.call_branches
                .iter()
                .any(|&(call_owner, call_branch)| call_owner == owner && call_branch != branch)
        })
    }
}

/// For each `match` arm and `if` branch around a node, the `match` or `if` and the branch.
fn branches(tcx: TyCtxt<'_>, hir_id: HirId) -> impl Iterator<Item = (HirId, HirId)> + '_ {
    let mut child = hir_id;
    tcx.hir_parent_iter(hir_id).filter_map(move |(id, node)| {
        let below = std::mem::replace(&mut child, id);
        match node {
            Node::Arm(_) => Some((tcx.parent_hir_id(id), id)),
            Node::Expr(Expr {
                kind: ExprKind::If(_, then, Some(otherwise)),
                ..
            }) if below == then.hir_id || below == otherwise.hir_id => Some((id, below)),
            _ => None,
        }
    })
}

/// The field chain that a path to `local` starts, and the place it reads.
fn widest_place<'tcx>(
    tcx: TyCtxt<'tcx>,
    path: &'tcx Expr<'tcx>,
    local: HirId,
) -> (&'tcx Expr<'tcx>, Place) {
    let mut outer = path;
    let mut place = Place {
        local,
        fields: Vec::new(),
    };
    while let Node::Expr(parent) = tcx.parent_hir_node(outer.hir_id)
        && let ExprKind::Field(base, field) = parent.kind
        && base.hir_id == outer.hir_id
    {
        place.fields.push(field.name);
        outer = parent;
    }
    (outer, place)
}

/// A shared borrow of `expr`: `&expr`, or a method that takes `&self`. An integer or a shared
/// reference is also read by a copy of its value.
fn shared_use<'tcx>(tcx: TyCtxt<'tcx>, typeck: &TypeckResults<'tcx>, expr: &Expr<'_>) -> bool {
    let parent = tcx.parent_hir_node(expr.hir_id);
    let ty = typeck.expr_ty(expr);
    if ty.is_integral() || matches!(ty.kind(), ty::Ref(_, _, Mutability::Not)) {
        return match parent {
            Node::Expr(Expr {
                kind: ExprKind::Assign(target, ..) | ExprKind::AssignOp(_, target, _),
                ..
            }) => target.hir_id != expr.hir_id,
            Node::Expr(Expr {
                kind: ExprKind::AddrOf(_, Mutability::Mut, _),
                ..
            }) => false,
            Node::Expr(
                call @ Expr {
                    kind: ExprKind::MethodCall(_, receiver, ..),
                    ..
                },
            ) if receiver.hir_id == expr.hir_id => typeck
                .type_dependent_def_id(call.hir_id)
                .is_some_and(|def_id| {
                    !matches!(
                        first_input(tcx, def_id).map(Ty::kind),
                        Some(ty::Ref(_, _, Mutability::Mut))
                    )
                }),
            _ => true,
        };
    }
    match parent {
        Node::Expr(Expr {
            kind: ExprKind::AddrOf(BorrowKind::Ref, Mutability::Not, _),
            ..
        }) => true,
        Node::Expr(
            parent @ Expr {
                kind: ExprKind::MethodCall(_, receiver, _, _),
                ..
            },
        ) if receiver.hir_id == expr.hir_id => typeck
            .type_dependent_def_id(parent.hir_id)
            .is_some_and(|def_id| {
                matches!(
                    first_input(tcx, def_id).map(Ty::kind),
                    Some(ty::Ref(_, _, Mutability::Not))
                ) || paths::lookup(tcx, def_id, KEEPS_LENGTH, |path| path).is_some()
                    || tcx.inherent_impl_of_assoc(def_id).is_some_and(|block| {
                        matches!(
                            tcx.type_of(block)
                                .instantiate_identity()
                                .skip_normalization()
                                .kind(),
                            ty::Slice(_) | ty::Array(..)
                        )
                    })
            }),
        Node::Expr(Expr {
            kind: ExprKind::Index(base, ..),
            ..
        }) if base.hir_id == expr.hir_id => {
            let ty = typeck.expr_ty(expr).peel_refs();
            is_sequence(tcx, ty) || matches!(ty.kind(), ty::Array(..))
        }
        _ => false,
    }
}

/// The type of the first parameter of a function, as declared.
fn first_input(tcx: TyCtxt<'_>, def_id: DefId) -> Option<Ty<'_>> {
    tcx.fn_sig(def_id)
        .instantiate_identity()
        .skip_normalization()
        .skip_binder()
        .inputs()
        .first()
        .copied()
}
