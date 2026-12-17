pub mod bounds;
pub mod json;
pub mod places;
pub mod proofs;

use rustc_ast::LitKind;
use rustc_ast::attr::data_structures::CfgEntry;
use rustc_attr_ir::{Attribute, AttributeKind, LangItem};
use rustc_hir::def::{DefKind, Res};
use rustc_hir::def_id::{DefId, LocalDefId};
use rustc_hir::{
    BinOpKind, BindingMode, ByRef, ConstContext, Expr, ExprKind, HirId, MatchSource, Mutability,
    Node, PatKind, QPath,
};
use rustc_middle::ty::{self, GenericArgs, Instance, Ty, TyCtxt, TypeVisitableExt, TypeckResults};
use rustc_span::{ExpnKind, MacroKind, Span, sym};

use korsai::models::schema::ActiveModels;
use korsai::wire::WirePanicKind;

use crate::paths;
use bounds::Bounds;
use places::{
    Place, calls, immutable_let_init, is_ok_or, length_of, same_loop, seen, unchanged_between,
};

/// Library functions that panic on some input, by the path users import them by, and the
/// arguments with which they cannot panic.
const PANIC_CALLS: &[(&str, WirePanicKind, Spared)] = &[
    (
        "core::option::Option::unwrap",
        WirePanicKind::Unwrap,
        Spared::Checked,
    ),
    (
        "core::option::Option::expect",
        WirePanicKind::Unwrap,
        Spared::Checked,
    ),
    (
        "core::result::Result::unwrap",
        WirePanicKind::Unwrap,
        Spared::Checked,
    ),
    (
        "core::result::Result::expect",
        WirePanicKind::Unwrap,
        Spared::Checked,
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
        Spared::SearchedUpTo,
    ),
    (
        "core::slice::rotate_right",
        WirePanicKind::Call,
        Spared::SearchedUpTo,
    ),
    (
        "core::str::split_at",
        WirePanicKind::Call,
        Spared::CharBoundary,
    ),
    (
        "core::str::split_at_mut",
        WirePanicKind::Call,
        Spared::CharBoundary,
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
        Spared::ValidSeconds,
    ),
    (
        "core::time::Duration::from_secs_f64",
        WirePanicKind::Call,
        Spared::ValidSeconds,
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
        Spared::CharBoundary,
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
    /// Called with a value that is not zero.
    NonZeroConstant,
    /// Called on a slice with a slice of the same length.
    SameLengthArray,
    /// Called on a string with a length that ends on one of its character boundaries.
    CharBoundary,
    /// Called on an `Option` or a `Result` that a condition before the call found to hold a
    /// value, or on a `write!` into a `String`.
    Checked,
    /// Called with a number of seconds that is finite, not negative and not too large.
    ValidSeconds,
    /// Called with an index below the length that a search over the same receiver returned.
    SearchedBelow,
    /// Called with an index up to the length that a search over the same receiver returned.
    SearchedUpTo,
}

/// Details of a call that can panic on some input.
pub struct PanickingCall {
    pub kind: WirePanicKind,
    pub call: String,
    pub error_type: Option<String>,
    pub expect_with_reason: bool,
}

/// A call that panics on some input: a known panicking API, or the panic a macro such as
/// `panic!`, `unreachable!` or `assert_eq!` expands to. The label is the API's path, with the
/// outermost macro the user wrote when a macro expands to the call, or that macro alone.
pub fn panicking_call<'tcx>(
    tcx: TyCtxt<'tcx>,
    typeck: Option<&TypeckResults<'tcx>>,
    def_id: DefId,
    call: &'tcx Expr<'tcx>,
    models: &ActiveModels,
) -> Option<PanickingCall> {
    let span = call.span;
    if is_panic_entry(tcx, def_id) {
        return Some(panic_macro_call(span));
    }
    let &(path, kind, spared) = paths::lookup(tcx, def_id, PANIC_CALLS, |(path, ..)| path)?;
    let (receiver, first) = match call.kind {
        ExprKind::MethodCall(_, receiver, args, _) => (Some(receiver), args.first()),
        ExprKind::Call(_, args) => (args.first(), args.get(1)),
        _ => (None, None),
    };
    let type_of = |expr: &Expr<'_>| typeck.map(|typeck| typeck.expr_ty(expr));
    let on_receiver = typeck.zip(receiver).map(|(typeck, receiver)| {
        (
            Bounds {
                tcx,
                typeck,
                at: call,
                models,
            },
            receiver,
        )
    });
    let call_parts = on_receiver
        .as_ref()
        .zip(first)
        .map(|((bounds, receiver), arg)| (bounds, *receiver, arg));
    let fits = |past_last: Bound| {
        call_parts.as_ref().is_some_and(|(bounds, receiver, arg)| {
            searched_index(tcx, bounds.typeck, receiver, arg, past_last, models)
                || proofs::argument_proven(tcx, bounds.typeck, receiver, arg, past_last, models)
                    && bounds.no_wrap(arg)
                || match past_last {
                    Bound::Below => bounds.index_fits(receiver, arg),
                    Bound::UpTo => bounds.position_fits(receiver, arg),
                }
        })
    };
    let harmless = match spared {
        Spared::Never => false,
        Spared::FullRange => {
            first
                .and_then(type_of)
                .is_some_and(|ty| is_full_range(tcx, ty))
                || call_parts
                    .as_ref()
                    .is_some_and(|(bounds, receiver, range)| bounds.index_fits(receiver, range))
        }
        Spared::NonZeroConstant => {
            first.is_some_and(|arg| is_non_zero_constant(typeck, arg))
                || call_parts
                    .as_ref()
                    .is_some_and(|(bounds, _, size)| bounds.non_zero(size, 0))
        }
        Spared::SameLengthArray => call_parts
            .as_ref()
            .is_some_and(|(bounds, receiver, source)| {
                bounds
                    .fixed_len(receiver)
                    .is_some_and(|len| bounds.fixed_len(source) == Some(len))
                    || bounds.same_length(receiver, source)
            }),
        Spared::CharBoundary => call_parts.as_ref().is_some_and(|(bounds, receiver, len)| {
            bounds.char_boundary(receiver, len)
                || proofs::str_cut_proven(tcx, bounds.typeck, receiver, len, models)
        }),
        Spared::Checked => on_receiver
            .as_ref()
            .is_some_and(|(bounds, value)| holds_value(bounds, value)),
        Spared::ValidSeconds => on_receiver
            .as_ref()
            .is_some_and(|(bounds, seconds)| bounds.valid_seconds(seconds)),
        Spared::SearchedBelow => fits(Bound::Below),
        Spared::SearchedUpTo => fits(Bound::UpTo),
    };
    if harmless {
        return None;
    }
    let receiver_ty = receiver.and_then(type_of);
    let error_type = if kind == WirePanicKind::Unwrap && spared == Spared::Checked {
        receiver_ty.and_then(|ty| result_error_type(tcx, ty))
    } else {
        None
    };
    let poisoned = kind == WirePanicKind::Unwrap
        && spared == Spared::Checked
        && receiver_ty.is_some_and(|ty| is_poisoned_lock(tcx, ty));
    let kind = if poisoned {
        WirePanicKind::Poisoned
    } else {
        kind
    };
    Some(PanickingCall {
        kind,
        call: label(path, span),
        error_type,
        expect_with_reason: is_expect_with_reason(path, first),
    })
}

