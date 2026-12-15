//! What the code around a panic site proves about it: that an index is below the length of
//! the sequence it reads, or that an `Option` or a `Result` holds a value before `unwrap`.
//!
//! A proof is a check that holds where the site runs and that no code between the check and
//! the site can undo:
//!
//! - a condition the site is under: the `then` or `else` branch of an `if`, the right side of
//!   `&&` or `||`, the body of a `while`, or a `match` arm on `len()`;
//! - an earlier `if` in an enclosing block whose `then` branch leaves (`return`, `break`,
//!   `continue`, a panic), which `assert!` is too;
//! - the header of a `for` loop over `0..v.len()` or `v.iter().enumerate()`.
//!
//! A check compares an index with `len()` (`i < v.len()`, `v.len() >= 3`, `v.len() == 2`,
//! `i + 1 < v.len()`), asks `is_empty()`, or asks whether `first()`, `last()` or `get(i)` is
//! `Some`; for `unwrap`, `is_some`, `is_ok`, `is_none` or `is_err` of the same place.
//!
//! A check outside a closure counts inside it only when nothing can change the place (see
//! [`frozen`]). An index that a search over the same sequence returned (`binary_search`,
//! `partition_point`, `position`) is in bounds too: see [`searched_index`]. So is a literal
//! index into the areas ratatui's `Layout::split` returns: see [`known_len`].

use rustc_ast::LitKind;
use rustc_attr_ir::LangItem;
use rustc_hir::def::Res;
use rustc_hir::intravisit::{self, Visitor};
use rustc_hir::{
    BinOpKind, BindingMode, ByRef, Expr, ExprKind, HirId, LoopSource, MatchSource, Mutability,
    Node, Pat, PatExprKind, PatKind, QPath, StmtKind, UnOp,
};
use rustc_middle::hir::nested_filter;
use rustc_middle::ty::{self, Ty, TyCtxt, TypeckResults};
use rustc_span::{BytePos, Span, sym};

use korsai::models::schema::ActiveModels;

use super::places::{
    CHECK_VIEWS, Place, Range, UNWRAP_VIEWS, callee, calls, immutable_let_init, is_ok_or,
    length_of, let_init, range, same_loop, seen, shared_use, unchanged_between, unchanged_in,
    viewed,
};
use super::{
    Bound, ENDS, Found, ITERS, SOME_ONLY_IF_SOME, ascii_text_len, int_literal, is_some_call,
    is_variant_pattern, pattern_init, search_of,
};
use crate::paths;

/// What a value is made of: a constant, a place read as an integer, or the length of a place,
/// plus a constant.
#[derive(Clone, PartialEq, Eq)]
enum Base {
    Zero,
    Var(Place),
    Len(Place),
}

#[derive(Clone)]
struct Term {
    base: Base,
    offset: i128,
}

impl Term {
    fn constant(value: i128) -> Term {
        Term {
            base: Base::Zero,
            offset: value,
        }
    }

    fn plus(mut self, value: i128) -> Term {
        self.offset += value;
        self
    }

    /// Whenever `self <= len`, `need <= len` too.
    fn covers(&self, need: &Term) -> bool {
        self.base == need.base && need.offset <= self.offset
    }
}

/// What a check shows when it holds.
enum Fact {
    /// The term is at most the length of the place.
    AtMostLen(Term, Place),
    /// The byte of the place at the term is ASCII, so a `str` cut before or after it falls
    /// between characters.
    AsciiAt(Term, Place),
    /// The `Option` or `Result` holds a value.
    Holds(Place),
}

/// `receiver[index]` stays within the bounds of a slice, an array, a `Vec`, a `VecDeque` or a
/// `str`, and a cut of a `str` falls between characters.
pub fn index_proven<'tcx>(
    tcx: TyCtxt<'tcx>,
    typeck: &TypeckResults<'tcx>,
    receiver: &'tcx Expr<'tcx>,
    index: &'tcx Expr<'tcx>,
    models: &ActiveModels,
) -> bool {
    let Some(place) = seen(tcx, typeck, receiver) else {
        return false;
    };
    let text = matches!(
        typeck.expr_ty_adjusted(receiver).peel_refs().kind(),
        ty::Str
    );
    if !text && !indexable(tcx, typeck.expr_ty_adjusted(receiver), models) {
        return false;
    }
    let Some(needs) = index_needs(tcx, typeck, index, models) else {
        return false;
    };
    if !no_underflow(tcx, typeck, receiver, &place, index, models) {
        return false;
    }
    if !text {
        return needs
            .into_iter()
            .all(|need| at_most_len(tcx, typeck, receiver, &place, need, models));
    }
    // A range of a `str`: each cut is at most the length and falls between characters. An
    // inclusive range cuts after its end, which `cuts` does not give.
    matches!(
        range(tcx, typeck, index),
        Some(Range::From(_) | Range::To(_) | Range::Between(..))
    ) && cuts(index)
        .into_iter()
        .all(|cut| str_cut_at(tcx, typeck, receiver, &place, cut, models))
}

/// `cut` is at most the length of `receiver` (`str`) and falls on a character boundary.
pub fn str_cut_proven<'tcx>(
    tcx: TyCtxt<'tcx>,
    typeck: &TypeckResults<'tcx>,
    receiver: &'tcx Expr<'tcx>,
    cut: &'tcx Expr<'tcx>,
    models: &ActiveModels,
) -> bool {
    let Some(place) = seen(tcx, typeck, receiver) else {
        return false;
    };
    str_cut_at(tcx, typeck, receiver, &place, cut, models)
}

fn str_cut_at<'tcx>(
    tcx: TyCtxt<'tcx>,
    typeck: &TypeckResults<'tcx>,
    receiver: &'tcx Expr<'tcx>,
    place: &Place,
    cut: &'tcx Expr<'tcx>,
    models: &ActiveModels,
) -> bool {
    searched_cut(tcx, typeck, receiver, place, cut, models)
        || term_of(tcx, typeck, cut, 0, models)
            .is_some_and(|at| at_most_len(tcx, typeck, receiver, place, at, models))
            && between_characters(tcx, typeck, receiver, place, cut, models)
}

/// `cut` is where `find` or `rfind` over the same `str` matched, or the length when it did
/// not (`unwrap_or(text.len())`), or up to the length of an ASCII pattern past the match.
fn searched_cut<'tcx>(
    tcx: TyCtxt<'tcx>,
    typeck: &TypeckResults<'tcx>,
    site: &'tcx Expr<'tcx>,
    place: &Place,
    cut: &'tcx Expr<'tcx>,
    models: &ActiveModels,
) -> bool {
    let (found, past) = match cut.kind {
        ExprKind::Binary(op, left, right) if op.node == BinOpKind::Add => {
            match int_literal(right) {
                Some(past) => (left, past),
                None => return false,
            }
        }
        _ => (cut, 0),
    };
    let Some(search) = search_of(tcx, typeck, found, 0, models) else {
        return false;
    };
    let Found::Index(bound) = search.found else {
        return false;
    };
    search.place == *place
        && (past == 0 || bound == Bound::Below && search.pattern.is_some_and(|len| past <= len))
        && (frozen(tcx, typeck, place)
            || same_loop(tcx, search.expr.hir_id, site.hir_id)
                && unchanged_between(tcx, typeck, place, search.expr.span, site))
}

/// The positions where a range cuts a `str`.
fn cuts<'tcx>(index: &'tcx Expr<'tcx>) -> Vec<&'tcx Expr<'tcx>> {
    match index.kind {
        ExprKind::Struct(_, fields, _) => fields.iter().map(|field| field.expr).collect(),
        ExprKind::Call(_, bounds) => bounds.iter().collect(),
        _ => vec![index],
    }
}

