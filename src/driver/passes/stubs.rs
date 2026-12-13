//! `fake-implementation` facts: functions whose whole body is a constant "success" value
//! while they ignore parameters, the shape an agent leaves when it "implements" a function
//! with a placeholder.

use std::path::Path;

use rustc_ast::LitKind;
use rustc_ast::attr::data_structures::CfgEntry;
use rustc_attr_ir::{Attribute, AttributeKind, LangItem};
use rustc_hir::def::{CtorOf, DefKind, Res};
use rustc_hir::def_id::{DefId, LocalDefId};
use rustc_hir::{self as hir, Expr, ExprKind, LocalSource, PatKind, QPath, StmtKind};
use rustc_middle::ty::{self, TyCtxt, TypeckResults};
use rustc_span::{ExpnKind, MacroKind, Span, sym};

use korsai::wire::RawStubFn;

use crate::files::span_location;
use crate::keys::KeyBuilder;

/// Comment phrases that say the body is a placeholder, as lowercase whole words.
const MARKERS: [&[&str]; 19] = [
    &["in", "a", "real"],
    &["would", "normally"],
    &["not", "implemented"],
    &["not", "yet", "implemented"],
    &["placeholder"],
    &["placeholders"],
    &["simulated"],
    &["simulate", "the"],
    &["simulate", "a"],
    &["simulate", "an"],
    &["for", "now"],
    &["stub"],
    &["stubs"],
    &["stubbed"],
    &["mock"],
    &["mocked"],
    &["dummy"],
    &["fake"],
    &["faked"],
];

/// "In production" marks a placeholder only next to one of these ("in production this
/// would call the API"); without one it states a fact ("in production the proxy answers").
const PRODUCTION_MODALS: [&str; 4] = ["would", "should", "will", "needs"];

/// Name words of a type or function that is a deliberate no-op or test double.
const NOOP_WORDS: [&str; 9] = [
    "noop", "nop", "null", "dummy", "mock", "fake", "stub", "disabled", "void",
];

/// Macros whose statements a placeholder body may keep: printing and logging.
const LOG_MACROS: [&str; 12] = [
    "print", "println", "eprint", "eprintln", "dbg", "trace", "debug", "info", "warn", "error",
    "event", "log",
];

/// `cfg` names that select a platform: a function under one is a platform variant.
const TARGET_CFGS: [&str; 6] = [
    "unix",
    "windows",
    "target_os",
    "target_arch",
    "target_family",
    "target_env",
];
const LOG_CRATES: [&str; 6] = ["std", "core", "alloc", "log", "tracing", "tracing_core"];

pub fn collect(tcx: TyCtxt<'_>, keys: &KeyBuilder<'_, '_>, ws_root: &Path) -> Vec<RawStubFn> {
    let mut found = Vec::new();
    for owner in tcx.hir_body_owners() {
        if let Some(stub) = stub(tcx, keys, ws_root, owner) {
            found.push(stub);
        }
    }
    found
}

fn stub(
    tcx: TyCtxt<'_>,
    keys: &KeyBuilder<'_, '_>,
    ws_root: &Path,
    owner: LocalDefId,
) -> Option<RawStubFn> {
    let did = owner.to_def_id();
    let kind = tcx.def_kind(did);
    if !matches!(kind, DefKind::Fn | DefKind::AssocFn) || tcx.def_span(did).from_expansion() {
        return None;
    }
    let item = keys.key_for_def(did)?;
    let trait_impl = trait_of(tcx, did)?;
    let body = tcx.hir_body_owned_by(owner);
    let has_self = kind == DefKind::AssocFn && tcx.associated_item(did).is_method();
    let params: Vec<&hir::Param<'_>> = body.params.iter().skip(usize::from(has_self)).collect();
    if params.is_empty() {
        return None;
    }
    let typeck = tcx.typeck(owner);
    let value = constant_body(tcx, typeck, body.value, tcx.asyncness(did).is_async())?;
    let source_map = tcx.sess.source_map();
    let returns = source_map
        .span_to_snippet(value.span.source_callsite())
        .map_or_else(|_| "constant".to_owned(), |text| collapse(&text));
    let unused = params
        .iter()
        .map(|param| match param.pat.kind {
            PatKind::Binding(_, _, ident, None) => ident.to_string(),
            // A destructured parameter, as written (`(a, b)`, `Point { x, y }`).
            _ => source_map
                .span_to_snippet(param.pat.span)
                .map_or_else(|_| "_".to_owned(), |text| collapse(&text)),
        })
        .collect();

    // Only a placeholder comment tells an unfinished body from a constant that is the right
    // answer (vtable slots, protocol methods, platform fallbacks): without one, no finding.
    let hir_id = tcx.local_def_id_to_hir_id(owner);
    let marker = comments_around(tcx, tcx.hir_span_with_body(hir_id))
        .into_iter()
        .find(|line| is_placeholder_comment(line))?
        .chars()
        .take(100)
        .collect();
    if is_noop_by_name(tcx, did) || is_platform_variant(tcx, owner) {
        return None;
    }
    let (Some(file), line, column) = span_location(tcx, ws_root, tcx.def_ident_span(did)?) else {
        return None;
    };
    Some(RawStubFn {
        file,
        line,
        column,
        module: keys.module_path(did),
        item,
        returns,
        unused,
        marker,
        trait_impl,
    })
}

