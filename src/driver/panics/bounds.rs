use rustc_ast::LitKind;
use rustc_attr_ir::LangItem;
use rustc_hir::def::{DefKind, Res};
use rustc_hir::{
    BinOpKind, BindingMode, ByRef, Expr, ExprKind, HirId, MatchSource, Mutability, Node, PatKind,
};
use rustc_middle::ty::{self, Ty, TyCtxt, TypeckResults};
use rustc_span::sym;

use super::places::immutable_let_init;
use crate::paths;

/// What the code around a value shows about how large it can be.
pub struct Bounds<'a, 'tcx> {
    pub tcx: TyCtxt<'tcx>,
    pub typeck: &'a TypeckResults<'tcx>,
}

/// The ends of a range expression, as written.
#[derive(Clone, Copy)]
pub enum Range<'tcx> {
    Full,
    /// `start..`
    From(&'tcx Expr<'tcx>),
    /// `..end`
    To(&'tcx Expr<'tcx>),
    /// `..=end`
    ToInclusive(&'tcx Expr<'tcx>),
    /// `start..end`
    Between(&'tcx Expr<'tcx>, &'tcx Expr<'tcx>),
    /// `start..=end`
    BetweenInclusive(&'tcx Expr<'tcx>, &'tcx Expr<'tcx>),
}

/// Calls that convert an integer to a wider one without changing it.
const WIDENING: &[&str] = &["core::convert::From::from"];

/// The iterators over each element of a collection once, in order.
const ELEMENTS: &[&str] = &[
    "core::slice::iter",
    "core::slice::iter_mut",
    "core::iter::IntoIterator::into_iter",
];

