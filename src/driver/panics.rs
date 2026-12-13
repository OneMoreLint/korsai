use rustc_ast::LitKind;
use rustc_ast::attr::data_structures::CfgEntry;
use rustc_attr_ir::{Attribute, AttributeKind, LangItem};
use rustc_hir::def::{DefKind, Res};
use rustc_hir::def_id::{DefId, LocalDefId};
use rustc_hir::intravisit::{self, Visitor};
use rustc_hir::{
    BinOpKind, BindingMode, BorrowKind, ByRef, ConstContext, Expr, ExprKind, HirId, MatchSource,
    Mutability, Node, PatKind, QPath, UnOp,
};
use rustc_middle::hir::nested_filter;
use rustc_middle::ty::{self, GenericArgs, Instance, Ty, TyCtxt, TypeVisitableExt, TypeckResults};
use rustc_span::{BytePos, ExpnKind, MacroKind, Span, Symbol, sym};

use korsai::wire::WirePanicKind;

use super::paths;

/// Library functions that panic on some input, by the path users import them by, and the
/// arguments with which they cannot panic.
const PANIC_CALLS: &[(&str, WirePanicKind, Spared)] = &[
    (
        "core::option::Option::unwrap",
        WirePanicKind::Unwrap,
        Spared::Never,
    ),
    (
        "core::option::Option::expect",
        WirePanicKind::Unwrap,
        Spared::Never,
    ),
    (
        "core::result::Result::unwrap",
        WirePanicKind::Unwrap,
        Spared::Never,
    ),
    (
        "core::result::Result::expect",
        WirePanicKind::Unwrap,
        Spared::Never,
    ),
    (
        "core::result::Result::unwrap_err",
        WirePanicKind::Unwrap,
        Spared::Never,
    ),
    (
        "core::result::Result::expect_err",
        WirePanicKind::Unwrap,
        Spared::Never,
    ),
    (
        "core::slice::split_at",
        WirePanicKind::Call,
        Spared::SearchedUpTo,
    ),
    (
        "core::slice::split_at_mut",
        WirePanicKind::Call,
        Spared::SearchedUpTo,
    ),
    (
        "core::slice::copy_from_slice",
        WirePanicKind::Call,
        Spared::SameLengthArray,
    ),
    (
        "core::slice::clone_from_slice",
        WirePanicKind::Call,
        Spared::SameLengthArray,
    ),
    ("core::slice::swap", WirePanicKind::Call, Spared::Never),
    (
        "core::slice::copy_within",
        WirePanicKind::Call,
        Spared::Never,
    ),
    (
        "core::slice::chunks",
        WirePanicKind::Call,
        Spared::NonZeroConstant,
    ),
    (
        "core::slice::chunks_exact",
        WirePanicKind::Call,
        Spared::NonZeroConstant,
    ),
    (
        "core::slice::windows",
        WirePanicKind::Call,
        Spared::NonZeroConstant,
    ),
    (
        "core::slice::rotate_left",
        WirePanicKind::Call,
        Spared::Never,
    ),
    (
        "core::slice::rotate_right",
        WirePanicKind::Call,
        Spared::Never,
    ),
    ("core::str::split_at", WirePanicKind::Call, Spared::Never),
    (
        "core::str::split_at_mut",
        WirePanicKind::Call,
        Spared::Never,
    ),
    (
        "core::iter::Iterator::step_by",
        WirePanicKind::Call,
        Spared::NonZeroConstant,
    ),
    (
        "core::cell::RefCell::borrow",
        WirePanicKind::Call,
        Spared::Never,
    ),
    (
        "core::cell::RefCell::borrow_mut",
        WirePanicKind::Call,
        Spared::Never,
    ),
    (
        "core::time::Duration::from_secs_f32",
        WirePanicKind::Call,
        Spared::Never,
    ),
    (
        "core::time::Duration::from_secs_f64",
        WirePanicKind::Call,
        Spared::Never,
    ),
    (
        "alloc::vec::Vec::remove",
        WirePanicKind::Call,
        Spared::SearchedBelow,
    ),
    (
        "alloc::vec::Vec::insert",
        WirePanicKind::Call,
        Spared::SearchedUpTo,
    ),
    (
        "alloc::vec::Vec::swap_remove",
        WirePanicKind::Call,
        Spared::SearchedBelow,
    ),
    (
        "alloc::vec::Vec::split_off",
        WirePanicKind::Call,
        Spared::SearchedUpTo,
    ),
    (
        "alloc::vec::Vec::drain",
        WirePanicKind::Call,
        Spared::FullRange,
    ),
    (
        "alloc::string::String::remove",
        WirePanicKind::Call,
        Spared::Never,
    ),
    (
        "alloc::string::String::insert",
        WirePanicKind::Call,
        Spared::Never,
    ),
    (
        "alloc::string::String::insert_str",
        WirePanicKind::Call,
        Spared::Never,
    ),
    (
        "alloc::string::String::split_off",
        WirePanicKind::Call,
        Spared::Never,
    ),
    (
        "alloc::string::String::truncate",
        WirePanicKind::Call,
        Spared::Never,
    ),
    (
        "alloc::string::String::drain",
        WirePanicKind::Call,
        Spared::FullRange,
    ),
    (
        "alloc::collections::VecDeque::insert",
        WirePanicKind::Call,
        Spared::SearchedUpTo,
    ),
    (
        "alloc::collections::VecDeque::swap",
        WirePanicKind::Call,
        Spared::Never,
    ),
    (
        "alloc::collections::VecDeque::split_off",
        WirePanicKind::Call,
        Spared::SearchedUpTo,
    ),
];