/// Whether a function implements a trait method, or `None` when the rule never judges it: a
/// trait's default method, an impl of a trait method that already has a default body, or a
/// trait impl for a type that is not a struct, enum or union (`()`, `!`, `u8`).
fn trait_of(tcx: TyCtxt<'_>, did: DefId) -> Option<bool> {
    let Some(parent) = tcx.opt_parent(did) else {
        return Some(false);
    };
    match tcx.def_kind(parent) {
        DefKind::Trait => None,
        DefKind::Impl { of_trait: true } => {
            let trait_item = tcx.trait_item_of(did)?;
            // `impl FromArgMatches for ()`, `impl Subcommand for !`: nothing to do there.
            let self_ty = tcx
                .type_of(parent)
                .instantiate_identity()
                .skip_normalization();
            if tcx.defaultness(trait_item).has_value()
                || !matches!(self_ty.peel_refs().kind(), ty::Adt(..))
            {
                return None;
            }
            Some(true)
        }
        _ => Some(false),
    }
}

/// The constant a function body evaluates to, ignoring `let _ = param;`, `_ = param;` and
/// logging statements; `None` when the body does anything else.
fn constant_body<'tcx>(
    tcx: TyCtxt<'tcx>,
    typeck: &'tcx TypeckResults<'tcx>,
    mut expr: &'tcx Expr<'tcx>,
    mut in_async_fn: bool,
) -> Option<&'tcx Expr<'tcx>> {
    loop {
        expr = match expr.kind {
            ExprKind::Block(block, None) => {
                let (last, rest) = match (block.expr, block.stmts.split_last()) {
                    (None, Some((last, rest))) => match last.kind {
                        StmtKind::Semi(Expr {
                            kind: ExprKind::Ret(Some(value)),
                            ..
                        }) => (*value, rest),
                        _ => (block.expr?, block.stmts),
                    },
                    _ => (block.expr?, block.stmts),
                };
                if !rest.iter().all(|stmt| is_ignorable(tcx, stmt)) {
                    return None;
                }
                last
            }
            ExprKind::DropTemps(inner) | ExprKind::Ret(Some(inner)) => inner,
            ExprKind::Closure(closure) if in_async_fn => {
                in_async_fn = false;
                tcx.hir_body(closure.body).value
            }
            _ => return is_constant(tcx, typeck, expr, false).then_some(expr),
        };
    }
}

fn is_ignorable(tcx: TyCtxt<'_>, stmt: &hir::Stmt<'_>) -> bool {
    // Everything a printing or logging macro expands to, its own `let`s and items included.
    if is_log_macro(tcx, stmt.span) {
        return true;
    }
    match stmt.kind {
        StmtKind::Let(local) => {
            matches!(local.source, LocalSource::AsyncFn)
                || (matches!(local.pat.kind, PatKind::Wild)
                    && local.init.is_some_and(is_local_path))
        }
        StmtKind::Item(_) => true,
        StmtKind::Semi(expr) | StmtKind::Expr(expr) => {
            is_log_macro(tcx, expr.span)
                || matches!(expr.kind, ExprKind::Block(block, None)
                    if block.expr.is_none() && block.stmts.iter().all(|stmt| is_ignorable(tcx, stmt)))
        }
    }
}

