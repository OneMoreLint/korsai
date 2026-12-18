//! `fake-implementation` facts: functions whose whole body is a constant "success" value
//! while they ignore parameters, the shape an agent leaves when it "implements" a function
//! with a placeholder.

use rustc_ast::LitKind;
use rustc_ast::attr::data_structures::CfgEntry;
use rustc_attr_ir::{Attribute, AttributeKind, LangItem};
use rustc_hir::def::{CtorOf, DefKind, Res};
use rustc_hir::def_id::{DefId, LocalDefId};
use rustc_hir::{
    self as hir, ClosureKind, CoroutineDesugaring, CoroutineKind, CoroutineSource, Expr, ExprKind,
    LocalSource, PatKind, QPath, StmtKind,
};
use rustc_lexer::{FrontmatterAllowed, TokenKind};
use rustc_middle::ty::{self, TyCtxt, TypeckResults};
use rustc_span::{Span, sym};

use korsai::models::schema::ActiveModels;
use korsai::wire::RawStubFn;

use crate::errors;
use crate::files::FilePathCache;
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

/// `cfg` names that select a platform: a function under one is a platform variant.
const TARGET_CFGS: [&str; 6] = [
    "unix",
    "windows",
    "target_os",
    "target_arch",
    "target_family",
    "target_env",
];

#[derive(Clone, Copy, PartialEq, Eq)]
enum FnKind {
    FreeOrInherent,
    TraitImpl,
    Skip,
}

pub fn collect(
    tcx: TyCtxt<'_>,
    keys: &KeyBuilder<'_, '_>,
    models: &ActiveModels,
    paths: &FilePathCache,
) -> Vec<RawStubFn> {
    let mut found = Vec::new();
    for owner in tcx.hir_body_owners() {
        if let Some(stub) = stub(tcx, keys, models, paths, owner) {
            found.push(stub);
        }
    }
    found
}

fn stub(
    tcx: TyCtxt<'_>,
    keys: &KeyBuilder<'_, '_>,
    models: &ActiveModels,
    paths: &FilePathCache,
    owner: LocalDefId,
) -> Option<RawStubFn> {
    let did = owner.to_def_id();
    let kind = tcx.def_kind(did);
    if !matches!(kind, DefKind::Fn | DefKind::AssocFn)
        || !tcx.has_typeck_results(owner)
        || tcx.def_span(did).from_expansion()
    {
        return None;
    }
    let body = tcx.hir_body_owned_by(owner);
    let has_self = kind == DefKind::AssocFn && tcx.associated_item(did).is_method();
    let params = body
        .params
        .get(usize::from(has_self)..)
        .filter(|params| !params.is_empty())?;
    let trait_impl = match fn_kind(tcx, did) {
        FnKind::FreeOrInherent => false,
        FnKind::TraitImpl => true,
        FnKind::Skip => return None,
    };
    let value = constant_body(tcx, tcx.typeck(owner), body.value, models)?;
    if is_noop_by_name(tcx, did) || is_platform_variant(tcx, owner) {
        return None;
    }
    let item = keys.key_for_def(did)?;
    let (Some(file), line, column) = paths.span_location(tcx, tcx.def_ident_span(did)?) else {
        return None;
    };

    // Only a placeholder comment tells an unfinished body from a constant that is the right
    // answer (vtable slots, protocol methods, platform fallbacks): without one, no finding.
    let hir_id = tcx.local_def_id_to_hir_id(owner);
    let marker = comments_around(tcx, tcx.hir_span_with_body(hir_id))
        .into_iter()
        .find(|line| is_placeholder_comment(line))?
        .chars()
        .take(100)
        .collect();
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

/// Classifies a function: free/inherent, trait impl, or skipped (trait default method, impl of
/// a trait method with a default body, or trait impl on a non-ADT like `()`, `!`, `u8`).
fn fn_kind(tcx: TyCtxt<'_>, did: DefId) -> FnKind {
    let Some(parent) = tcx.opt_parent(did) else {
        return FnKind::FreeOrInherent;
    };
    match tcx.def_kind(parent) {
        DefKind::Trait => FnKind::Skip,
        DefKind::Impl { of_trait: true } => {
            let Some(trait_item) = tcx.trait_item_of(did) else {
                return FnKind::Skip;
            };
            // `impl FromArgMatches for ()`, `impl Subcommand for !`: nothing to do there.
            let self_ty = tcx
                .type_of(parent)
                .instantiate_identity()
                .skip_normalization();
            if tcx.defaultness(trait_item).has_value()
                || !matches!(self_ty.peel_refs().kind(), ty::Adt(..))
            {
                return FnKind::Skip;
            }
            FnKind::TraitImpl
        }
        _ => FnKind::FreeOrInherent,
    }
}

/// The constant a function body evaluates to, ignoring `let _ = param;`, `_ = param;` and
/// logging statements; `None` when the body does anything else.
fn constant_body<'tcx>(
    tcx: TyCtxt<'tcx>,
    typeck: &'tcx TypeckResults<'tcx>,
    mut expr: &'tcx Expr<'tcx>,
    models: &ActiveModels,
) -> Option<&'tcx Expr<'tcx>> {
    loop {
        expr = match expr.kind {
            ExprKind::Block(block, None) => {
                let (last, rest) = if let Some(tail) = block.expr {
                    (tail, block.stmts)
                } else if let Some((last, rest)) = block.stmts.split_last()
                    && let StmtKind::Semi(Expr {
                        kind: ExprKind::Ret(Some(value)),
                        ..
                    }) = last.kind
                {
                    (*value, rest)
                } else {
                    return None;
                };
                if !rest.iter().all(|stmt| is_ignorable(tcx, stmt, models)) {
                    return None;
                }
                last
            }
            ExprKind::DropTemps(inner) | ExprKind::Ret(Some(inner)) => inner,
            ExprKind::Closure(closure)
                if matches!(
                    closure.kind,
                    ClosureKind::Coroutine(CoroutineKind::Desugared(
                        CoroutineDesugaring::Async,
                        CoroutineSource::Fn,
                    ))
                ) =>
            {
                tcx.hir_body(closure.body).value
            }
            _ => return is_constant(tcx, typeck, expr, Within::Bare).then_some(expr),
        };
    }
}