/// A cut of a `str` at `cut` falls between characters: at the start or the end, or next to a
/// byte that a check shows to be ASCII.
fn between_characters<'tcx>(
    tcx: TyCtxt<'tcx>,
    typeck: &TypeckResults<'tcx>,
    site: &'tcx Expr<'tcx>,
    place: &Place,
    cut: &'tcx Expr<'tcx>,
    models: &ActiveModels,
) -> bool {
    let Some(at) = term_of(tcx, typeck, cut, 0, models) else {
        return false;
    };
    let edge = match &at.base {
        Base::Zero => at.offset == 0,
        Base::Len(of) => of == place && at.offset == 0,
        Base::Var(_) => false,
    };
    edge || facts_around(tcx, typeck, site, models)
        .into_iter()
        .any(|(check, fact, in_closure)| {
            matches!(&fact, Fact::AsciiAt(byte, of) if of == place
                && byte.base == at.base
                && (byte.offset == at.offset || byte.offset + 1 == at.offset))
                && still(tcx, typeck, place, check, in_closure, site)
                && match &at.base {
                    Base::Var(index) => still(tcx, typeck, index, check, in_closure, site),
                    _ => true,
                }
        })
}

/// `index` is below the length of `receiver` (`below`), or at most its length: what
/// `remove`, `insert`, `split_at` and the like need.
pub fn argument_proven<'tcx>(
    tcx: TyCtxt<'tcx>,
    typeck: &TypeckResults<'tcx>,
    receiver: &'tcx Expr<'tcx>,
    index: &'tcx Expr<'tcx>,
    needed: Bound,
    models: &ActiveModels,
) -> bool {
    let Some(place) = seen(tcx, typeck, receiver) else {
        return false;
    };
    if !indexable(tcx, typeck.expr_ty_adjusted(receiver), models) {
        return false;
    }
    let Some(term) = term_of(tcx, typeck, index, 0, models) else {
        return false;
    };
    at_most_len(
        tcx,
        typeck,
        receiver,
        &place,
        term.plus(i128::from(needed == Bound::Below)),
        models,
    ) && no_underflow(tcx, typeck, receiver, &place, index, models)
}

/// Each `place.len() - k` in `index` stays at or above zero: the length is at least `k`.
fn no_underflow<'tcx>(
    tcx: TyCtxt<'tcx>,
    typeck: &TypeckResults<'tcx>,
    receiver: &'tcx Expr<'tcx>,
    place: &Place,
    index: &'tcx Expr<'tcx>,
    models: &ActiveModels,
) -> bool {
    cuts(index)
        .into_iter()
        .all(|part| match term_of(tcx, typeck, part, 0, models) {
            Some(Term {
                base: Base::Len(of),
                offset,
            }) if of == *place && offset < 0 => at_most_len(
                tcx,
                typeck,
                receiver,
                place,
                Term::constant(-offset),
                models,
            ),
            _ => true,
        })
}

/// `receiver.unwrap()` (or `expect`) runs only after a check that the same place holds a
/// value.
pub fn unwrap_proven<'tcx>(
    tcx: TyCtxt<'tcx>,
    typeck: &TypeckResults<'tcx>,
    receiver: &'tcx Expr<'tcx>,
    models: &ActiveModels,
) -> bool {
    if let Some((place, need)) = element_need(tcx, typeck, receiver, models)
        && at_most_len(tcx, typeck, receiver, &place, need, models)
    {
        return true;
    }
    let Some(place) = Place::of(viewed(tcx, typeck, receiver, UNWRAP_VIEWS)) else {
        return false;
    };
    facts_around(tcx, typeck, receiver, models)
        .into_iter()
        .any(|(check, fact, in_closure)| {
            matches!(&fact, Fact::Holds(at) if *at == place)
                && still(tcx, typeck, &place, check, in_closure, receiver)
        })
}

/// Iterator methods that return `Some` for an iterator that yields anything.
const SOME_IF_ANY: &[&str] = &[
    "core::iter::Iterator::next",
    "core::iter::Iterator::last",
    "core::iter::Iterator::max",
    "core::iter::Iterator::min",
    "core::iter::Iterator::max_by",
    "core::iter::Iterator::min_by",
    "core::iter::Iterator::max_by_key",
    "core::iter::Iterator::min_by_key",
    "core::iter::Iterator::reduce",
    "core::iter::DoubleEndedIterator::next_back",
];

/// Iterator adapters that yield one item for each item they take.
const ONE_FOR_ONE: &[&str] = &[
    "core::iter::Iterator::map",
    "core::iter::Iterator::copied",
    "core::iter::Iterator::cloned",
    "core::iter::Iterator::enumerate",
    "core::iter::Iterator::rev",
];

/// The sequence and the length at which `option` is `Some`: `v.first()`, `v.last()`,
/// `v.get(i)`, or `v.iter().max()` and the like, also after `map` or `copied`.
fn element_need<'tcx>(
    tcx: TyCtxt<'tcx>,
    typeck: &TypeckResults<'tcx>,
    option: &'tcx Expr<'tcx>,
    models: &ActiveModels,
) -> Option<(Place, Term)> {
    if let Some(Fact::AtMostLen(need, place)) = element_of(tcx, typeck, option, models) {
        return Some((place, need));
    }
    let ExprKind::MethodCall(_, iter, _, _) = option.kind else {
        return None;
    };
    if !calls(tcx, typeck, option, SOME_IF_ANY) {
        return None;
    }
    Some((counted(tcx, typeck, iter)?, Term::constant(1)))
}

/// The sequence that `iter` yields one item for each element of: `v.iter()`, also after
/// [`ONE_FOR_ONE`] adapters.
fn counted<'tcx>(
    tcx: TyCtxt<'tcx>,
    typeck: &TypeckResults<'tcx>,
    mut iter: &'tcx Expr<'tcx>,
) -> Option<Place> {
    while let ExprKind::MethodCall(_, receiver, _, _) = iter.kind
        && calls(tcx, typeck, iter, ONE_FOR_ONE)
    {
        iter = receiver;
    }
    let ExprKind::MethodCall(_, sequence, [], _) = iter.kind else {
        return None;
    };
    calls(tcx, typeck, iter, ITERS).then_some(())?;
    seen(tcx, typeck, sequence)
}

/// `place` has at `site` the value it had at `check`: no code between them can change it, or
/// nothing can change it at all, as when the site is in a closure that may run later.
fn still<'tcx>(
    tcx: TyCtxt<'tcx>,
    typeck: &TypeckResults<'tcx>,
    place: &Place,
    check: &Expr<'_>,
    in_closure: bool,
    site: &Expr<'_>,
) -> bool {
    frozen(tcx, typeck, place)
        || !in_closure
            && same_loop(tcx, check.hir_id, site.hir_id)
            && unchanged_between(tcx, typeck, place, check.span, site)
}

/// Nothing can change `place`: its local is bound without `mut` and is not a `&mut`.
fn frozen(tcx: TyCtxt<'_>, typeck: &TypeckResults<'_>, place: &Place) -> bool {
    let Node::Pat(binding) = tcx.hir_node(place.local) else {
        return false;
    };
    matches!(
        binding.kind,
        PatKind::Binding(BindingMode(ByRef::No, Mutability::Not), ..)
    ) && typeck
        .node_type_opt(place.local)
        .is_some_and(|ty| !matches!(ty.kind(), ty::Ref(_, _, Mutability::Mut)))
}