/// `x`, `&x`, `(x, y)`: naming parameters only to mark them used.
fn is_local_path(expr: &Expr<'_>) -> bool {
    match expr.kind {
        ExprKind::Path(QPath::Resolved(None, path)) => matches!(path.res, Res::Local(_)),
        ExprKind::AddrOf(_, _, inner) => is_local_path(inner),
        ExprKind::Tup(parts) => parts.iter().all(is_local_path),
        _ => false,
    }
}

/// A span expanded from a printing or logging macro of `std`, `log` or `tracing`, however the
/// call names it (`info!`, `tracing::info!`, `$crate::event!` inside `tracing`).
fn is_log_macro(tcx: TyCtxt<'_>, span: Span) -> bool {
    span.macro_backtrace().any(|expn| {
        matches!(expn.kind, ExpnKind::Macro(MacroKind::Bang, name)
            if name.as_str().rsplit("::").next().is_some_and(|last| LOG_MACROS.contains(&last)))
            && expn
                .macro_def_id
                .is_some_and(|did| LOG_CRATES.contains(&tcx.crate_name(did.krate).as_str()))
    })
}

/// `Ok(())`, `Ok(x)` and bare `x` for `x` one of `Default::default()` (or `T::default()`),
/// `Vec::new()`, `vec![]`, `String::new()`, an empty `HashMap`, `BTreeMap`, `HashSet` or
/// `BTreeSet`, `Some(T::default())`, `None`, `true`, `false`, `0`, `0.0`, `json!({})` or
/// `serde_json::Value::Null`; and bare `""`.
fn is_constant<'tcx>(
    tcx: TyCtxt<'tcx>,
    typeck: &'tcx TypeckResults<'tcx>,
    expr: &'tcx Expr<'tcx>,
    in_ok: bool,
) -> bool {
    match expr.kind {
        ExprKind::Lit(lit) => match lit.node {
            LitKind::Bool(_) => true,
            LitKind::Int(value, _) => value.get() == 0,
            LitKind::Float(value, _) => value.as_str().replace('_', "").parse::<f64>() == Ok(0.0),
            LitKind::Str(text, _) => !in_ok && text.is_empty(),
            _ => false,
        },
        ExprKind::Tup([]) => in_ok,
        ExprKind::Path(ref qpath) => ctor_of(typeck, qpath, expr.hir_id).is_some_and(|ctor| {
            tcx.is_lang_item(tcx.parent(ctor), LangItem::OptionNone)
                || is_json_value(tcx, ctor, "Null")
        }),
        ExprKind::Call(callee, args) => {
            let ExprKind::Path(ref qpath) = callee.kind else {
                return false;
            };
            match args {
                [] => typeck
                    .qpath_res(qpath, callee.hir_id)
                    .opt_def_id()
                    .is_some_and(|did| is_empty_constructor(tcx, did)),
                [inner] => {
                    let Some(ctor) = ctor_of(typeck, qpath, callee.hir_id) else {
                        return false;
                    };
                    let variant = tcx.parent(ctor);
                    if tcx.is_lang_item(variant, LangItem::ResultOk) {
                        !in_ok && is_constant(tcx, typeck, inner, true)
                    } else if tcx.is_lang_item(variant, LangItem::OptionSome)
                        || is_json_value(tcx, ctor, "Object")
                    {
                        // `Some(T::default())`, `json!({})`: an empty value, never a literal.
                        matches!(inner.kind, ExprKind::Call(_, []))
                            && is_constant(tcx, typeck, inner, in_ok)
                    } else {
                        false
                    }
                }
                _ => false,
            }
        }
        ExprKind::Block(block, None) if block.stmts.is_empty() => block
            .expr
            .is_some_and(|inner| is_constant(tcx, typeck, inner, in_ok)),
        ExprKind::DropTemps(inner) => is_constant(tcx, typeck, inner, in_ok),
        _ => false,
    }
}

fn ctor_of(typeck: &TypeckResults<'_>, qpath: &QPath<'_>, hir_id: hir::HirId) -> Option<DefId> {
    match typeck.qpath_res(qpath, hir_id) {
        Res::Def(DefKind::Ctor(CtorOf::Variant, _), ctor) => Some(ctor),
        _ => None,
    }
}