/// Panic macro entry (`panic!`, `unreachable!`, `assert_eq!`, ...).
fn panic_macro_call(span: Span) -> PanickingCall {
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
    PanickingCall {
        kind,
        call: label,
        error_type: None,
        expect_with_reason: false,
    }
}

/// Whether `path` is `Option::expect`, `Result::expect`, or `Result::expect_err` called with a
/// non-empty reason (rejects empty/whitespace-only string literals such as `.expect("")`).
fn is_expect_with_reason(path: &str, mut msg: Option<&Expr<'_>>) -> bool {
    if !matches!(
        path,
        "core::option::Option::expect"
            | "core::result::Result::expect"
            | "core::result::Result::expect_err"
    ) {
        return false;
    }
    let Some(mut expr) = msg.take() else {
        return false;
    };
    loop {
        match expr.kind {
            ExprKind::DropTemps(inner) | ExprKind::AddrOf(_, _, inner) => expr = inner,
            ExprKind::Lit(lit) => {
                return !matches!(lit.node, LitKind::Str(sym, _) if sym.as_str().trim().is_empty());
            }
            _ => return true,
        }
    }
}

/// Canonical `krate::...::ErrType` when `ty` is `Result<_, ErrType>` with an ADT error type.
fn result_error_type(tcx: TyCtxt<'_>, ty: Ty<'_>) -> Option<String> {
    let ty::Adt(result, args) = ty.peel_refs().kind() else {
        return None;
    };
    if !tcx.is_diagnostic_item(sym::Result, result.did()) {
        return None;
    }
    let ty::Adt(error, _) = args.type_at(1).peel_refs().kind() else {
        return None;
    };
    Some(paths::canonical_type_path(tcx, error.did()))
}

/// `Owner::name` of the called `path`, and the macro the call is written in.
fn label(path: &str, span: Span) -> String {
    let mut segments = path.rsplit("::");
    let name = segments.next().unwrap_or(path);
    let label = segments
        .next()
        .map_or_else(|| name.to_owned(), |owner| format!("{owner}::{name}"));
    match macros(span).last() {
        Some(written) => format!("{label} in {written}"),
        None => label,
    }
}

/// `Result<_, PoisonError<_>>`, what `Mutex::lock`, `RwLock::read` and `RwLock::write` return.
fn is_poisoned_lock(tcx: TyCtxt<'_>, ty: Ty<'_>) -> bool {
    let ty::Adt(result, args) = ty.peel_refs().kind() else {
        return false;
    };
    tcx.is_diagnostic_item(sym::Result, result.did())
        && matches!(
            args.type_at(1).kind(),
            ty::Adt(error, _) if tcx.crate_name(error.did().krate) == sym::std
                && tcx.item_name(error.did()).as_str() == "PoisonError"
        )
}