fn is_ignorable(tcx: TyCtxt<'_>, stmt: &hir::Stmt<'_>, models: &ActiveModels) -> bool {
    // Everything a printing or logging macro expands to, its own `let`s and items included.
    if errors::logging_macro(tcx, stmt.span, errors::LogFilter::Any, models).is_some() {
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
            errors::logging_macro(tcx, expr.span, errors::LogFilter::Any, models).is_some()
                || matches!(expr.kind, ExprKind::Block(block, None)
                    if block.expr.is_none()
                        && block.stmts.iter().all(|stmt| is_ignorable(tcx, stmt, models)))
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

/// Where a constant stands: on its own, or inside `Ok(..)`.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Within {
    Bare,
    Ok,
}

/// `Ok(())`, `Ok(x)` and bare `x` for `x` one of `Default::default()` (or `T::default()`),
/// `Vec::new()`, `vec![]`, `String::new()`, an empty `HashMap`, `BTreeMap`, `HashSet` or
/// `BTreeSet`, `Some(T::default())`, `None`, `true`, `false`, `0`, `0.0`, `json!({})` or
/// `serde_json::Value::Null`; and bare `""`.
fn is_constant<'tcx>(
    tcx: TyCtxt<'tcx>,
    typeck: &'tcx TypeckResults<'tcx>,
    expr: &'tcx Expr<'tcx>,
    within: Within,
) -> bool {
    let in_ok = within == Within::Ok;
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
                        !in_ok && is_constant(tcx, typeck, inner, Within::Ok)
                    } else if tcx.is_lang_item(variant, LangItem::OptionSome)
                        || is_json_value(tcx, ctor, "Object")
                    {
                        // `Some(T::default())`, `json!({})`: an empty value, never a literal.
                        matches!(inner.kind, ExprKind::Call(_, []))
                            && is_constant(tcx, typeck, inner, within)
                    } else {
                        false
                    }
                }
                _ => false,
            }
        }
        ExprKind::Block(block, None) if block.stmts.is_empty() => block
            .expr
            .is_some_and(|inner| is_constant(tcx, typeck, inner, within)),
        ExprKind::DropTemps(inner) => is_constant(tcx, typeck, inner, within),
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
    if is_noop_name(tcx.item_name(did).as_str()) {
        return true;
    }
    if let Some(parent) = tcx.opt_parent(did)
        && matches!(tcx.def_kind(parent), DefKind::Impl { .. })
    {
        let self_ty = tcx
            .type_of(parent)
            .instantiate_identity()
            .skip_normalization();
        if let ty::Adt(adt, _) = self_ty.peel_refs().kind()
            && is_noop_name(tcx.item_name(adt.did()).as_str())
        {
            return true;
        }
        if let Some(trait_ref) = tcx.impl_opt_trait_ref(parent)
            && is_noop_name(tcx.item_name(trait_ref.skip_binder().def_id).as_str())
        {
            return true;
        }
    }
    false
}

/// `NoopSink`, `NoOpSink`, `null_writer`, `MockStore`: split into lowercase words without
/// allocating a `Vec<String>`.
fn is_noop_name(name: &str) -> bool {
    let mut current = String::new();
    let mut prev_was_no = false;
    let mut previous_lower = false;
    let check_word = |word: &mut String, prev_was_no: &mut bool| -> bool {
        if word.is_empty() {
            return false;
        }
        let hit = NOOP_WORDS.contains(&word.as_str()) || (*prev_was_no && word == "op");
        *prev_was_no = word == "no";
        word.clear();
        hit
    };
    for ch in name.chars() {
        if (ch == '_' || (ch.is_uppercase() && previous_lower))
            && check_word(&mut current, &mut prev_was_no)
        {
            return true;
        }
        previous_lower = ch.is_lowercase() || ch.is_ascii_digit();
        if ch != '_' {
            current.extend(ch.to_lowercase());
        }
    }
    check_word(&mut current, &mut prev_was_no)
}