/// The constructor `ctor` of the `serde_json::Value` variant `variant`.
fn is_json_value(tcx: TyCtxt<'_>, ctor: DefId, variant: &str) -> bool {
    let variant_did = tcx.parent(ctor);
    let enum_did = tcx.parent(variant_did);
    tcx.crate_name(enum_did.krate).as_str() == "serde_json"
        && tcx.item_name(enum_did).as_str() == "Value"
        && tcx.item_name(variant_did).as_str() == variant
}

/// `Default::default` (or an impl of it), and `new` of `Vec`, `String`, `HashMap`,
/// `BTreeMap`, `HashSet`, `BTreeSet` and `serde_json::Map`.
fn is_empty_constructor(tcx: TyCtxt<'_>, did: DefId) -> bool {
    let trait_did = tcx.trait_of_assoc(did).or_else(|| {
        tcx.trait_item_of(did)
            .and_then(|item| tcx.trait_of_assoc(item))
    });
    if trait_did.is_some_and(|trait_did| tcx.is_diagnostic_item(sym::Default, trait_did)) {
        return true;
    }
    if tcx.item_name(did) != sym::new {
        return false;
    }
    let Some(parent) = tcx
        .opt_parent(did)
        .filter(|&p| matches!(tcx.def_kind(p), DefKind::Impl { .. }))
    else {
        return false;
    };
    let self_ty = tcx
        .type_of(parent)
        .instantiate_identity()
        .skip_normalization();
    let ty::Adt(adt, _) = self_ty.kind() else {
        return false;
    };
    let adt = adt.did();
    tcx.get_diagnostic_name(adt).is_some_and(|name| {
        matches!(
            name.as_str(),
            "Vec" | "HashMap" | "BTreeMap" | "HashSet" | "BTreeSet"
        )
    }) || tcx.is_lang_item(adt, LangItem::String)
        || (tcx.crate_name(adt.krate).as_str() == "serde_json"
            && tcx.item_name(adt).as_str() == "Map")
}

/// A no-op or test double by design: the function, its `impl` self type or the trait it
/// implements is named like one (`NoopSink`, `MockStore`, `null_writer`), so "mock" or
/// "stub" in its comments describes the type, not an unfinished body.
fn is_noop_by_name(tcx: TyCtxt<'_>, did: DefId) -> bool {
    let mut names = vec![tcx.item_name(did)];
    if let Some(parent) = tcx.opt_parent(did)
        && matches!(tcx.def_kind(parent), DefKind::Impl { .. })
    {
        let self_ty = tcx
            .type_of(parent)
            .instantiate_identity()
            .skip_normalization();
        if let ty::Adt(adt, _) = self_ty.peel_refs().kind() {
            names.push(tcx.item_name(adt.did()));
        }
        if let Some(trait_ref) = tcx.impl_opt_trait_ref(parent) {
            names.push(tcx.item_name(trait_ref.skip_binder().def_id));
        }
    }
    names.iter().any(|name| is_noop_name(name.as_str()))
}

/// `NoopSink`, `NoOpSink`, `null_writer`, `MockStore`: split into lowercase words.
fn is_noop_name(name: &str) -> bool {
    let mut words: Vec<String> = Vec::new();
    let mut current = String::new();
    let mut previous_lower = false;
    for ch in name.chars() {
        if (ch == '_' || (ch.is_uppercase() && previous_lower)) && !current.is_empty() {
            words.push(std::mem::take(&mut current));
        }
        previous_lower = ch.is_lowercase() || ch.is_ascii_digit();
        if ch != '_' {
            current.extend(ch.to_lowercase());
        }
    }
    words.push(current);
    words.iter().any(|word| NOOP_WORDS.contains(&word.as_str()))
        || words
            .windows(2)
            .any(|pair| pair[0] == "no" && pair[1] == "op")
}

/// A function that is one variant of several picked by `cfg` (on it, its `impl` or a module
/// above it): a platform variant (`#[cfg(windows)]`, `#[cfg(not(unix))]`,
/// `#[cfg(target_os = "linux")]`) or the fallback for a cfg that is off
/// (`#[cfg(not(feature = "tls"))]`), whose counterpart under the opposite cfg does the work.
/// A plain feature gate (`#[cfg(feature = "tls")]`) does not count: it compiles the one
/// implementation there is.
fn is_platform_variant(tcx: TyCtxt<'_>, owner: LocalDefId) -> bool {
    let mut cursor = Some(owner);
    while let Some(local) = cursor {
        let attrs = tcx.hir_attrs(tcx.local_def_id_to_hir_id(local));
        let variant = attrs.iter().any(|attr| match attr {
            Attribute::Parsed(AttributeKind::CfgTrace(entries)) => entries
                .iter()
                .any(|(entry, _)| names_target(entry) || is_fallback(entry)),
            _ => false,
        });
        if variant {
            return true;
        }
        cursor = tcx.opt_local_parent(local);
    }
    false
}