/// A slice, an array, a `Vec`, a `VecDeque`, or a modeled slice-like type, behind any references.
fn indexable(tcx: TyCtxt<'_>, ty: Ty<'_>, models: &ActiveModels) -> bool {
    match ty.peel_refs().kind() {
        ty::Slice(_) | ty::Array(..) => true,
        ty::Adt(adt, _) => {
            tcx.get_diagnostic_name(adt.did())
                .is_some_and(|name| matches!(name.as_str(), "Vec" | "VecDeque"))
                || paths::lookup_set(tcx, adt.did(), &models.panics.slice_types).is_some()
        }
        _ => false,
    }
}

/// What must be at most the length for `index` to stay in bounds: `i + 1` for `[i]`, the end
/// for a range. `None` when the index is not understood or a range can run backwards.
fn index_needs<'tcx>(
    tcx: TyCtxt<'tcx>,
    typeck: &TypeckResults<'tcx>,
    index: &'tcx Expr<'tcx>,
    models: &ActiveModels,
) -> Option<Vec<Term>> {
    let term = |expr: &'tcx Expr<'tcx>| term_of(tcx, typeck, expr, 0, models);
    if let ExprKind::Call(range, [start, end]) = index.kind
        && callee(typeck, range)
            .is_some_and(|def_id| tcx.is_lang_item(def_id, LangItem::RangeInclusiveNew))
    {
        let (start, end) = (term(start)?, term(end)?.plus(1));
        return ordered(tcx, typeck, &start, &end).then(|| vec![end]);
    }
    let ExprKind::Struct(_, fields, _) = index.kind else {
        return Some(vec![term(index)?.plus(1)]);
    };
    let ty::Adt(range, _) = typeck.expr_ty(index).kind() else {
        return None;
    };
    let bound = |name| {
        fields
            .iter()
            .find(|field| field.ident.name == name)
            .map(|field| field.expr)
    };
    let is = |item: LangItem| tcx.is_lang_item(range.did(), item);
    if is(LangItem::Range) {
        let (start, end) = (term(bound(sym::start)?)?, term(bound(sym::end)?)?);
        ordered(tcx, typeck, &start, &end).then(|| vec![end])
    } else if is(LangItem::RangeFrom) {
        Some(vec![term(bound(sym::start)?)?])
    } else if is(LangItem::RangeTo) {
        Some(vec![term(bound(sym::end)?)?])
    } else if is(LangItem::RangeToInclusive) {
        Some(vec![term(bound(sym::end)?)?.plus(1)])
    } else {
        None
    }
}

/// `start <= end` whatever the values: both are one place or both constant, or the end is a
/// counter that never goes below the start.
fn ordered<'tcx>(
    tcx: TyCtxt<'tcx>,
    typeck: &TypeckResults<'tcx>,
    start: &Term,
    end: &Term,
) -> bool {
    match (&start.base, &end.base) {
        (one, other) if one == other => start.offset <= end.offset,
        (Base::Zero, Base::Var(counter)) => least_value(tcx, typeck, counter)
            .is_some_and(|least| start.offset <= least + end.offset),
        _ => false,
    }
}

/// The least value a local can hold: the literal its `let` binds, when the only writes to it
/// add a literal (`i += 1`).
fn least_value<'tcx>(
    tcx: TyCtxt<'tcx>,
    typeck: &TypeckResults<'tcx>,
    counter: &Place,
) -> Option<i128> {
    if !counter.fields.is_empty() {
        return None;
    }
    let start = i128::try_from(int_literal(let_init(tcx, counter.local)?)?).ok()?;
    let owner = tcx.hir_enclosing_body_owner(counter.local);
    let root = tcx.typeck_root_def_id(owner.to_def_id()).as_local()?;
    let mut grows = Grows {
        tcx,
        typeck,
        local: counter.local,
        only: true,
    };
    grows.visit_expr(tcx.hir_body_owned_by(root).value);
    grows.only.then_some(start)
}

/// Whether every use of a local reads it or adds a literal to it.
struct Grows<'a, 'tcx> {
    tcx: TyCtxt<'tcx>,
    typeck: &'a TypeckResults<'tcx>,
    local: HirId,
    only: bool,
}

impl<'tcx> Visitor<'tcx> for Grows<'_, 'tcx> {
    type NestedFilter = nested_filter::OnlyBodies;

    fn maybe_tcx(&mut self) -> Self::MaybeTyCtxt {
        self.tcx
    }

    fn visit_expr(&mut self, expr: &'tcx Expr<'tcx>) {
        if let ExprKind::Path(QPath::Resolved(None, path)) = expr.kind
            && path.res == Res::Local(self.local)
        {
            let added = matches!(
                self.tcx.parent_hir_node(expr.hir_id),
                Node::Expr(Expr {
                    kind: ExprKind::AssignOp(op, target, amount),
                    ..
                }) if target.hir_id == expr.hir_id
                    && op.node == rustc_hir::AssignOpKind::AddAssign
                    && int_literal(amount).is_some()
            );
            self.only &= added || shared_use(self.tcx, self.typeck, expr);
        }
        intravisit::walk_expr(self, expr);
    }
}

/// `expr` as a term: a literal, a place, `place.len()`, an immutable local bound to one of
/// them, or one of them plus or minus a literal.
fn term_of<'tcx>(
    tcx: TyCtxt<'tcx>,
    typeck: &TypeckResults<'tcx>,
    expr: &'tcx Expr<'tcx>,
    hops: usize,
    models: &ActiveModels,
) -> Option<Term> {
    if let Some(value) = int_literal(expr) {
        return Some(Term::constant(i128::try_from(value).ok()?));
    }
    match expr.kind {
        ExprKind::Binary(op, left, right) if op.node == BinOpKind::Add => {
            if let Some(value) = int_literal(right) {
                Some(term_of(tcx, typeck, left, hops, models)?.plus(i128::try_from(value).ok()?))
            } else {
                let value = int_literal(left)?;
                Some(term_of(tcx, typeck, right, hops, models)?.plus(i128::try_from(value).ok()?))
            }
        }
        ExprKind::Binary(op, left, right) if op.node == BinOpKind::Sub => {
            let value = int_literal(right)?;
            Some(term_of(tcx, typeck, left, hops, models)?.plus(-i128::try_from(value).ok()?))
        }
        ExprKind::DropTemps(inner) => term_of(tcx, typeck, inner, hops, models),
        ExprKind::Cast(inner, _) if matches!(typeck.expr_ty(inner).kind(), ty::Uint(_)) => {
            term_of(tcx, typeck, inner, hops, models)
        }
        // At least `receiver - k`, and only above it where that would be below zero.
        ExprKind::MethodCall(segment, receiver, [amount], _)
            if segment.ident.as_str() == "saturating_sub" =>
        {
            let value = int_literal(amount)?;
            Some(term_of(tcx, typeck, receiver, hops, models)?.plus(-i128::try_from(value).ok()?))
        }
        ExprKind::MethodCall(..) => Some(Term {
            base: Base::Len(length_of(tcx, typeck, expr, models)?),
            offset: 0,
        }),
        ExprKind::Path(QPath::Resolved(None, path)) => {
            let Res::Local(local) = path.res else {
                return None;
            };
            if hops < 2
                && let Some(init) = immutable_let_init(tcx, local)
                && let Some(term) = term_of(tcx, typeck, init, hops + 1, models)
            {
                return Some(term);
            }
            Some(Term {
                base: Base::Var(Place::of(expr)?),
                offset: 0,
            })
        }
        ExprKind::Field(..) => Some(Term {
            base: Base::Var(Place::of(expr)?),
            offset: 0,
        }),
        _ => None,
    }
}