/// A function that is one variant of several picked by `cfg` (on it, its `impl` or a module
/// above it): a platform variant (`#[cfg(windows)]`, `#[cfg(not(unix))]`,
/// `#[cfg(target_os = "linux")]`) or the fallback for a cfg that is off
/// (`#[cfg(not(feature = "tls"))]`), whose counterpart under the opposite cfg does the work.
/// A plain feature gate (`#[cfg(feature = "tls")]`) does not count: it compiles the one
/// implementation there is.
fn is_platform_variant(tcx: TyCtxt<'_>, owner: LocalDefId) -> bool {
    std::iter::successors(Some(owner), |&local| tcx.opt_local_parent(local)).any(|local| {
        tcx.hir_attrs(tcx.local_def_id_to_hir_id(local))
            .iter()
            .any(|attr| match attr {
                Attribute::Parsed(AttributeKind::CfgTrace(entries)) => entries
                    .iter()
                    .any(|(entry, _)| names_target(entry) || is_fallback(entry)),
                _ => false,
            })
    })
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
    let mut words: Vec<String> = Vec::new();
    let mut rest = line;
    while let Some(start) = rest.find(is_word_char) {
        let word_len = rest[start..]
            .find(|ch: char| !is_word_char(ch))
            .unwrap_or(rest.len() - start);
        let word = &rest[start..start + word_len];
        rest = &rest[start + word_len..];
        let lower = word.to_lowercase();
        if matches!(word, "TODO" | "FIXME")
            || (matches!(lower.as_str(), "todo" | "fixme") && rest.starts_with(':'))
        {
            return true;
        }
        words.push(lower);
    }
    let has = |phrase: &[&str]| words.windows(phrase.len()).any(|window| window == phrase);
    MARKERS.iter().any(|phrase| has(phrase))
        || (has(&["in", "production"]) && PRODUCTION_MODALS.iter().any(|modal| has(&[modal])))
}

fn is_word_char(ch: char) -> bool {
    ch.is_alphanumeric() || ch == '_'
}

/// The comments inside `span` and in the comment and attribute lines right above it, one
/// trimmed line each, lexed with `rustc_lexer` so URLs in string literals never count as comments.
fn comments_around(tcx: TyCtxt<'_>, span: Span) -> Vec<String> {
    let source_map = tcx.sess.source_map();
    let span = span.source_callsite();
    let lo = source_map.lookup_char_pos(span.lo());
    let hi = source_map.lookup_char_pos(span.hi());
    if lo.file.src.is_none() {
        return Vec::new();
    }
    let mut first = lo.line.saturating_sub(1);
    let mut in_block = false;
    while let Some(above) = first.checked_sub(1).and_then(|at| lo.file.get_line(at)) {
        let trimmed = above.trim();
        if in_block {
            first -= 1;
            if trimmed.contains("/*") {
                in_block = false;
            }
            continue;
        }
        if trimmed.ends_with("*/") && !trimmed.starts_with("/*") {
            in_block = true;
            first -= 1;
        } else if trimmed.starts_with("//")
            || trimmed.starts_with("#[")
            || trimmed.starts_with("/*")
            || trimmed.starts_with('*')
        {
            first -= 1;
        } else {
            break;
        }
    }
    let mut chunk = String::new();
    for at in first..hi.line {
        if let Some(line) = lo.file.get_line(at) {
            chunk.push_str(&line);
            chunk.push('\n');
        }
    }
    let mut out = Vec::new();
    let mut offset = 0usize;
    for token in rustc_lexer::tokenize(&chunk, FrontmatterAllowed::No) {
        let len = usize::try_from(token.len).unwrap_or(0);
        let end = offset + len;
        let slice = chunk.get(offset..end).unwrap_or("");
        offset = end;
        match token.kind {
            TokenKind::LineComment { .. } => {
                let text = slice.trim_start_matches(['/', '!']).trim();
                if !text.is_empty() {
                    out.push(text.to_owned());
                }
            }
            TokenKind::BlockComment { terminated, .. } => {
                let inner = slice.strip_prefix("/*").unwrap_or(slice);
                let inner = if terminated {
                    inner.strip_suffix("*/").unwrap_or(inner)
                } else {
                    inner
                };
                for line in inner.lines() {
                    let text = line.trim().trim_start_matches(['*', '!', '/']).trim();
                    if !text.is_empty() {
                        out.push(text.to_owned());
                    }
                }
            }
            _ => {}
        }
    }
    out
}

fn collapse(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for word in text.split_whitespace() {
        if !out.is_empty() {
            out.push(' ');
        }
        out.push_str(word);
    }
    out
}