/// The `Option` or `Result` `value` holds what `unwrap` takes out: see [`Spared::Checked`].
fn holds_value<'tcx>(bounds: &Bounds<'_, 'tcx>, value: &'tcx Expr<'tcx>) -> bool {
    proofs::unwrap_proven(bounds.tcx, bounds.typeck, value, bounds.models)
        || writes_to_string(bounds.tcx, bounds.typeck, value)
        || is_infallible_call(bounds.tcx, bounds.typeck, value, bounds.models, 0)
}

/// A call (or an immutable local bound to one) whose return is guaranteed `Ok`/`Some` by an
/// active crate model (`[panics] infallible = [...]`), including trait methods invoked on a
/// concrete `Self` type (`hmac::Hmac::new_from_slice`).
fn is_infallible_call<'tcx>(
    tcx: TyCtxt<'tcx>,
    typeck: &TypeckResults<'tcx>,
    mut expr: &'tcx Expr<'tcx>,
    models: &ActiveModels,
    hops: usize,
) -> bool {
    if models.panics.infallible.is_empty() {
        return false;
    }
    while let ExprKind::DropTemps(inner) = expr.kind {
        expr = inner;
    }
    match expr.kind {
        ExprKind::Call(callee, _) => paths::fn_def(typeck, callee).is_some_and(|did| {
            paths::lookup_call(tcx, Some(typeck), did, expr, &models.panics.infallible).is_some()
        }),
        ExprKind::MethodCall(..) => {
            typeck.hir_owner == expr.hir_id.owner
                && typeck
                    .type_dependent_def_id(expr.hir_id)
                    .is_some_and(|did| {
                        paths::lookup_call(tcx, Some(typeck), did, expr, &models.panics.infallible)
                            .is_some()
                    })
        }
        ExprKind::Path(QPath::Resolved(None, path)) if hops < 1 => {
            let Res::Local(local) = path.res else {
                return false;
            };
            immutable_let_init(tcx, local)
                .is_some_and(|init| is_infallible_call(tcx, typeck, init, models, hops + 1))
        }
        _ => false,
    }
}

/// `write!` or `writeln!` into a `String`, which never fails.
fn writes_to_string(tcx: TyCtxt<'_>, typeck: &TypeckResults<'_>, call: &Expr<'_>) -> bool {
    let ExprKind::MethodCall(_, target, _, _) = call.kind else {
        return false;
    };
    calls(tcx, typeck, call, FMT_WRITES)
        && matches!(
            typeck.expr_ty(target).peel_refs().kind(),
            ty::Adt(adt, _) if tcx.is_lang_item(adt.did(), LangItem::String)
        )
}

const FMT_WRITES: &[&str] = &[
    "core::fmt::Write::write_fmt",
    "core::fmt::Write::write_str",
    "core::fmt::Write::write_char",
];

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
pub(crate) fn needs_debug(entry: &CfgEntry) -> bool {
    match entry {
        CfgEntry::All(entries, _) => entries.iter().any(needs_debug),
        CfgEntry::Any(entries, _) => !entries.is_empty() && entries.iter().all(needs_debug),
        CfgEntry::NameValue { name, value, .. } => {
            *name == sym::debug_assertions && value.is_none()
        }
        CfgEntry::Not(..) | CfgEntry::Bool(..) | CfgEntry::Version(..) => false,
    }
}

/// The condition `false`, so the branch it guards never runs. `if` conditions are wrapped in
/// `DropTemps` and a block `{ false }` is the same literal; nothing else counts.
pub fn is_literal_false(cond: &Expr<'_>) -> bool {
    match cond.kind {
        ExprKind::DropTemps(inner) => is_literal_false(inner),
        ExprKind::Block(block, None) if block.stmts.is_empty() => {
            block.expr.is_some_and(is_literal_false)
        }
        // `cfg!(windows)` expands to `false` on other targets, yet that branch runs on Windows.
        ExprKind::Lit(lit) => {
            matches!(lit.node, LitKind::Bool(false))
                && !cond.span.macro_backtrace().any(|expn| {
                    matches!(expn.kind, ExpnKind::Macro(MacroKind::Bang, name) if name == sym::cfg)
                })
        }
        _ => false,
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
    /// `Some` holds a tuple whose first element is an index (`enumerate().find(...)`).
    OptionFirst(Bound),
    /// `Ok` and, where it holds one, `Err` hold an index.
    Result(Bound, Option<Bound>),
}

/// Library searches over a slice or a `VecDeque`, and what each returns.
const SEARCHES: &[(&str, Found)] = &[
    ("core::str::find", Found::Option(Bound::Below)),
    ("core::str::rfind", Found::Option(Bound::Below)),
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

/// The iterator methods whose items are some of the items of the receiver and no others.
const SHRINKING_ADAPTERS: &[&str] = &[
    "core::iter::Iterator::take_while",
    "core::iter::Iterator::skip_while",
    "core::iter::Iterator::take",
    "core::iter::Iterator::skip",
    "core::iter::Iterator::filter",
    "core::iter::Iterator::step_by",
];

/// Iterator methods that pick one item (or `None`) from an iterator without changing its elements.
const ITEM_SELECTORS: &[&str] = &[
    "core::iter::Iterator::find",
    "core::iter::Iterator::last",
    "core::iter::Iterator::max_by",
    "core::iter::Iterator::min_by",
    "core::iter::Iterator::max_by_key",
    "core::iter::Iterator::min_by_key",
    "core::iter::Iterator::next",
    "core::iter::Iterator::nth",
    "core::iter::DoubleEndedIterator::rfind",
    "core::iter::DoubleEndedIterator::next_back",
];

/// The search that `map_or`, `count`, `or`/`or_else`, `and_then`, `map` or `enumerate().<sel>()`
/// makes of another search or of an iterator.
fn combinator_search<'tcx>(
    tcx: TyCtxt<'tcx>,
    typeck: &TypeckResults<'tcx>,
    def_id: DefId,
    expr: &'tcx Expr<'tcx>,
    hops: usize,
    models: &ActiveModels,
) -> Option<Search<'tcx>> {
    mapped_search(tcx, typeck, def_id, expr, hops, models)
        .or_else(|| counted_search(tcx, typeck, def_id, expr))
        .or_else(|| enumerated_search(tcx, typeck, def_id, expr))
        .or_else(|| option_combinator_search(tcx, typeck, def_id, expr, hops, models))
}