/// A `cfg` predicate that mentions a platform (`unix`, `target_os = ".."`, ...).
fn names_target(entry: &CfgEntry) -> bool {
    match entry {
        CfgEntry::All(entries, _) | CfgEntry::Any(entries, _) => entries.iter().any(names_target),
        CfgEntry::Not(inner, _) => names_target(inner),
        CfgEntry::NameValue { name, .. } => TARGET_CFGS.contains(&name.as_str()),
        CfgEntry::Bool(..) | CfgEntry::Version(..) => false,
    }
}

/// A `cfg` predicate with a `not(..)` other than `not(test)`: the code for when something
/// is switched off.
fn is_fallback(entry: &CfgEntry) -> bool {
    match entry {
        CfgEntry::All(entries, _) | CfgEntry::Any(entries, _) => entries.iter().any(is_fallback),
        CfgEntry::Not(inner, _) => {
            !matches!(**inner, CfgEntry::NameValue { name, value: None, .. } if name == sym::test)
        }
        CfgEntry::NameValue { .. } | CfgEntry::Bool(..) | CfgEntry::Version(..) => false,
    }
}

/// Whether a comment line calls the body a placeholder: a marker phrase as whole words
/// (case ignored), "in production" next to "would"/"should"/"will"/"needs", or `TODO` /
/// `FIXME` in capitals or followed by `:`.
fn is_placeholder_comment(line: &str) -> bool {
    let mut words: Vec<(String, bool)> = Vec::new();
    let mut rest = line;
    while let Some(start) = rest.find(is_word_char) {
        let word_len = rest[start..]
            .find(|ch: char| !is_word_char(ch))
            .unwrap_or(rest.len() - start);
        let word = &rest[start..start + word_len];
        rest = &rest[start + word_len..];
        let todo = matches!(word, "TODO" | "FIXME")
            || (matches!(word.to_lowercase().as_str(), "todo" | "fixme") && rest.starts_with(':'));
        words.push((word.to_lowercase(), todo));
    }
    let has = |phrase: &[&str]| {
        words.windows(phrase.len()).any(|window| {
            window
                .iter()
                .zip(phrase)
                .all(|((word, _), part)| word == part)
        })
    };
    words.iter().any(|(_, todo)| *todo)
        || MARKERS.iter().any(|phrase| has(phrase))
        || (has(&["in", "production"]) && PRODUCTION_MODALS.iter().any(|modal| has(&[modal])))
}

fn is_word_char(ch: char) -> bool {
    ch.is_alphanumeric() || ch == '_'
}

/// The comments inside `span` and in the comment and attribute lines right above it, one
/// trimmed line each.
fn comments_around(tcx: TyCtxt<'_>, span: Span) -> Vec<String> {
    let source_map = tcx.sess.source_map();
    let span = span.source_callsite();
    let lo = source_map.lookup_char_pos(span.lo());
    let hi = source_map.lookup_char_pos(span.hi());
    let Some(src) = lo.file.src.as_deref() else {
        return Vec::new();
    };
    let lines: Vec<&str> = src.lines().collect();
    let mut first = lo.line.saturating_sub(1);
    while first > 0 {
        let above = lines.get(first - 1).map_or("", |line| line.trim_start());
        if above.starts_with("//")
            || above.starts_with("#[")
            || above.starts_with("/*")
            || above.starts_with('*')
        {
            first -= 1;
        } else {
            break;
        }
    }
    let last = hi.line.min(lines.len());
    lines
        .get(first..last)
        .unwrap_or_default()
        .iter()
        .filter_map(|line| {
            let trimmed = line.trim_start();
            if trimmed.starts_with("/*") || trimmed.starts_with('*') {
                Some(trimmed)
            } else {
                line.find("//").map(|at| &line[at..])
            }
        })
        .map(|comment| {
            comment
                .trim_start_matches(['/', '*', '!'])
                .trim()
                .to_owned()
        })
        .collect()
}

fn collapse(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}