/// `need <= place.len()` holds at `site`.
/// `place` has at least `least` elements at `site`, by the checks that [`index_proven`] reads.
pub fn length_at_least<'tcx>(
    tcx: TyCtxt<'tcx>,
    typeck: &TypeckResults<'tcx>,
    site: &'tcx Expr<'tcx>,
    place: &Place,
    least: u128,
    models: &ActiveModels,
) -> bool {
    i128::try_from(least)
        .is_ok_and(|least| at_most_len(tcx, typeck, site, place, Term::constant(least), models))
}

fn at_most_len<'tcx>(
    tcx: TyCtxt<'tcx>,
    typeck: &TypeckResults<'tcx>,
    site: &'tcx Expr<'tcx>,
    place: &Place,
    need: Term,
    models: &ActiveModels,
) -> bool {
    // `v.len() - k` stays in bounds once the length is at least `k`.
    let need = match &need.base {
        Base::Len(of) if of == place => {
            if need.offset > 0 {
                return false;
            }
            Term::constant(-need.offset)
        }
        _ => need,
    };
    if need.base == Base::Zero && need.offset <= 0 {
        return true;
    }
    if let Base::Var(index) = &need.base
        && index.fields.is_empty()
        && loop_proves(tcx, typeck, index.local, place, &need, models)
    {
        return true;
    }
    if need.base == Base::Zero
        && (known_len(tcx, typeck, place).is_some_and(|len| need.offset <= len)
            || known_min_len(tcx, typeck, place, models).is_some_and(|len| need.offset <= len))
    {
        return true;
    }
    if let Some(source) = length_source(tcx, typeck, place, site, models)
        && let Base::Len(of) = &source.base
        && at_most_len(
            tcx,
            typeck,
            site,
            of,
            need.clone().plus(-source.offset),
            models,
        )
    {
        return true;
    }
    facts_around(tcx, typeck, site, models)
        .into_iter()
        .any(|(check, fact, in_closure)| {
            matches!(&fact, Fact::AtMostLen(term, of) if of == place && term.covers(&need))
                && still(tcx, typeck, place, check, in_closure, site)
                && match &need.base {
                    Base::Var(index) => still(tcx, typeck, index, check, in_closure, site),
                    _ => true,
                }
        })
}

/// The length a local sequence has at `site`, as the length of another plus a constant: one
/// that `vec![x; n]` made, or that `collect` made from `iter()` of another sequence through
/// adapters that keep the count. Between the `let` and the site, in a loop that runs both,
/// no code changes the local other than through its elements.
fn length_source<'tcx>(
    tcx: TyCtxt<'tcx>,
    typeck: &TypeckResults<'tcx>,
    place: &Place,
    site: &'tcx Expr<'tcx>,
    models: &ActiveModels,
) -> Option<Term> {
    if !place.fields.is_empty() {
        return None;
    }
    let init = let_init(tcx, place.local)?;
    let Node::LetStmt(statement) = tcx.parent_hir_node(place.local) else {
        return None;
    };
    let length = match init.kind {
        ExprKind::Call(maker, [_, count]) => {
            paths::lookup(
                tcx,
                callee(typeck, maker)?,
                &["alloc::vec::from_elem", "alloc::vec::from_elem_global"],
                |path| path,
            )?;
            term_of(tcx, typeck, count, 0, models)?
        }
        ExprKind::MethodCall(_, iter, [], _)
            if calls(tcx, typeck, init, &["core::iter::Iterator::collect"])
                && indexable(tcx, typeck.expr_ty(init), models) =>
        {
            Term {
                base: Base::Len(counted(tcx, typeck, iter)?),
                offset: 0,
            }
        }
        _ => return None,
    };
    let end = runs_until(tcx, statement.span, site);
    unchanged_in(tcx, typeck, place, (statement.span.hi(), end)).then_some(length)
}

/// Where the code that runs between `from` and `site` ends: the site, or the end of the
/// outermost loop around the site that `from` is not in.
fn runs_until(tcx: TyCtxt<'_>, from: Span, site: &Expr<'_>) -> BytePos {
    tcx.hir_parent_iter(site.hir_id)
        .filter_map(|(_, node)| match node {
            Node::Expr(
                looped @ Expr {
                    kind: ExprKind::Loop(..),
                    ..
                },
            ) if !looped.span.contains(from) => Some(looped.span.hi()),
            _ => None,
        })
        .last()
        .unwrap_or(site.span.lo())
}

/// What ratatui's `Layout::split` returns: one area for each constraint.
const LAYOUT_SPLITS: &[&str] = &[
    "ratatui::layout::Layout::split",
    "ratatui_core::layout::Layout::split",
];

/// Layout constructors, and which of their arguments holds the constraints.
const LAYOUT_CONSTRUCTORS: &[(&str, usize)] = &[
    ("ratatui::layout::Layout::vertical", 0),
    ("ratatui::layout::Layout::horizontal", 0),
    ("ratatui::layout::Layout::new", 1),
    ("ratatui_core::layout::Layout::vertical", 0),
    ("ratatui_core::layout::Layout::horizontal", 0),
    ("ratatui_core::layout::Layout::new", 1),
];

/// The length of the sequence an immutable local holds, when the code that made it shows it:
/// the areas `Layout::split` returns for an array of constraints.
fn known_len<'tcx>(tcx: TyCtxt<'tcx>, typeck: &TypeckResults<'tcx>, place: &Place) -> Option<i128> {
    if !place.fields.is_empty() {
        return None;
    }
    let split = immutable_let_init(tcx, place.local)?;
    let ExprKind::MethodCall(_, mut layout, _, _) = split.kind else {
        return None;
    };
    if !calls(tcx, typeck, split, LAYOUT_SPLITS) {
        return None;
    }
    // The last `constraints` the builder chain sets, or those it starts from.
    let constraints = loop {
        match layout.kind {
            ExprKind::MethodCall(segment, _, [constraints], _)
                if segment.ident.as_str() == "constraints" =>
            {
                break constraints;
            }
            ExprKind::MethodCall(_, receiver, _, _) => layout = receiver,
            ExprKind::Call(constructor, args) => {
                let &(_, at) = paths::lookup(
                    tcx,
                    callee(typeck, constructor)?,
                    LAYOUT_CONSTRUCTORS,
                    |(path, _)| path,
                )?;
                break args.get(at)?;
            }
            ExprKind::Path(QPath::Resolved(None, path)) => {
                let Res::Local(local) = path.res else {
                    return None;
                };
                layout = immutable_let_init(tcx, local)?;
            }
            _ => return None,
        }
    };
    match typeck.expr_ty(constraints).peel_refs().kind() {
        ty::Array(_, len) => Some(i128::from(len.try_to_target_usize(tcx)?)),
        _ => None,
    }
}

/// Minimum length of an immutable slice binding produced by an inclusive subslice (`get(..=i)`,
/// `get_mut(..=i)`, `get(a..=b)`, `get_mut(a..=b)`), directly or through `and_then` / `ok_or*` / `?`.
fn known_min_len<'tcx>(
    tcx: TyCtxt<'tcx>,
    typeck: &TypeckResults<'tcx>,
    place: &Place,
    models: &ActiveModels,
) -> Option<i128> {
    if !place.fields.is_empty() {
        return None;
    }
    let Node::Pat(binding) = tcx.hir_node(place.local) else {
        return None;
    };
    let PatKind::Binding(BindingMode(ByRef::No, Mutability::Not), _, _, None) = binding.kind else {
        return None;
    };
    if !matches!(typeck.pat_ty(binding).peel_refs().kind(), ty::Slice(_)) {
        return None;
    }
    let init = if let Some(init) = immutable_let_init(tcx, place.local) {
        init
    } else {
        let Node::Pat(outer) = tcx.parent_hir_node(binding.hir_id) else {
            return None;
        };
        if !is_variant_pattern(tcx, typeck, outer, LangItem::OptionSome) {
            return None;
        }
        pattern_init(tcx, outer.hir_id)?
    };
    non_empty_subslice(tcx, typeck, init, models).then_some(1)
}