/// `place.iter[_mut]().enumerate()...find/max_by/...`: `Some((i, _))` has `i < place.len()`.
fn enumerated_search<'tcx>(
    tcx: TyCtxt<'tcx>,
    typeck: &TypeckResults<'tcx>,
    def_id: DefId,
    expr: &'tcx Expr<'tcx>,
) -> Option<Search<'tcx>> {
    paths::lookup(tcx, def_id, ITEM_SELECTORS, |path| path)?;
    let ExprKind::MethodCall(_, mut items, _, _) = expr.kind else {
        return None;
    };
    while let ExprKind::MethodCall(_, inner, _, _) = items.kind
        && let Some(adapter) = typeck.type_dependent_def_id(items.hir_id)
        && (paths::lookup(tcx, adapter, SHRINKING_ADAPTERS, |path| path).is_some()
            || paths::lookup(
                tcx,
                adapter,
                &["core::iter::Iterator::rev", "core::iter::Iterator::inspect"],
                |path| path,
            )
            .is_some())
    {
        items = inner;
    }
    let ExprKind::MethodCall(_, iter, [], _) = items.kind else {
        return None;
    };
    let enumerate = typeck.type_dependent_def_id(items.hir_id)?;
    paths::lookup(
        tcx,
        enumerate,
        &["core::iter::Iterator::enumerate"],
        |path| path,
    )?;
    let ExprKind::MethodCall(_, searched, [], _) = iter.kind else {
        return None;
    };
    let iter_def = typeck.type_dependent_def_id(iter.hir_id)?;
    paths::lookup(tcx, iter_def, ITERS, |path| path)?;
    Some(Search {
        expr,
        place: Place::of(searched)?,
        found: Found::OptionFirst(Bound::Below),
        pattern: None,
    })
}

/// `search.or(other)`, `search.or_else(|| other)`, `opt.and_then(|_| search)`, and
/// `enumerated.map(|(i, _)| i)`.
fn option_combinator_search<'tcx>(
    tcx: TyCtxt<'tcx>,
    typeck: &TypeckResults<'tcx>,
    def_id: DefId,
    expr: &'tcx Expr<'tcx>,
    hops: usize,
    models: &ActiveModels,
) -> Option<Search<'tcx>> {
    let ExprKind::MethodCall(_, receiver, [arg], _) = expr.kind else {
        return None;
    };
    if paths::lookup(
        tcx,
        def_id,
        &["core::option::Option::or", "core::option::Option::or_else"],
        |path| path,
    )
    .is_some()
    {
        let left = search_of(tcx, typeck, receiver, hops, models)?;
        let rhs = if paths::lookup(tcx, def_id, &["core::option::Option::or_else"], |p| p).is_some()
        {
            closure_body_expr(tcx, arg)?
        } else {
            arg
        };
        let right = search_of(tcx, typeck, rhs, hops, models)?;
        if left.place != right.place {
            return None;
        }
        let found = match (left.found, right.found) {
            (Found::Option(a), Found::Option(b)) => Found::Option(a.max(b)),
            (Found::OptionFirst(a), Found::OptionFirst(b)) => Found::OptionFirst(a.max(b)),
            _ => return None,
        };
        return Some(Search {
            expr,
            place: left.place,
            found,
            pattern: None,
        });
    }
    if paths::lookup(tcx, def_id, &["core::option::Option::and_then"], |p| p).is_some() {
        let body = closure_body_expr(tcx, arg)?;
        let inner = search_of(tcx, typeck, body, hops, models)?;
        if matches!(inner.found, Found::Option(_) | Found::OptionFirst(_)) {
            return Some(Search {
                expr,
                place: inner.place,
                found: inner.found,
                pattern: None,
            });
        }
        return None;
    }
    if paths::lookup(tcx, def_id, &["core::option::Option::map"], |p| p).is_some() {
        let search = search_of(tcx, typeck, receiver, hops, models)?;
        let Found::OptionFirst(bound) = search.found else {
            return None;
        };
        if returns_tuple_first(tcx, arg) {
            return Some(Search {
                expr,
                place: search.place,
                found: Found::Option(bound),
                pattern: None,
            });
        }
    }
    None
}