#[derive(Clone, Copy, PartialEq, Eq)]
enum Spared {
    Never,
    /// Called with `..`.
    FullRange,
    /// Called with a constant that is not zero.
    NonZeroConstant,
    /// Called on an array with an array of the same length.
    SameLengthArray,
    /// Called with an index below the length that a search over the same receiver returned.
    SearchedBelow,
    /// Called with an index up to the length that a search over the same receiver returned.
    SearchedUpTo,
}

/// A call that panics on some input: a known panicking API, or the panic a macro such as
/// `panic!`, `unreachable!` or `assert_eq!` expands to. The label is the API's path, with the
/// outermost macro the user wrote when a macro expands to the call, or that macro alone.
pub fn panicking_call<'tcx>(
    tcx: TyCtxt<'tcx>,
    typeck: Option<&TypeckResults<'tcx>>,
    def_id: DefId,
    call: &'tcx Expr<'tcx>,
) -> Option<(WirePanicKind, String)> {
    let span = call.span;
    if is_panic_entry(tcx, def_id) {
        let macros = macros(span);
        let inner = macros.first().map_or("panic!", String::as_str);
        let kind = if macros.iter().any(|name| name.starts_with("assert")) {
            WirePanicKind::Assert
        } else {
            WirePanicKind::Macro
        };
        let label = match macros.last() {
            Some(outer) if outer != inner => format!("{inner} in {outer}"),
            _ => inner.to_owned(),
        };
        return Some((kind, label));
    }
    let &(path, kind, spared) = paths::lookup(tcx, def_id, PANIC_CALLS, |(path, ..)| path)?;
    let (receiver, first) = match call.kind {
        ExprKind::MethodCall(_, receiver, args, _) => (Some(receiver), args.first()),
        ExprKind::Call(_, args) => (args.first(), args.get(1)),
        _ => (None, None),
    };
    let type_of = |expr: &Expr<'_>| typeck.map(|typeck| typeck.expr_ty(expr));
    let harmless = match spared {
        Spared::Never => false,
        Spared::FullRange => first
            .and_then(type_of)
            .is_some_and(|ty| is_full_range(tcx, ty)),
        Spared::NonZeroConstant => first.is_some_and(|arg| is_non_zero_constant(typeck, arg)),
        Spared::SameLengthArray => {
            let length = |expr: Option<&Expr<'_>>| match expr.and_then(type_of)?.peel_refs().kind()
            {
                ty::Array(_, len) => len.try_to_target_usize(tcx),
                _ => None,
            };
            length(receiver).is_some_and(|len| length(first) == Some(len))
        }
        Spared::SearchedBelow | Spared::SearchedUpTo => {
            let needed = if spared == Spared::SearchedBelow {
                Bound::Below
            } else {
                Bound::UpTo
            };
            match (typeck, receiver, first) {
                (Some(typeck), Some(receiver), Some(index)) => {
                    searched_index(tcx, typeck, receiver, index, needed)
                }
                _ => false,
            }
        }
    };
    if harmless {
        return None;
    }
    let mut segments = path.rsplit("::");
    let name = segments.next().unwrap_or(path);
    let label = segments
        .next()
        .map_or_else(|| name.to_owned(), |owner| format!("{owner}::{name}"));
    match macros(span).last() {
        Some(written) => Some((kind, format!("{label} in {written}"))),
        None => Some((kind, label)),
    }
}