fn non_empty_subslice<'tcx>(
    tcx: TyCtxt<'tcx>,
    typeck: &TypeckResults<'tcx>,
    expr: &'tcx Expr<'tcx>,
    models: &ActiveModels,
) -> bool {
    match expr.kind {
        ExprKind::DropTemps(inner) => non_empty_subslice(tcx, typeck, inner, models),
        ExprKind::Block(block, _) => block
            .expr
            .is_some_and(|tail| non_empty_subslice(tcx, typeck, tail, models)),
        ExprKind::Match(scrutinee, _, MatchSource::TryDesugar(_)) => {
            matches!(scrutinee.kind, ExprKind::Call(_, [inner]) if non_empty_subslice(tcx, typeck, inner, models))
        }
        ExprKind::MethodCall(_, receiver, args, _) => {
            if let [index] = args
                && calls(
                    tcx,
                    typeck,
                    expr,
                    &["core::slice::get", "core::slice::get_mut"],
                )
            {
                return matches!(
                    range(tcx, typeck, index),
                    Some(Range::ToInclusive(_) | Range::BetweenInclusive(..))
                );
            }
            if let [
                Expr {
                    kind: ExprKind::Closure(closure),
                    ..
                },
            ] = args
                && calls(tcx, typeck, expr, &["core::option::Option::and_then"])
            {
                return non_empty_subslice(tcx, typeck, tcx.hir_body(closure.body).value, models);
            }
            if typeck
                .type_dependent_def_id(expr.hir_id)
                .is_some_and(|def_id| is_ok_or(tcx, def_id, models))
                || calls(
                    tcx,
                    typeck,
                    expr,
                    &[
                        "core::option::Option::filter",
                        "core::option::Option::inspect",
                    ],
                )
            {
                return non_empty_subslice(tcx, typeck, receiver, models);
            }
            false
        }
        _ => false,
    }
}

/// The checks that hold where `site` runs, with what each shows and whether the site is in a
/// closure the check is outside of.
fn facts_around<'tcx>(
    tcx: TyCtxt<'tcx>,
    typeck: &TypeckResults<'tcx>,
    site: &'tcx Expr<'tcx>,
    models: &ActiveModels,
) -> Vec<(&'tcx Expr<'tcx>, Fact, bool)> {
    let mut facts = Vec::new();
    // Conditions known to hold (`true`) or to fail (`false`) where the site runs.
    let mut conditions = Vec::new();
    let mut in_closure = false;
    let mut child = site.hir_id;
    for (id, node) in tcx.hir_parent_iter(site.hir_id) {
        let below = std::mem::replace(&mut child, id);
        match node {
            Node::Expr(Expr {
                kind: ExprKind::Closure(..),
                ..
            }) => in_closure = true,
            Node::Item(_) | Node::ImplItem(_) | Node::TraitItem(_) => break,
            Node::Expr(Expr {
                kind: ExprKind::Binary(op, left, right),
                ..
            }) if right.hir_id == below && matches!(op.node, BinOpKind::And | BinOpKind::Or) => {
                conditions.push((*left, op.node == BinOpKind::And, in_closure));
            }
            Node::Expr(Expr {
                kind: ExprKind::If(condition, then, otherwise),
                ..
            }) => {
                let in_then = then.hir_id == below;
                if in_then || otherwise.is_some_and(|otherwise| otherwise.hir_id == below) {
                    conditions.push((*condition, in_then, in_closure));
                }
            }
            Node::Arm(arm) => {
                if let Some(guard) = arm.guard
                    && arm.body.hir_id == below
                {
                    conditions.push((guard, true, in_closure));
                }
                if let Node::Expr(Expr {
                    kind: ExprKind::Match(scrutinee, _, MatchSource::Normal),
                    ..
                }) = tcx.parent_hir_node(id)
                {
                    for fact in arm_facts(tcx, typeck, scrutinee, arm.pat, models) {
                        facts.push((*scrutinee, fact, in_closure));
                    }
                }
            }
            Node::Block(block) => {
                // Code after an `if` whose `then` branch leaves runs only when its condition
                // failed, and code after `let ... else { diverge }` or `v.push(..)` carries
                // what that statement established.
                let earlier = block
                    .stmts
                    .iter()
                    .take_while(|statement| statement.hir_id != below);
                for statement in earlier {
                    collect_stmt_facts(
                        tcx,
                        typeck,
                        statement,
                        in_closure,
                        &mut facts,
                        &mut conditions,
                        models,
                    );
                }
            }
            _ => {}
        }
    }
    for (condition, holds, in_closure) in conditions {
        let mut shown = Vec::new();
        let sense = if holds {
            ConditionSense::Holds
        } else {
            ConditionSense::Fails
        };
        checks(tcx, typeck, condition, sense, 0, &mut shown, models);
        facts.extend(
            shown
                .into_iter()
                .map(|(check, fact)| (check, fact, in_closure)),
        );
    }
    facts
}

fn collect_stmt_facts<'tcx>(
    tcx: TyCtxt<'tcx>,
    typeck: &TypeckResults<'tcx>,
    statement: &'tcx rustc_hir::Stmt<'tcx>,
    in_closure: bool,
    facts: &mut Vec<(&'tcx Expr<'tcx>, Fact, bool)>,
    conditions: &mut Vec<(&'tcx Expr<'tcx>, bool, bool)>,
    models: &ActiveModels,
) {
    if let StmtKind::Let(local) = statement.kind
        && let Some(init) = local.init
        && local.els.is_some()
    {
        for fact in arm_facts(tcx, typeck, init, local.pat, models) {
            facts.push((init, fact, in_closure));
        }
    }
    let expr = match statement.kind {
        StmtKind::Let(local) => local.init,
        StmtKind::Expr(expr) | StmtKind::Semi(expr) => Some(expr),
        StmtKind::Item(_) => None,
    };
    let Some(stmt_expr) = expr else {
        return;
    };
    if let Some(place) = push_place(tcx, typeck, stmt_expr) {
        facts.push((
            stmt_expr,
            Fact::AtMostLen(Term::constant(1), place),
            in_closure,
        ));
    }
    match stmt_expr.kind {
        ExprKind::If(condition, then, None) if leaves(typeck, then) => {
            conditions.push((condition, false, in_closure));
        }
        ExprKind::If(condition, then, None) => {
            for place in pushed_in_then(tcx, typeck, then) {
                let mut negated_facts = Vec::new();
                checks(
                    tcx,
                    typeck,
                    condition,
                    ConditionSense::Fails,
                    0,
                    &mut negated_facts,
                    models,
                );
                if negated_facts.iter().any(|(_, fact)| {
                    matches!(
                        fact,
                        Fact::AtMostLen(term, of)
                            if *of == place && term.base == Base::Zero && term.offset >= 1
                    )
                }) {
                    facts.push((
                        stmt_expr,
                        Fact::AtMostLen(Term::constant(1), place),
                        in_closure,
                    ));
                }
            }
        }
        // Code after a `match` on a byte goes on only from its ASCII arms.
        ExprKind::Match(scrutinee, arms, MatchSource::Normal)
            if arms.iter().any(|arm| ascii_pattern(arm.pat))
                && arms
                    .iter()
                    .all(|arm| ascii_pattern(arm.pat) || leaves(typeck, arm.body)) =>
        {
            for fact in byte_read(tcx, typeck, scrutinee, models) {
                facts.push((scrutinee, fact, in_closure));
            }
        }
        _ => {}
    }
}