/// The tail expression of a closure body, peeling a block with no statements.
fn closure_body_expr<'tcx>(tcx: TyCtxt<'tcx>, expr: &'tcx Expr<'tcx>) -> Option<&'tcx Expr<'tcx>> {
    let ExprKind::Closure(closure) = expr.kind else {
        return None;
    };
    let mut value = tcx.hir_body(closure.body).value;
    while let ExprKind::Block(block, None) = value.kind {
        if !block.stmts.is_empty() {
            return None;
        }
        value = block.expr?;
    }
    Some(value)
}

/// `mapper` is a closure `|(i, _)| i` (or `|&(i, _)| i`) returning the first tuple element.
fn returns_tuple_first(tcx: TyCtxt<'_>, mapper: &Expr<'_>) -> bool {
    let ExprKind::Closure(closure) = mapper.kind else {
        return false;
    };
    let body = tcx.hir_body(closure.body);
    let [param] = body.params else {
        return false;
    };
    let pat = match param.pat.kind {
        PatKind::Ref(inner, _, _) => inner,
        _ => param.pat,
    };
    let PatKind::Tuple([first, ..], _) = pat.kind else {
        return false;
    };
    let PatKind::Binding(BindingMode(ByRef::No, Mutability::Not), item, _, None) = first.kind
    else {
        return false;
    };
    matches!(body.value.kind, ExprKind::Path(QPath::Resolved(None, path)) if path.res == Res::Local(item))
}

/// The search that `receiver.map_or(default, mapper)` makes of a position, when `default` is
/// the length of the searched place and `mapper` returns the position or the next one: the
/// index is up to the length.
fn mapped_search<'tcx>(
    tcx: TyCtxt<'tcx>,
    typeck: &TypeckResults<'tcx>,
    def_id: DefId,
    expr: &'tcx Expr<'tcx>,
    hops: usize,
    models: &ActiveModels,
) -> Option<Search<'tcx>> {
    paths::lookup(tcx, def_id, &["core::option::Option::map_or"], |path| path)?;
    let ExprKind::MethodCall(_, receiver, [default, mapper], _) = expr.kind else {
        return None;
    };
    let search = search_of(tcx, typeck, receiver, hops, models)?;
    let Found::Option(Bound::Below) = search.found else {
        return None;
    };
    if length_of(tcx, typeck, default, models)? != search.place
        || !returns_item_or_next(tcx, mapper)
    {
        return None;
    }
    Some(Search {
        found: Found::Index(Bound::UpTo),
        ..search
    })
}

/// The search that `iter().count()` makes of a place, also after adapters that only drop
/// items: the count is up to the length.
fn counted_search<'tcx>(
    tcx: TyCtxt<'tcx>,
    typeck: &TypeckResults<'tcx>,
    def_id: DefId,
    expr: &'tcx Expr<'tcx>,
) -> Option<Search<'tcx>> {
    paths::lookup(tcx, def_id, &["core::iter::Iterator::count"], |path| path)?;
    let ExprKind::MethodCall(_, mut items, [], _) = expr.kind else {
        return None;
    };
    while let ExprKind::MethodCall(_, inner, _, _) = items.kind
        && let Some(adapter) = typeck.type_dependent_def_id(items.hir_id)
        && paths::lookup(tcx, adapter, SHRINKING_ADAPTERS, |path| path).is_some()
    {
        items = inner;
    }
    let ExprKind::MethodCall(_, searched, _, _) = items.kind else {
        return None;
    };
    let iter = typeck.type_dependent_def_id(items.hir_id)?;
    paths::lookup(tcx, iter, ITERS, |path| path)?;
    Some(Search {
        expr,
        place: Place::of(searched)?,
        found: Found::Index(Bound::UpTo),
        pattern: None,
    })
}

/// `mapper` is a closure that returns its argument, or the argument plus the literal `1`.
fn returns_item_or_next(tcx: TyCtxt<'_>, mapper: &Expr<'_>) -> bool {
    let ExprKind::Closure(closure) = mapper.kind else {
        return false;
    };
    let body = tcx.hir_body(closure.body);
    let [param] = body.params else {
        return false;
    };
    let PatKind::Binding(BindingMode(ByRef::No, Mutability::Not), item, _, None) = param.pat.kind
    else {
        return false;
    };
    let is_item = |expr: &Expr<'_>| {
        matches!(expr.kind, ExprKind::Path(QPath::Resolved(None, path))
            if path.res == Res::Local(item))
    };
    match body.value.kind {
        ExprKind::Binary(op, left, right) => {
            op.node == BinOpKind::Add && is_item(left) && int_literal(right) == Some(1)
        }
        _ => is_item(body.value),
    }
}