pub fn is_full_range(tcx: TyCtxt<'_>, ty: Ty<'_>) -> bool {
    matches!(ty.kind(), ty::Adt(adt, _) if tcx.is_lang_item(adt.did(), LangItem::RangeFull))
}

/// A literal other than zero, or a named constant.
fn is_non_zero_constant(typeck: Option<&TypeckResults<'_>>, arg: &Expr<'_>) -> bool {
    match &arg.kind {
        ExprKind::Lit(lit) => matches!(lit.node, LitKind::Int(value, _) if value.get() != 0),
        ExprKind::Path(qpath) => typeck.is_some_and(|typeck| {
            matches!(
                typeck.qpath_res(qpath, arg.hir_id),
                Res::Def(DefKind::Const | DefKind::AssocConst, _)
            )
        }),
        _ => false,
    }
}

/// Code evaluated while compiling (a `const` or `static` initializer, an inline `const { }`):
/// a panic there stops the build instead of the program.
pub fn in_const_context(tcx: TyCtxt<'_>, hir_id: HirId) -> bool {
    let owner = tcx.hir_enclosing_body_owner(hir_id);
    matches!(
        tcx.hir_body_const_context(owner),
        Some(ConstContext::Const { .. } | ConstContext::Static(_))
    )
}

/// The functions the panicking macros of `core` and `std` call.
fn is_panic_entry(tcx: TyCtxt<'_>, def_id: DefId) -> bool {
    let krate = tcx.crate_name(def_id.krate);
    if krate != sym::core && krate != sym::std {
        return false;
    }
    let name = tcx.item_name(def_id);
    if matches!(name.as_str(), "begin_panic" | "panic_any") {
        return true;
    }
    tcx.opt_parent(def_id).is_some_and(|parent| {
        matches!(tcx.def_kind(parent), DefKind::Mod)
            && tcx.item_name(parent).as_str() == "panicking"
    })
}

/// The function-like macros `span` comes from, innermost first; the last one is what the user
/// wrote. An edition variant (`panic_2021!`) goes by the name users write (`panic!`).
fn macros(span: Span) -> Vec<String> {
    let mut names: Vec<String> = span
        .macro_backtrace()
        .filter_map(|expn| {
            let ExpnKind::Macro(kind, name) = expn.kind else {
                return None;
            };
            let name = name.as_str();
            let name = name.rsplit("::").next().unwrap_or(name);
            let plain = name
                .strip_suffix("_2015")
                .or_else(|| name.strip_suffix("_2021"))
                .unwrap_or(name);
            Some(match kind {
                MacroKind::Bang => format!("{plain}!"),
                MacroKind::Attr => format!("#[{plain}]"),
                MacroKind::Derive => format!("#[derive({plain})]"),
            })
        })
        .collect();
    names.dedup();
    names
}

/// Indexing that can panic: into a slice, a `Vec`, a map or another type of outside code,
/// except a constant index into an array that is shorter than the array.
pub fn panicking_index<'tcx>(tcx: TyCtxt<'tcx>, base: Ty<'tcx>, index: &Expr<'_>) -> bool {
    let ty::Array(_, len) = base.peel_refs().kind() else {
        return true;
    };
    let ExprKind::Lit(lit) = index.kind else {
        return true;
    };
    let LitKind::Int(value, _) = lit.node else {
        return true;
    };
    len.try_to_target_usize(tcx)
        .is_none_or(|len| value.get() >= u128::from(len))
}

/// The workspace function a call of a trait method runs, when the type checker knows the
/// implementing type: the arguments are concrete, so the environment of the caller does not
/// matter.
pub fn resolved_impl<'tcx>(
    tcx: TyCtxt<'tcx>,
    def_id: DefId,
    args: GenericArgs<'tcx>,
) -> Option<DefId> {
    if tcx.trait_of_assoc(def_id).is_none() || !matches!(tcx.def_kind(def_id), DefKind::AssocFn) {
        return None;
    }
    if args.has_param() || args.has_infer() || args.references_error() {
        return None;
    }
    let typing_env = ty::TypingEnv::fully_monomorphized();
    let instance = Instance::try_resolve(tcx, typing_env, def_id, args).ok()??;
    let resolved = instance.def_id();
    (resolved != def_id).then_some(resolved)
}