/// What an arm of a `match` on `scrutinee` shows: the least length for an arm on `len()`,
/// that an element exists for `Some` of `first()` or `get(i)`, that a byte is ASCII for an
/// arm of ASCII byte literals on `bytes[i]`.
fn arm_facts<'tcx>(
    tcx: TyCtxt<'tcx>,
    typeck: &TypeckResults<'tcx>,
    scrutinee: &'tcx Expr<'tcx>,
    pat: &Pat<'_>,
    models: &ActiveModels,
) -> Vec<Fact> {
    if let Some(place) = length_of(tcx, typeck, scrutinee, models) {
        return least_matched(pat)
            .map(|least| Fact::AtMostLen(Term::constant(least), place))
            .into_iter()
            .collect();
    }
    if is_variant_pattern(tcx, typeck, pat, LangItem::OptionSome) {
        return some_of(tcx, typeck, scrutinee, models)
            .into_iter()
            .collect();
    }
    if is_variant_pattern(tcx, typeck, pat, LangItem::ResultOk) {
        return Place::of(viewed(tcx, typeck, scrutinee, CHECK_VIEWS))
            .map(Fact::Holds)
            .into_iter()
            .collect();
    }
    if ascii_pattern(pat) {
        return byte_read(tcx, typeck, scrutinee, models);
    }
    Vec::new()
}

/// A pattern of ASCII byte literals, or of alternatives of them.
fn ascii_pattern(pat: &Pat<'_>) -> bool {
    match pat.kind {
        PatKind::Expr(expr) => matches!(
            expr.kind,
            PatExprKind::Lit { lit, negated: false } if ascii_literal(&lit.node)
        ),
        PatKind::Or(alternatives) => alternatives
            .iter()
            .all(|alternative| ascii_pattern(alternative)),
        _ => false,
    }
}

fn ascii_literal(lit: &LitKind) -> bool {
    match *lit {
        LitKind::Byte(byte) => byte.is_ascii(),
        LitKind::Int(value, _) => value.get() < 128,
        _ => false,
    }
}

/// What reading `bytes[i]` and finding an ASCII byte shows: `i` is below the length, and the
/// byte there is ASCII.
fn byte_read<'tcx>(
    tcx: TyCtxt<'tcx>,
    typeck: &TypeckResults<'tcx>,
    read: &'tcx Expr<'tcx>,
    models: &ActiveModels,
) -> Vec<Fact> {
    let read = match read.kind {
        ExprKind::Path(QPath::Resolved(None, path)) => match path.res {
            Res::Local(local) => immutable_let_init(tcx, local).unwrap_or(read),
            _ => read,
        },
        _ => read,
    };
    let ExprKind::Index(base, index, _) = read.kind else {
        return Vec::new();
    };
    if !matches!(typeck.expr_ty(read).kind(), ty::Uint(ty::UintTy::U8)) {
        return Vec::new();
    }
    let (Some(place), Some(at)) = (
        seen(tcx, typeck, base),
        term_of(tcx, typeck, index, 0, models),
    ) else {
        return Vec::new();
    };
    vec![
        Fact::AtMostLen(at.clone().plus(1), place.clone()),
        Fact::AsciiAt(at, place),
    ]
}

/// The least length a `match` arm on `len()` accepts: a literal, a range from a literal, or
/// the least of the alternatives.
fn least_matched(pat: &Pat<'_>) -> Option<i128> {
    let literal = |expr: &rustc_hir::PatExpr<'_>| match expr.kind {
        PatExprKind::Lit {
            lit,
            negated: false,
        } => match lit.node {
            LitKind::Int(value, _) => i128::try_from(value.get()).ok(),
            _ => None,
        },
        _ => None,
    };
    match pat.kind {
        PatKind::Expr(expr) => literal(expr),
        PatKind::Range(Some(start), _, _) => literal(start),
        PatKind::Or(alternatives) => alternatives
            .iter()
            .map(|alternative| least_matched(alternative))
            .collect::<Option<Vec<_>>>()?
            .into_iter()
            .min(),
        PatKind::Binding(_, _, _, Some(inner)) => least_matched(inner),
        _ => None,
    }
}

const PUSHES: &[&str] = &[
    "alloc::vec::Vec::push",
    "alloc::collections::VecDeque::push_back",
    "alloc::collections::VecDeque::push_front",
];

fn push_place<'tcx>(
    tcx: TyCtxt<'tcx>,
    typeck: &TypeckResults<'tcx>,
    expr: &'tcx Expr<'tcx>,
) -> Option<Place> {
    let ExprKind::MethodCall(_, receiver, [_], _) = expr.kind else {
        return None;
    };
    calls(tcx, typeck, expr, PUSHES).then(|| Place::of(receiver))?
}

/// Places unconditionally pushed to in a `then` block and not mutated afterwards in that block.
fn pushed_in_then<'tcx>(
    tcx: TyCtxt<'tcx>,
    typeck: &TypeckResults<'tcx>,
    then: &'tcx Expr<'tcx>,
) -> Vec<Place> {
    let ExprKind::Block(block, _) = then.kind else {
        return Vec::new();
    };
    let mut places = Vec::new();
    for statement in block.stmts {
        let (StmtKind::Expr(expr) | StmtKind::Semi(expr)) = statement.kind else {
            continue;
        };
        if let Some(place) = push_place(tcx, typeck, expr)
            && unchanged_in(tcx, typeck, &place, (expr.span.hi(), block.span.hi()))
        {
            places.push(place);
        }
    }
    if let Some(tail) = block.expr
        && let Some(place) = push_place(tcx, typeck, tail)
    {
        places.push(place);
    }
    places
}