/// A search, the place it searched and what it returns.
struct Search<'tcx> {
    expr: &'tcx Expr<'tcx>,
    place: Place,
    found: Found,
    /// The length of the ASCII text that a `str` search looked for, which the match starts.
    pattern: Option<u128>,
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
    models: &ActiveModels,
) -> bool {
    let Some(place) = Place::of(receiver) else {
        return false;
    };
    let Some(search) = search_of(tcx, typeck, index, 0, models) else {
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

pub fn int_literal(expr: &Expr<'_>) -> Option<u128> {
    match expr.kind {
        ExprKind::Lit(lit) => match lit.node {
            LitKind::Int(value, _) => Some(value.get()),
            _ => None,
        },
        _ => None,
    }
}

const ENDS: &[&str] = &[
    "core::slice::first",
    "core::slice::last",
    "core::slice::first_mut",
    "core::slice::last_mut",
];

/// `Option` methods that return `None` when the option is `None`.
const SOME_ONLY_IF_SOME: &[&str] = &[
    "core::option::Option::and_then",
    "core::option::Option::map",
    "core::option::Option::filter",
    "core::option::Option::copied",
    "core::option::Option::cloned",
    "core::option::Option::as_ref",
    "core::option::Option::as_deref",
];

/// `Some(..)`.
fn is_some_call(tcx: TyCtxt<'_>, typeck: &TypeckResults<'_>, expr: &Expr<'_>) -> bool {
    let ExprKind::Call(callee, [_]) = expr.kind else {
        return false;
    };
    let ExprKind::Path(qpath) = &callee.kind else {
        return false;
    };
    matches!(
        typeck.qpath_res(qpath, callee.hir_id),
        Res::Def(DefKind::Ctor(..), ctor) if tcx.is_lang_item(tcx.parent(ctor), LangItem::OptionSome)
    )
}

/// A single-field tuple-struct variant pattern matching `item` (e.g. `Some(..)` or `Ok(..)`).
fn is_variant_pattern(
    tcx: TyCtxt<'_>,
    typeck: &TypeckResults<'_>,
    pat: &rustc_hir::Pat<'_>,
    item: LangItem,
) -> bool {
    let PatKind::TupleStruct(qpath, [_], _) = pat.kind else {
        return false;
    };
    matches!(
        typeck.qpath_res(&qpath, pat.hir_id),
        Res::Def(DefKind::Ctor(..), ctor) if tcx.is_lang_item(tcx.parent(ctor), item)
    )
}

/// The initializer or scrutinee matched by a top-level pattern in a `let` statement,
/// `if let` / `while let`, or `match` arm.
fn pattern_init(tcx: TyCtxt<'_>, pat_id: HirId) -> Option<&Expr<'_>> {
    match tcx.parent_hir_node(pat_id) {
        Node::LetStmt(statement) => statement.init,
        Node::Expr(Expr {
            kind: ExprKind::Let(let_expr),
            ..
        }) => Some(let_expr.init),
        Node::Arm(_) => match tcx.parent_hir_node(tcx.parent_hir_id(pat_id)) {
            Node::Expr(Expr {
                kind: ExprKind::Match(scrutinee, _, MatchSource::Normal),
                ..
            }) => Some(scrutinee),
            _ => None,
        },
        _ => None,
    }
}

/// The search that `expr` evaluates to, following at most one more local.
fn search_of<'tcx>(
    tcx: TyCtxt<'tcx>,
    typeck: &TypeckResults<'tcx>,
    expr: &'tcx Expr<'tcx>,
    hops: usize,
    models: &ActiveModels,
) -> Option<Search<'tcx>> {
    match expr.kind {
        ExprKind::Path(QPath::Resolved(None, path)) if hops < 2 => {
            let Res::Local(local) = path.res else {
                return None;
            };
            binding_search(tcx, typeck, local, hops + 1, models)
        }
        ExprKind::Match(scrutinee, _, MatchSource::TryDesugar(_)) => {
            let ExprKind::Call(_, [inner]) = scrutinee.kind else {
                return None;
            };
            let mut search = search_of(tcx, typeck, inner, hops, models)?;
            search.found = match search.found {
                Found::Option(bound) | Found::Result(bound, _) => Found::Index(bound),
                Found::Index(_) | Found::OptionFirst(_) => return None,
            };
            Some(search)
        }
        ExprKind::MethodCall(_, receiver, args, _) => {
            let def_id = typeck.type_dependent_def_id(expr.hir_id)?;
            if let Some(search) = combinator_search(tcx, typeck, def_id, expr, hops, models) {
                return Some(search);
            }
            if is_ok_or(tcx, def_id, models) {
                let mut search = search_of(tcx, typeck, receiver, hops, models)?;
                let Found::Option(bound) = search.found else {
                    return None;
                };
                search.found = Found::Result(bound, None);
                return Some(search);
            }
            if paths::lookup(
                tcx,
                def_id,
                &[
                    "core::iter::Iterator::position",
                    "core::iter::Iterator::rposition",
                ],
                |path| path,
            )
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
                    pattern: None,
                });
            }
            if let Some(search) = helper_search(tcx, def_id, expr, hops, models) {
                return Some(search);
            }
            library_search(tcx, typeck, expr, (receiver, args), hops, models)
        }
        ExprKind::Call(callee, _) => {
            let ExprKind::Path(qpath) = &callee.kind else {
                return None;
            };
            let Res::Def(DefKind::Fn | DefKind::AssocFn, def_id) =
                typeck.qpath_res(qpath, callee.hir_id)
            else {
                return None;
            };
            helper_search(tcx, def_id, expr, hops, models)
        }
        ExprKind::Binary(op, whole, rest) if op.node == BinOpKind::Sub => {
            let ExprKind::Binary(rem, counted, _) = rest.kind else {
                return None;
            };
            let place = length_of(tcx, typeck, whole, models)?;
            (rem.node == BinOpKind::Rem && length_of(tcx, typeck, counted, models)? == place)
                .then_some(Search {
                    expr,
                    place,
                    found: Found::Index(Bound::UpTo),
                    pattern: None,
                })
        }
        _ => None,
    }
}