/// A node under `#[cfg(debug_assertions)]`.
pub fn gated_on_debug(tcx: TyCtxt<'_>, hir_id: HirId) -> bool {
    tcx.hir_attrs(hir_id).iter().any(|attr| match attr {
        Attribute::Parsed(AttributeKind::CfgTrace(entries)) => {
            entries.iter().any(|(entry, _)| needs_debug(entry))
        }
        _ => false,
    })
}

/// An item, or a module around it, under `#[cfg(debug_assertions)]`.
pub fn item_gated_on_debug(tcx: TyCtxt<'_>, def_id: LocalDefId) -> bool {
    std::iter::successors(Some(def_id), |&local| tcx.opt_local_parent(local))
        .any(|local| gated_on_debug(tcx, tcx.local_def_id_to_hir_id(local)))
}

/// A `cfg` predicate that holds only with debug assertions on.
fn needs_debug(entry: &CfgEntry) -> bool {
    match entry {
        CfgEntry::All(entries, _) => entries.iter().any(needs_debug),
        CfgEntry::Any(entries, _) => !entries.is_empty() && entries.iter().all(needs_debug),
        CfgEntry::NameValue { name, value, .. } => {
            *name == sym::debug_assertions && value.is_none()
        }
        CfgEntry::Not(..) | CfgEntry::Bool(..) | CfgEntry::Version(..) => false,
    }
}

/// The condition of `if cfg!(debug_assertions)`, written by the user or by `debug_assert!`.
pub fn is_debug_condition(tcx: TyCtxt<'_>, cond: &Expr<'_>) -> bool {
    cond.span.macro_backtrace().any(|expn| match expn.kind {
        ExpnKind::Macro(MacroKind::Bang, name) if name.as_str().starts_with("debug_assert") => true,
        ExpnKind::Macro(MacroKind::Bang, name) if name == sym::cfg => tcx
            .sess
            .source_map()
            .span_to_snippet(expn.call_site)
            .is_ok_and(|text| {
                let text: String = text.chars().filter(|c| !c.is_whitespace()).collect();
                text == "cfg!(debug_assertions)"
            }),
        _ => false,
    })
}

/// How far an index that a search returned reaches into the searched receiver.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Bound {
    /// Below the length: a position the search found.
    Below,
    /// Up to the length: where a missing value would go.
    UpTo,
}

/// What a search over a receiver returns.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Found {
    Index(Bound),
    /// `Some` holds an index.
    Option(Bound),
    /// `Ok` and, where it holds one, `Err` hold an index.
    Result(Bound, Option<Bound>),
}

/// Library searches over a slice or a `VecDeque`, and what each returns.
const SEARCHES: &[(&str, Found)] = &[
    ("core::slice::partition_point", Found::Index(Bound::UpTo)),
    (
        "core::slice::binary_search",
        Found::Result(Bound::Below, Some(Bound::UpTo)),
    ),
    (
        "core::slice::binary_search_by",
        Found::Result(Bound::Below, Some(Bound::UpTo)),
    ),
    (
        "core::slice::binary_search_by_key",
        Found::Result(Bound::Below, Some(Bound::UpTo)),
    ),
    (
        "alloc::collections::VecDeque::partition_point",
        Found::Index(Bound::UpTo),
    ),
    (
        "alloc::collections::VecDeque::binary_search",
        Found::Result(Bound::Below, Some(Bound::UpTo)),
    ),
    (
        "alloc::collections::VecDeque::binary_search_by",
        Found::Result(Bound::Below, Some(Bound::UpTo)),
    ),
    (
        "alloc::collections::VecDeque::binary_search_by_key",
        Found::Result(Bound::Below, Some(Bound::UpTo)),
    ),
];

/// The iterators whose `position` counts the elements of the receiver in order.
const ITERS: &[&str] = &[
    "core::slice::iter",
    "core::slice::iter_mut",
    "alloc::collections::VecDeque::iter",
    "alloc::collections::VecDeque::iter_mut",
];