/// The `then` branch never falls through: it returns, breaks, continues or panics.
fn leaves(typeck: &TypeckResults<'_>, then: &Expr<'_>) -> bool {
    typeck.expr_ty(then).is_never()
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum ConditionSense {
    Holds,
    Fails,
}

impl ConditionSense {
    fn flipped(self) -> Self {
        match self {
            Self::Holds => Self::Fails,
            Self::Fails => Self::Holds,
        }
    }
}

/// What `condition` shows when it holds or fails, added to `facts` with the expression that shows
/// it.
fn checks<'tcx>(
    tcx: TyCtxt<'tcx>,
    typeck: &TypeckResults<'tcx>,
    condition: &'tcx Expr<'tcx>,
    sense: ConditionSense,
    hops: usize,
    facts: &mut Vec<(&'tcx Expr<'tcx>, Fact)>,
    models: &ActiveModels,
) {
    let holds = sense == ConditionSense::Holds;
    match condition.kind {
        ExprKind::DropTemps(inner) => checks(tcx, typeck, inner, sense, hops, facts, models),
        ExprKind::Unary(UnOp::Not, inner) => {
            checks(tcx, typeck, inner, sense.flipped(), hops, facts, models);
        }
        ExprKind::Binary(op, left, right)
            if op.node == (if holds { BinOpKind::And } else { BinOpKind::Or }) =>
        {
            checks(tcx, typeck, left, sense, hops, facts, models);
            checks(tcx, typeck, right, sense, hops, facts, models);
        }
        ExprKind::Binary(op, left, right) => {
            let op = if holds {
                Some(op.node)
            } else {
                negated(op.node)
            };
            if let Some(op) = op {
                for fact in compared(tcx, typeck, op, left, right, models) {
                    facts.push((condition, fact));
                }
            }
        }
        ExprKind::MethodCall(_, receiver, args, _) => {
            if let Some(fact) = asked(tcx, typeck, condition, receiver, holds, models) {
                facts.push((condition, fact));
            }
            if holds {
                for fact in affixed(tcx, typeck, condition, receiver, args) {
                    facts.push((condition, fact));
                }
            }
        }
        // `matches!(bytes[i], b'-' | b'+')`.
        ExprKind::Match(scrutinee, arms, MatchSource::Normal)
            if holds
                && arms.iter().any(|arm| ascii_pattern(arm.pat))
                && arms.iter().all(|arm| {
                    ascii_pattern(arm.pat)
                        || matches!(arm.body.kind, ExprKind::Lit(lit) if lit.node == LitKind::Bool(false))
                }) =>
        {
            for fact in byte_read(tcx, typeck, scrutinee, models) {
                facts.push((scrutinee, fact));
            }
        }
        ExprKind::Let(let_expr)
            if holds && is_variant_pattern(tcx, typeck, let_expr.pat, LangItem::OptionSome) => {
            if let Some(fact) = some_of(tcx, typeck, let_expr.init, models) {
                facts.push((condition, fact));
            }
        }
        ExprKind::Path(QPath::Resolved(None, path)) if hops == 0 => {
            if let Res::Local(local) = path.res
                && let Some(init) = immutable_let_init(tcx, local)
            {
                checks(tcx, typeck, init, sense, hops + 1, facts, models);
            }
        }
        _ => {}
    }
}

/// What `left op right` shows: a bound on a length, or that an element exists.
fn compared<'tcx>(
    tcx: TyCtxt<'tcx>,
    typeck: &TypeckResults<'tcx>,
    op: BinOpKind,
    left: &'tcx Expr<'tcx>,
    right: &'tcx Expr<'tcx>,
    models: &ActiveModels,
) -> Vec<Fact> {
    if op == BinOpKind::Eq
        && let Some(fact) = element_check(tcx, typeck, left, right, models)
            .or_else(|| element_check(tcx, typeck, right, left, models))
    {
        return vec![fact];
    }
    if op == BinOpKind::Eq {
        let literal =
            |expr: &Expr<'_>| matches!(expr.kind, ExprKind::Lit(lit) if ascii_literal(&lit.node));
        let read = if literal(right) {
            byte_read(tcx, typeck, left, models)
        } else if literal(left) {
            byte_read(tcx, typeck, right, models)
        } else {
            Vec::new()
        };
        if !read.is_empty() {
            return read;
        }
    }
    let (Some(left), Some(right)) = (
        term_of(tcx, typeck, left, 0, models),
        term_of(tcx, typeck, right, 0, models),
    ) else {
        return Vec::new();
    };
    // As `small + 1 <= big` or `small <= big`.
    let pairs = match op {
        BinOpKind::Lt => vec![(left.plus(1), right)],
        BinOpKind::Le => vec![(left, right)],
        BinOpKind::Gt => vec![(right.plus(1), left)],
        BinOpKind::Ge => vec![(right, left)],
        BinOpKind::Eq => vec![(left.clone(), right.clone()), (right, left)],
        // `len() != 0`.
        BinOpKind::Ne if left.offset == right.offset => {
            vec![(right.clone().plus(1), left.clone()), (left.plus(1), right)]
        }
        _ => Vec::new(),
    };
    pairs
        .into_iter()
        .filter_map(|(small, big)| match big.base {
            Base::Len(place)
                if !matches!(small.base, Base::Len(_))
                    && (op != BinOpKind::Ne || small.base == Base::Zero) =>
            {
                Some(Fact::AtMostLen(small.plus(-big.offset), place))
            }
            _ => None,
        })
        .collect()
}

/// What `receiver.is_some()`, `is_none()`, `is_ok()`, `is_err()` or `is_empty()` shows when
/// it is `holds`.
fn asked<'tcx>(
    tcx: TyCtxt<'tcx>,
    typeck: &TypeckResults<'tcx>,
    call: &Expr<'_>,
    receiver: &'tcx Expr<'tcx>,
    holds: bool,
    models: &ActiveModels,
) -> Option<Fact> {
    let is = |paths: &[&str]| calls(tcx, typeck, call, paths);
    if holds
        && is(&[
            "core::option::Option::is_some",
            "core::option::Option::is_some_and",
        ])
        || !holds
            && is(&[
                "core::option::Option::is_none",
                "core::option::Option::is_none_or",
            ])
    {
        some_of(tcx, typeck, receiver, models)
    } else if holds
        && is(&[
            "core::result::Result::is_ok",
            "core::result::Result::is_ok_and",
        ])
        || !holds && is(&["core::result::Result::is_err"])
    {
        Some(Fact::Holds(Place::of(viewed(
            tcx,
            typeck,
            receiver,
            CHECK_VIEWS,
        ))?))
    } else if !holds && is(IS_EMPTY) {
        Some(Fact::AtMostLen(
            Term::constant(1),
            seen(tcx, typeck, receiver)?,
        ))
    } else {
        None
    }
}

/// What `text.starts_with(p)` or `text.ends_with(p)` shows when it holds, for an ASCII
/// literal `p` of `n` bytes: the text has at least `n` bytes, and the byte next to the cut
/// after the prefix or before the suffix is ASCII.
fn affixed<'tcx>(
    tcx: TyCtxt<'tcx>,
    typeck: &TypeckResults<'tcx>,
    call: &Expr<'_>,
    receiver: &'tcx Expr<'tcx>,
    args: &[Expr<'_>],
) -> Vec<Fact> {
    let starts = calls(tcx, typeck, call, &["core::str::starts_with"]);
    if !starts && !calls(tcx, typeck, call, &["core::str::ends_with"]) {
        return Vec::new();
    }
    let Some(affix) = (match args {
        [affix] => ascii_text_len(affix).and_then(|len| i128::try_from(len).ok()),
        _ => None,
    }) else {
        return Vec::new();
    };
    let Some(place) = seen(tcx, typeck, receiver) else {
        return Vec::new();
    };
    let byte = if starts {
        Term::constant(affix - 1)
    } else {
        Term {
            base: Base::Len(place.clone()),
            offset: -affix,
        }
    };
    vec![
        Fact::AtMostLen(Term::constant(affix), place.clone()),
        Fact::AsciiAt(byte, place),
    ]
}

/// What `option` being `Some` shows: that an element exists, or that the place holds a value.
fn some_of<'tcx>(
    tcx: TyCtxt<'tcx>,
    typeck: &TypeckResults<'tcx>,
    option: &'tcx Expr<'tcx>,
    models: &ActiveModels,
) -> Option<Fact> {
    element_of(tcx, typeck, option, models).or_else(|| {
        Some(Fact::Holds(Place::of(viewed(
            tcx,
            typeck,
            option,
            CHECK_VIEWS,
        ))?))
    })
}

/// The comparison that holds when `op` does not.
fn negated(op: BinOpKind) -> Option<BinOpKind> {
    Some(match op {
        BinOpKind::Lt => BinOpKind::Ge,
        BinOpKind::Le => BinOpKind::Gt,
        BinOpKind::Gt => BinOpKind::Le,
        BinOpKind::Ge => BinOpKind::Lt,
        BinOpKind::Eq => BinOpKind::Ne,
        BinOpKind::Ne => BinOpKind::Eq,
        _ => return None,
    })
}