impl<'tcx> Bounds<'_, 'tcx> {
    /// `index` reads inside `receiver`: an integer index below its length, or a range that
    /// ends within it and does not start after its end. The length is the one a fixed-size
    /// array has by its type.
    pub fn index_fits(&self, receiver: &'tcx Expr<'tcx>, index: &'tcx Expr<'tcx>) -> bool {
        let Some(len) = self.fixed_len(receiver) else {
            return false;
        };
        match self.range(index) {
            Some(range) => self.range_fits(range, len),
            None => len
                .checked_sub(1)
                .is_some_and(|last| self.at_most(index, last, 0)),
        }
    }

    fn range_fits(&self, range: Range<'tcx>, len: u128) -> bool {
        let last = len.checked_sub(1);
        match range {
            Range::Full => true,
            Range::From(start) => self.at_most(start, len, 0),
            Range::To(end) => self.at_most(end, len, 0),
            Range::ToInclusive(end) => last.is_some_and(|last| self.at_most(end, last, 0)),
            Range::Between(start, end) => self.at_most(end, len, 0) && self.not_after(start, end),
            Range::BetweenInclusive(start, end) => {
                last.is_some_and(|last| self.at_most(end, last, 0)) && self.not_after(start, end)
            }
        }
    }

    /// `start <= end`, from their values.
    fn not_after(&self, start: &Expr<'_>, end: &Expr<'_>) -> bool {
        match (self.constant(start), self.constant(end)) {
            (Some(0), _) => true,
            (Some(start), Some(end)) => start <= end,
            _ => false,
        }
    }

    /// The range that `expr` builds, when it is a range literal.
    pub fn range(&self, expr: &'tcx Expr<'tcx>) -> Option<Range<'tcx>> {
        let ty::Adt(adt, _) = self.typeck.expr_ty(expr).kind() else {
            return None;
        };
        let is = |item: LangItem| self.tcx.is_lang_item(adt.did(), item);
        if is(LangItem::RangeFull) {
            return Some(Range::Full);
        }
        if is(LangItem::RangeInclusiveStruct) {
            let ExprKind::Call(_, [start, end]) = expr.kind else {
                return None;
            };
            return Some(Range::BetweenInclusive(start, end));
        }
        let ExprKind::Struct(_, fields, _) = expr.kind else {
            return None;
        };
        let field = |name| {
            fields
                .iter()
                .find(|field| field.ident.name == name)
                .map(|field| field.expr)
        };
        if is(LangItem::Range) {
            Some(Range::Between(field(sym::start)?, field(sym::end)?))
        } else if is(LangItem::RangeFrom) {
            Some(Range::From(field(sym::start)?))
        } else if is(LangItem::RangeTo) {
            Some(Range::To(field(sym::end)?))
        } else if is(LangItem::RangeToInclusive) {
            Some(Range::ToInclusive(field(sym::end)?))
        } else {
            None
        }
    }

    /// The length of a fixed-size array, behind any references, or of a constant range of
    /// one (`array[2..6]`).
    pub fn fixed_len(&self, expr: &'tcx Expr<'tcx>) -> Option<u128> {
        if let ty::Array(_, len) = self.typeck.expr_ty(expr).peel_refs().kind() {
            return len.try_to_target_usize(self.tcx).map(u128::from);
        }
        match expr.kind {
            ExprKind::AddrOf(_, _, inner) | ExprKind::DropTemps(inner) => self.fixed_len(inner),
            ExprKind::Index(base, index, _) => {
                let len = self.fixed_len(base)?;
                let (start, end) = match self.range(index)? {
                    Range::Full => (0, len),
                    Range::From(start) => (self.constant(start)?, len),
                    Range::To(end) => (0, self.constant(end)?),
                    Range::ToInclusive(end) => (0, self.constant(end)?.checked_add(1)?),
                    Range::Between(start, end) => (self.constant(start)?, self.constant(end)?),
                    Range::BetweenInclusive(start, end) => {
                        (self.constant(start)?, self.constant(end)?.checked_add(1)?)
                    }
                };
                end.checked_sub(start)
            }
            _ => None,
        }
    }

    /// The value of an unsigned integer expression that the compiler knows: a literal, a
    /// named constant, and arithmetic and widening casts of them.
    pub fn constant(&self, expr: &Expr<'_>) -> Option<u128> {
        if !matches!(self.typeck.expr_ty(expr).kind(), ty::Uint(_)) {
            return None;
        }
        match expr.kind {
            ExprKind::Lit(lit) => match lit.node {
                LitKind::Int(value, _) => Some(value.get()),
                _ => None,
            },
            ExprKind::Path(ref qpath) => {
                let Res::Def(DefKind::Const | DefKind::AssocConst, def_id) =
                    self.typeck.qpath_res(qpath, expr.hir_id)
                else {
                    return None;
                };
                let value = self.tcx.const_eval_poly(def_id).ok()?;
                Some(value.try_to_scalar_int()?.to_bits_unchecked())
            }
            ExprKind::Binary(op, left, right) => {
                let (left, right) = (self.constant(left)?, self.constant(right)?);
                match op.node {
                    BinOpKind::Add => left.checked_add(right),
                    BinOpKind::Sub => left.checked_sub(right),
                    BinOpKind::Mul => left.checked_mul(right),
                    BinOpKind::Div => left.checked_div(right),
                    _ => None,
                }
            }
            ExprKind::Cast(inner, _) | ExprKind::DropTemps(inner) => {
                let value = self.constant(inner)?;
                (value <= self.type_max(self.typeck.expr_ty(expr))?).then_some(value)
            }
            _ => None,
        }
    }

    /// `expr <= limit`, following at most two immutable locals.
    fn at_most(&self, expr: &'tcx Expr<'tcx>, limit: u128, hops: usize) -> bool {
        if let Some(value) = self.constant(expr) {
            return value <= limit;
        }
        match expr.kind {
            ExprKind::DropTemps(inner) => self.at_most(inner, limit, hops),
            ExprKind::Cast(inner, _) => self.widened_at_most(expr, inner, limit, hops),
            ExprKind::Call(callee, [arg]) => {
                let ExprKind::Path(qpath) = &callee.kind else {
                    return false;
                };
                let Res::Def(_, def_id) = self.typeck.qpath_res(qpath, callee.hir_id) else {
                    return false;
                };
                paths::lookup(self.tcx, def_id, WIDENING, |path| path).is_some()
                    && self.widened_at_most(expr, arg, limit, hops)
            }
            ExprKind::Path(rustc_hir::QPath::Resolved(None, path)) if hops < 2 => {
                let Res::Local(local) = path.res else {
                    return false;
                };
                if let Some(init) = immutable_let_init(self.tcx, local) {
                    return self.at_most(init, limit, hops + 1);
                }
                self.loop_item_at_most(local, limit, hops + 1)
            }
            _ => false,
        }
    }

    /// `outer`, which converts `inner` to a wider unsigned type, is at most `limit`: by the
    /// value of `inner`, by the largest value of its type, or by the largest discriminant of
    /// the fieldless enum it is.
    fn widened_at_most(
        &self,
        outer: &Expr<'_>,
        inner: &'tcx Expr<'tcx>,
        limit: u128,
        hops: usize,
    ) -> bool {
        let (Some(outer_max), from) = (
            self.type_max(self.typeck.expr_ty(outer)),
            self.typeck.expr_ty(inner),
        ) else {
            return false;
        };
        if let Some(largest) = self.enum_max(from) {
            return largest <= limit;
        }
        let Some(inner_max) = self.type_max(from) else {
            return false;
        };
        inner_max <= outer_max && (inner_max <= limit || self.at_most(inner, limit, hops))
    }

    /// The largest value of an unsigned integer type or of `bool`.
    fn type_max(&self, ty: Ty<'_>) -> Option<u128> {
        match ty.kind() {
            ty::Bool => Some(1),
            ty::Uint(uint) => {
                let bits = uint
                    .bit_width()
                    .unwrap_or(self.tcx.data_layout.pointer_size().bits());
                Some(u128::MAX >> (128 - bits))
            }
            _ => None,
        }
    }

    /// The largest discriminant of an enum without fields, when none is negative.
    fn enum_max(&self, ty: Ty<'tcx>) -> Option<u128> {
        let ty::Adt(adt, _) = ty.kind() else {
            return None;
        };
        if !adt.is_enum() || !adt.is_payloadfree() {
            return None;
        }
        let mut largest = 0;
        for (_, discr) in adt.discriminants(self.tcx) {
            let size = discr.ty.primitive_size(self.tcx);
            if matches!(discr.ty.kind(), ty::Int(_)) && size.sign_extend(discr.val) < 0 {
                return None;
            }
            largest = largest.max(discr.val);
        }
        Some(largest)
    }

    /// The item of a `for` loop is at most `limit`: the loop runs over a range whose end is,
    /// or `local` is the index that `enumerate` gives over each element of a fixed-size array.
    fn loop_item_at_most(&self, local: HirId, limit: u128, hops: usize) -> bool {
        let Some((head, position)) = for_loop_head(self.tcx, local) else {
            return false;
        };
        match (position, self.range(head)) {
            (None, Some(Range::Between(_, end) | Range::To(end))) => limit
                .checked_add(1)
                .is_some_and(|limit| self.at_most(end, limit, hops)),
            (None, Some(Range::BetweenInclusive(_, end) | Range::ToInclusive(end))) => {
                self.at_most(end, limit, hops)
            }
            (Some(0), None) => self
                .enumerated(head)
                .and_then(|elements| self.fixed_len(elements))
                .is_some_and(|count| count.checked_sub(1).is_none_or(|last| last <= limit)),
            _ => false,
        }
    }

    /// `elements` of `elements.iter().enumerate()`, `iter_mut` or `into_iter`.
    fn enumerated(&self, head: &'tcx Expr<'tcx>) -> Option<&'tcx Expr<'tcx>> {
        let ExprKind::MethodCall(_, iter, [], _) = head.kind else {
            return None;
        };
        let def_id = self.typeck.type_dependent_def_id(head.hir_id)?;
        paths::lookup(
            self.tcx,
            def_id,
            &["core::iter::Iterator::enumerate"],
            |path| path,
        )?;
        let ExprKind::MethodCall(_, elements, [], _) = iter.kind else {
            return None;
        };
        let def_id = self.typeck.type_dependent_def_id(iter.hir_id)?;
        paths::lookup(self.tcx, def_id, ELEMENTS, |path| path)?;
        Some(elements)
    }
}