/// The `hops` of a search inside a helper function: past the locals that a search follows.
const INSIDE_HELPER: usize = 2;

/// The search that a free function or an inherent method of the crate returns as its whole
/// body, over a parameter or a field of one, seen from `call`: the place is the argument that
/// `call` passes for that parameter. Only one such function is followed.
fn helper_search<'tcx>(
    tcx: TyCtxt<'tcx>,
    def_id: DefId,
    call: &'tcx Expr<'tcx>,
    hops: usize,
    models: &ActiveModels,
) -> Option<Search<'tcx>> {
    if hops > INSIDE_HELPER {
        return None;
    }
    let local = def_id.as_local()?;
    let plain = match tcx.def_kind(def_id) {
        DefKind::Fn => true,
        DefKind::AssocFn => tcx.inherent_impl_of_assoc(def_id).is_some(),
        _ => false,
    };
    if !plain {
        return None;
    }
    let body = tcx.hir_maybe_body_owned_by(local)?;
    let ExprKind::Block(block, None) = body.value.kind else {
        return None;
    };
    if !block.stmts.is_empty() {
        return None;
    }
    let inner = search_of(
        tcx,
        tcx.typeck(local),
        block.expr?,
        INSIDE_HELPER + 1,
        models,
    )?;
    let position = body
        .params
        .iter()
        .position(|param| param.pat.hir_id == inner.place.local)?;
    let argument = match call.kind {
        ExprKind::MethodCall(_, receiver, args, _) => match position {
            0 => receiver,
            _ => args.get(position - 1)?,
        },
        ExprKind::Call(_, args) => args.get(position)?,
        _ => return None,
    };
    let mut place = Place::of(argument)?;
    place.fields.extend(inner.place.fields);
    Some(Search {
        expr: call,
        place,
        found: inner.found,
        pattern: None,
    })
}

/// A search of [`SEARCHES`] that the method call `expr` makes, or the match of one that it
/// replaces with the length when there is none (`text.find(..).unwrap_or(text.len())`).
fn library_search<'tcx>(
    tcx: TyCtxt<'tcx>,
    typeck: &TypeckResults<'tcx>,
    expr: &'tcx Expr<'tcx>,
    (receiver, args): (&'tcx Expr<'tcx>, &'tcx [Expr<'tcx>]),
    hops: usize,
    models: &ActiveModels,
) -> Option<Search<'tcx>> {
    if let [fallback] = args
        && calls(tcx, typeck, expr, &["core::option::Option::unwrap_or"])
    {
        return or_length(tcx, typeck, expr, receiver, fallback, hops, models);
    }
    let def_id = typeck.type_dependent_def_id(expr.hir_id)?;
    let &(_, found) = paths::lookup(tcx, def_id, SEARCHES, |(path, _)| path)?;
    Some(Search {
        expr,
        place: seen(tcx, typeck, receiver)?,
        found,
        pattern: match args {
            [pattern] => ascii_text_len(pattern),
            _ => None,
        },
    })
}

/// `search.unwrap_or(text.len())` or `search.unwrap_or(0)` when the searched place is
/// non-empty: the match, or a fallback that stays within bounds.
fn or_length<'tcx>(
    tcx: TyCtxt<'tcx>,
    typeck: &TypeckResults<'tcx>,
    expr: &'tcx Expr<'tcx>,
    search: &'tcx Expr<'tcx>,
    fallback: &'tcx Expr<'tcx>,
    hops: usize,
    models: &ActiveModels,
) -> Option<Search<'tcx>> {
    let mut search = search_of(tcx, typeck, search, hops, models)?;
    let Found::Option(bound) = search.found else {
        return None;
    };
    if length_of(tcx, typeck, fallback, models).as_ref() == Some(&search.place) {
        search.found = Found::Index(Bound::UpTo);
        search.pattern = None;
        return Some(search);
    }
    if int_literal(fallback) == Some(0)
        && proofs::length_at_least(tcx, typeck, expr, &search.place, 1, models)
    {
        search.found = Found::Index(bound);
        search.pattern = None;
        return Some(search);
    }
    None
}