const LENS: &[&str] = &[
    "core::slice::len",
    "alloc::vec::Vec::len",
    "alloc::collections::VecDeque::len",
];

/// A local variable and the fields read from it, such as `self.items`.
#[derive(PartialEq, Eq)]
struct Place {
    local: HirId,
    fields: Vec<Symbol>,
}

impl Place {
    fn of(expr: &Expr<'_>) -> Option<Place> {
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
    fn overlaps(&self, other: &Place) -> bool {
        self.local == other.local && self.fields.iter().zip(&other.fields).all(|(a, b)| a == b)
    }
}

/// A search, the place it searched and what it returns.
struct Search<'tcx> {
    expr: &'tcx Expr<'tcx>,
    place: Place,
    found: Found,
}

/// `index` comes from a search over the same place as `receiver`, reaches no further than
/// `needed`, and no code between the search and the call can change the place.
///
/// The index is an immutable local bound by `let`, `if let`, `let else` or a `match` arm to
/// the search, to `Some`, `Ok` or `Err` of it, or to a local that holds the search; or the
/// expression `place.len() - place.len() % n`. A change through a function that reaches the
/// place by another path, such as a raw pointer or another reference to it, is not seen.
pub fn searched_index<'tcx>(
    tcx: TyCtxt<'tcx>,
    typeck: &TypeckResults<'tcx>,
    receiver: &'tcx Expr<'tcx>,
    index: &'tcx Expr<'tcx>,
    needed: Bound,
) -> bool {
    let Some(place) = Place::of(receiver) else {
        return false;
    };
    let Some(search) = search_of(tcx, typeck, index, 0) else {
        return false;
    };
    let Found::Index(bound) = search.found else {
        return false;
    };
    bound <= needed
        && search.place == place
        && same_loop(tcx, search.expr.hir_id, receiver.hir_id)
        && unchanged_between(tcx, typeck, &place, search.expr.span, receiver)
}

/// The search that `expr` evaluates to, following at most one more local.
fn search_of<'tcx>(
    tcx: TyCtxt<'tcx>,
    typeck: &TypeckResults<'tcx>,
    expr: &'tcx Expr<'tcx>,
    hops: usize,
) -> Option<Search<'tcx>> {
    match expr.kind {
        ExprKind::Path(QPath::Resolved(None, path)) if hops < 2 => {
            let Res::Local(local) = path.res else {
                return None;
            };
            binding_search(tcx, typeck, local, hops + 1)
        }
        ExprKind::Match(scrutinee, _, MatchSource::TryDesugar(_)) => {
            let ExprKind::Call(_, [inner]) = scrutinee.kind else {
                return None;
            };
            let mut search = search_of(tcx, typeck, inner, hops)?;
            search.found = match search.found {
                Found::Option(bound) | Found::Result(bound, _) => Found::Index(bound),
                Found::Index(_) => return None,
            };
            Some(search)
        }
        ExprKind::MethodCall(_, receiver, _, _) => {
            let def_id = typeck.type_dependent_def_id(expr.hir_id)?;
            if paths::lookup(
                tcx,
                def_id,
                &[
                    "core::option::Option::ok_or",
                    "core::option::Option::ok_or_else",
                ],
                |path| path,
            )
            .is_some()
            {
                let mut search = search_of(tcx, typeck, receiver, hops)?;
                let Found::Option(bound) = search.found else {
                    return None;
                };
                search.found = Found::Result(bound, None);
                return Some(search);
            }
            if paths::lookup(tcx, def_id, &["core::iter::Iterator::position"], |path| {
                path
            })
            .is_some()
            {
                let ExprKind::MethodCall(_, searched, _, _) = receiver.kind else {
                    return None;
                };
                let iter = typeck.type_dependent_def_id(receiver.hir_id)?;
                paths::lookup(tcx, iter, ITERS, |path| path)?;
                return Some(Search {
                    expr,
                    place: Place::of(searched)?,
                    found: Found::Option(Bound::Below),
                });
            }
            let &(_, found) = paths::lookup(tcx, def_id, SEARCHES, |(path, _)| path)?;
            Some(Search {
                expr,
                place: Place::of(receiver)?,
                found,
            })
        }
        ExprKind::Binary(op, whole, rest) if op.node == BinOpKind::Sub => {
            let ExprKind::Binary(rem, counted, _) = rest.kind else {
                return None;
            };
            let place = length_of(tcx, typeck, whole)?;
            (rem.node == BinOpKind::Rem && length_of(tcx, typeck, counted)? == place).then_some(
                Search {
                    expr,
                    place,
                    found: Found::Index(Bound::UpTo),
                },
            )
        }
        _ => None,
    }
}