/// The iterated expression of the `for` loop whose pattern binds `local`, and where `local`
/// sits in a tuple pattern (`None` when it is the whole pattern). The binding is immutable.
fn for_loop_head(tcx: TyCtxt<'_>, local: HirId) -> Option<(&Expr<'_>, Option<usize>)> {
    let Node::Pat(binding) = tcx.hir_node(local) else {
        return None;
    };
    let PatKind::Binding(BindingMode(ByRef::No, Mutability::Not), _, _, None) = binding.kind else {
        return None;
    };
    let mut pattern = binding;
    let mut position = None;
    if let Some(outer) = outer_pattern(tcx, pattern.hir_id)
        && let PatKind::Tuple(items, dots) = outer.kind
        && dots.as_opt_usize().is_none()
    {
        position = items.iter().position(|item| item.hir_id == pattern.hir_id);
        pattern = outer;
    }
    let some = outer_pattern(tcx, pattern.hir_id)?;
    let Node::Arm(arm) = tcx.parent_hir_node(some.hir_id) else {
        return None;
    };
    let Node::Expr(Expr {
        kind: ExprKind::Match(_, _, MatchSource::ForLoopDesugar),
        ..
    }) = tcx.parent_hir_node(arm.hir_id)
    else {
        return None;
    };
    let next = tcx.parent_hir_id(arm.hir_id);
    tcx.hir_parent_iter(next).find_map(|(_, node)| match node {
        Node::Expr(Expr {
            kind: ExprKind::Match(scrutinee, _, MatchSource::ForLoopDesugar),
            ..
        }) => match scrutinee.kind {
            ExprKind::Call(_, [head]) => Some((head, position)),
            _ => None,
        },
        _ => None,
    })
}

/// The pattern that holds a pattern, also as a field of a struct pattern such as `Some(..)`.
fn outer_pattern(tcx: TyCtxt<'_>, pattern: HirId) -> Option<&rustc_hir::Pat<'_>> {
    match tcx.parent_hir_node(pattern) {
        Node::Pat(outer) => Some(outer),
        Node::PatField(field) => match tcx.parent_hir_node(field.hir_id) {
            Node::Pat(outer) => Some(outer),
            _ => None,
        },
        _ => None,
    }
}