/// The length in bytes of an ASCII character or string literal.
fn ascii_text_len(expr: &Expr<'_>) -> Option<u128> {
    let ExprKind::Lit(lit) = expr.kind else {
        return None;
    };
    match lit.node {
        LitKind::Char(ch) if ch.is_ascii() => Some(1),
        LitKind::Str(text, _) if !text.is_empty() && text.as_str().is_ascii() => {
            u128::try_from(text.as_str().len()).ok()
        }
        _ => None,
    }
}

/// The search an immutable local holds, after the `Some`, `Ok` or `Err` its pattern takes
/// apart. In a `match` on a tuple, the pattern at one position takes apart the element at
/// that position.
fn binding_search<'tcx>(
    tcx: TyCtxt<'tcx>,
    typeck: &TypeckResults<'tcx>,
    local: HirId,
    hops: usize,
    models: &ActiveModels,
) -> Option<Search<'tcx>> {
    let Node::Pat(binding) = tcx.hir_node(local) else {
        return None;
    };
    let PatKind::Binding(BindingMode(ByRef::No, Mutability::Not), _, _, None) = binding.kind else {
        return None;
    };
    let mut pattern = binding;
    let mut inner_first = false;
    if let Node::Pat(outer) = tcx.parent_hir_node(pattern.hir_id)
        && let PatKind::Tuple(items, dots) = outer.kind
        && dots.as_opt_usize().is_none()
        && items
            .first()
            .is_some_and(|first| first.hir_id == pattern.hir_id)
        && let Node::Pat(wrapper) = tcx.parent_hir_node(outer.hir_id)
        && let PatKind::TupleStruct(..) = wrapper.kind
    {
        inner_first = true;
        pattern = outer;
    }
    let mut variant = None;
    if let Node::Pat(outer) = tcx.parent_hir_node(pattern.hir_id)
        && let PatKind::TupleStruct(qpath, [_], dots) = outer.kind
        && dots.as_opt_usize().is_none()
        && let Res::Def(DefKind::Ctor(..), ctor) = typeck.qpath_res(&qpath, outer.hir_id)
    {
        variant = Some(tcx.parent(ctor));
        pattern = outer;
    }
    let mut element = None;
    if let Node::Pat(outer) = tcx.parent_hir_node(pattern.hir_id)
        && let PatKind::Tuple(items, dots) = outer.kind
        && dots.as_opt_usize().is_none()
    {
        element = items.iter().position(|item| item.hir_id == pattern.hir_id);
        pattern = outer;
    }
    let init = pattern_init(tcx, pattern.hir_id)?;
    let init = match (element, init.kind) {
        (None, _) => init,
        (Some(at), ExprKind::Tup(elements)) => elements.get(at)?,
        (Some(_), _) => return None,
    };
    let mut search = search_of(tcx, typeck, init, hops, models)?;
    let is = |item: LangItem| variant.is_some_and(|variant| tcx.is_lang_item(variant, item));
    search.found = match search.found {
        found if variant.is_none() && !inner_first => found,
        Found::Option(bound) if !inner_first && is(LangItem::OptionSome) => Found::Index(bound),
        Found::OptionFirst(bound) if inner_first && is(LangItem::OptionSome) => Found::Index(bound),
        Found::Result(bound, _) if !inner_first && is(LangItem::ResultOk) => Found::Index(bound),
        Found::Result(_, Some(bound)) if !inner_first && is(LangItem::ResultErr) => {
            Found::Index(bound)
        }
        _ => return None,
    };
    Some(search)
}

/// The workspace `macro_rules!` whose body writes the code at `span`, and the span of that
/// code in the body. The macros of `core`, `std` and `alloc` that the body calls are looked
/// through. `None` for code that the caller of the macro passes to it.
pub fn written_by_workspace_macro(
    tcx: TyCtxt<'_>,
    span: Span,
    is_workspace: impl Fn(DefId) -> bool,
) -> Option<(Span, String)> {
    let source_map = tcx.sess.source_map();
    let mut at = span;
    loop {
        let expn = at.ctxt().outer_expn_data();
        let def_id = expn.macro_def_id?;
        if is_workspace(def_id) {
            let ExpnKind::Macro(MacroKind::Bang, _) = expn.kind else {
                return None;
            };
            let in_body = source_map.lookup_source_file(at.lo()).start_pos
                == source_map
                    .lookup_source_file(tcx.def_span(def_id).lo())
                    .start_pos;
            return in_body.then(|| {
                let name = format!(
                    "{}::{}!",
                    tcx.crate_name(def_id.krate),
                    tcx.item_name(def_id)
                );
                (at, name)
            });
        }
        if ![sym::core, sym::std, sym::alloc].contains(&tcx.crate_name(def_id.krate)) {
            return None;
        }
        at = expn.call_site;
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