/// The place of `place.len()`.
fn length_of<'tcx>(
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

/// The search an immutable local holds, after the `Some`, `Ok` or `Err` its pattern takes
/// apart.
fn binding_search<'tcx>(
    tcx: TyCtxt<'tcx>,
    typeck: &TypeckResults<'tcx>,
    local: HirId,
    hops: usize,
) -> Option<Search<'tcx>> {
    let Node::Pat(binding) = tcx.hir_node(local) else {
        return None;
    };
    let PatKind::Binding(BindingMode(ByRef::No, Mutability::Not), _, _, None) = binding.kind else {
        return None;
    };
    let mut pattern = binding;
    let mut variant = None;
    if let Node::Pat(outer) = tcx.parent_hir_node(binding.hir_id)
        && let PatKind::TupleStruct(qpath, [_], dots) = outer.kind
        && dots.as_opt_usize().is_none()
        && let Res::Def(DefKind::Ctor(..), ctor) = typeck.qpath_res(&qpath, outer.hir_id)
    {
        variant = Some(tcx.parent(ctor));
        pattern = outer;
    }
    let init = match tcx.parent_hir_node(pattern.hir_id) {
        Node::LetStmt(statement) => statement.init?,
        Node::Expr(Expr {
            kind: ExprKind::Let(let_expr),
            ..
        }) => let_expr.init,
        Node::Arm(_) => match tcx.parent_hir_node(tcx.parent_hir_id(pattern.hir_id)) {
            Node::Expr(Expr {
                kind: ExprKind::Match(scrutinee, _, MatchSource::Normal),
                ..
            }) => scrutinee,
            _ => return None,
        },
        _ => return None,
    };
    let mut search = search_of(tcx, typeck, init, hops)?;
    let is = |item: LangItem| variant.is_some_and(|variant| tcx.is_lang_item(variant, item));
    search.found = match search.found {
        found if variant.is_none() => found,
        Found::Option(bound) if is(LangItem::OptionSome) => Found::Index(bound),
        Found::Result(bound, _) if is(LangItem::ResultOk) => Found::Index(bound),
        Found::Result(_, Some(bound)) if is(LangItem::ResultErr) => Found::Index(bound),
        _ => return None,
    };
    Some(search)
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

fn same_loop(tcx: TyCtxt<'_>, search: HirId, call: HirId) -> bool {
    repeating_scope(tcx, search) == repeating_scope(tcx, call)
}

/// No code written between the end of `search` and the start of `call` uses `place`, or a
/// place that contains it or that it contains, other than through a shared borrow.
fn unchanged_between<'tcx>(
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

/// A shared borrow of `expr`: `&expr`, or a method that takes `&self`.
fn shared_use<'tcx>(tcx: TyCtxt<'tcx>, typeck: &TypeckResults<'tcx>, expr: &Expr<'_>) -> bool {
    match tcx.parent_hir_node(expr.hir_id) {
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
                    tcx.fn_sig(def_id)
                        .instantiate_identity()
                        .skip_normalization()
                        .skip_binder()
                        .inputs()
                        .first()
                        .map(|ty| ty.kind()),
                    Some(ty::Ref(_, _, Mutability::Not))
                )
            }),
        _ => false,
    }
}

/// Code that a macro of a dependency wrote, such as the `unwrap` inside `serde_json::json!` or
/// the bounds check an attribute macro generates. Code that the user passes to such a macro
/// keeps the user's span and is not skipped.
pub fn from_dependency_macro(
    tcx: TyCtxt<'_>,
    span: Span,
    is_workspace: impl Fn(DefId) -> bool,
) -> bool {
    let mut at = span;
    loop {
        let expn = at.ctxt().outer_expn_data();
        if expn.is_root() {
            return false;
        }
        if let Some(def_id) = expn.macro_def_id
            && !is_workspace(def_id)
            && ![sym::core, sym::std, sym::alloc].contains(&tcx.crate_name(def_id.krate))
        {
            return true;
        }
        at = expn.call_site;
    }
}