/// `v.first() == Some(..)`: the element exists.
fn element_check<'tcx>(
    tcx: TyCtxt<'tcx>,
    typeck: &TypeckResults<'tcx>,
    element: &'tcx Expr<'tcx>,
    some: &Expr<'_>,
    models: &ActiveModels,
) -> Option<Fact> {
    is_some_call(tcx, typeck, some).then_some(())?;
    element_of(tcx, typeck, element, models)
}

/// `v.first()`, `v.last()` or `v.get(i)`, also through `map`, `filter` and the like: when it
/// is `Some`, `v` has at least `i + 1` elements.
fn element_of<'tcx>(
    tcx: TyCtxt<'tcx>,
    typeck: &TypeckResults<'tcx>,
    mut expr: &'tcx Expr<'tcx>,
    models: &ActiveModels,
) -> Option<Fact> {
    while let ExprKind::MethodCall(_, receiver, _, _) = expr.kind
        && calls(tcx, typeck, expr, SOME_ONLY_IF_SOME)
    {
        expr = receiver;
    }
    let ExprKind::MethodCall(_, receiver, args, _) = expr.kind else {
        return None;
    };
    let place = seen(tcx, typeck, receiver)?;
    if calls(tcx, typeck, expr, ENDS) {
        return Some(Fact::AtMostLen(Term::constant(1), place));
    }
    if let [at] = args
        && calls(
            tcx,
            typeck,
            expr,
            &["core::slice::get", "alloc::collections::VecDeque::get"],
        )
    {
        return Some(Fact::AtMostLen(
            term_of(tcx, typeck, at, 0, models)?.plus(1),
            place,
        ));
    }
    None
}

/// `local` is the index of a `for` loop over `0..place.len()`, `0..=place.len() - 1` or
/// `place.iter().enumerate()`, `need` follows from that, and the loop leaves `place` alone.
fn loop_proves<'tcx>(
    tcx: TyCtxt<'tcx>,
    typeck: &TypeckResults<'tcx>,
    local: HirId,
    place: &Place,
    need: &Term,
    models: &ActiveModels,
) -> bool {
    let Some(ForLoop {
        iterable,
        looped,
        first_of_pair,
    }) = for_loop(tcx, local)
    else {
        return false;
    };
    let index = Term {
        base: need.base.clone(),
        offset: 0,
    };
    let bound = if first_of_pair {
        enumerated(tcx, typeck, iterable)
            .filter(|of| of == place)
            .map(|_| index.plus(1))
    } else {
        range_end(tcx, typeck, iterable, place, models).map(|end| index.plus(end))
    };
    bound.is_some_and(|bound| bound.covers(need))
        && unchanged_in(tcx, typeck, place, (iterable.span.hi(), looped.span.hi()))
}

/// The `for` loop whose pattern binds `local` by value and immutably.
pub struct ForLoop<'tcx> {
    /// What the loop head iterates over.
    pub iterable: &'tcx Expr<'tcx>,
    /// The desugared loop.
    pub looped: &'tcx Expr<'tcx>,
    /// `local` is the first of a pair, as `enumerate` gives.
    pub first_of_pair: bool,
}

pub fn for_loop(tcx: TyCtxt<'_>, local: HirId) -> Option<ForLoop<'_>> {
    let Node::Pat(binding) = tcx.hir_node(local) else {
        return None;
    };
    let PatKind::Binding(BindingMode(ByRef::No, Mutability::Not), _, _, None) = binding.kind else {
        return None;
    };
    // The pattern of `Some(..)` that the loop's `next()` is matched against, and whether the
    // binding is the first of a pair, as `enumerate` gives.
    let mut first_of_pair = false;
    let mut pattern = binding.hir_id;
    let arm = loop {
        match tcx.parent_hir_node(pattern) {
            Node::Pat(outer) => {
                if let PatKind::Tuple([first, _], _) = outer.kind {
                    first_of_pair = first.hir_id == pattern;
                }
                pattern = outer.hir_id;
            }
            Node::PatField(field) => pattern = field.hir_id,
            Node::Arm(arm) => break arm,
            _ => return None,
        }
    };
    let Node::Expr(Expr {
        kind: ExprKind::Match(_, _, MatchSource::ForLoopDesugar),
        ..
    }) = tcx.parent_hir_node(arm.hir_id)
    else {
        return None;
    };
    let mut ancestors = tcx.hir_parent_iter(arm.hir_id);
    let looped = ancestors.find_map(|(_, node)| match node {
        Node::Expr(
            looped @ Expr {
                kind: ExprKind::Loop(_, _, LoopSource::ForLoop, _),
                ..
            },
        ) => Some(looped),
        _ => None,
    })?;
    let iterable = ancestors.find_map(|(_, node)| match node {
        Node::Expr(Expr {
            kind: ExprKind::Match(scrutinee, _, MatchSource::ForLoopDesugar),
            ..
        }) => match scrutinee.kind {
            ExprKind::Call(_, [iterable]) => Some(iterable),
            _ => None,
        },
        _ => None,
    })?;
    Some(ForLoop {
        iterable,
        looped,
        first_of_pair,
    })
}

/// For `a..place.len() + k`, `1 - k`: the index plus it is at most the length. Also for
/// `..=`, and through `rev()` and `step_by(..)`.
fn range_end<'tcx>(
    tcx: TyCtxt<'tcx>,
    typeck: &TypeckResults<'tcx>,
    mut iterable: &'tcx Expr<'tcx>,
    place: &Place,
    models: &ActiveModels,
) -> Option<i128> {
    while let ExprKind::MethodCall(segment, receiver, _, _) = iterable.kind
        && matches!(segment.ident.as_str(), "rev" | "step_by")
    {
        iterable = receiver;
    }
    let (end, inclusive) = match iterable.kind {
        ExprKind::Struct(_, fields, _) => {
            let ty::Adt(range, _) = typeck.expr_ty(iterable).kind() else {
                return None;
            };
            if !tcx.is_lang_item(range.did(), LangItem::Range) {
                return None;
            }
            let end = fields.iter().find(|field| field.ident.name == sym::end)?;
            (end.expr, false)
        }
        ExprKind::Call(range, [_, end]) => {
            if !tcx.is_lang_item(callee(typeck, range)?, LangItem::RangeInclusiveNew) {
                return None;
            }
            (end, true)
        }
        _ => return None,
    };
    let end = term_of(tcx, typeck, end, 0, models)?;
    let Base::Len(of) = &end.base else {
        return None;
    };
    (of == place).then_some(i128::from(!inclusive) - end.offset)
}

/// The place `place.iter().enumerate()` (or `iter_mut`) counts.
fn enumerated<'tcx>(
    tcx: TyCtxt<'tcx>,
    typeck: &TypeckResults<'tcx>,
    iterable: &'tcx Expr<'tcx>,
) -> Option<Place> {
    let ExprKind::MethodCall(segment, iter, [], _) = iterable.kind else {
        return None;
    };
    if segment.ident.as_str() != "enumerate" {
        return None;
    }
    let ExprKind::MethodCall(_, sequence, [], _) = iter.kind else {
        return None;
    };
    let def_id = typeck.type_dependent_def_id(iter.hir_id)?;
    paths::lookup(tcx, def_id, ITERS, |path| path)?;
    seen(tcx, typeck, sequence)
}

const IS_EMPTY: &[&str] = &[
    "core::slice::is_empty",
    "alloc::vec::Vec::is_empty",
    "core::str::is_empty",
    "alloc::string::String::is_empty",
];
