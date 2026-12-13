use rustc_ast::LitKind;
use rustc_ast::token::TokenKind;
use rustc_ast::tokenstream::TokenTree;
use rustc_attr_ir::{AttrArgs, Attribute};
use rustc_hir::def::DefKind;
use rustc_hir::def_id::DefId;
use rustc_hir::{Expr, ExprKind, HirId, Node, PatKind, QPath};
use rustc_middle::ty::{self, TyCtxt};
use rustc_span::{ExpnKind, MacroKind, Span};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Clock {
    /// A real wait: the test synchronizes on wall-clock time.
    Sleep,
    /// A real timestamp: flaky only when a measurement from it is asserted on.
    Now,
    /// `tokio::time::pause` / `advance`: Tokio's clock is fake from here on.
    Fake,
}

const TABLE: &[(&str, Clock)] = &[
    ("std::thread::sleep", Clock::Sleep),
    ("std::thread::sleep_ms", Clock::Sleep),
    ("std::thread::park_timeout", Clock::Sleep),
    ("std::time::Instant::now", Clock::Now),
    ("std::time::SystemTime::now", Clock::Now),
    ("tokio::time::sleep", Clock::Sleep),
    ("tokio::time::sleep_until", Clock::Sleep),
    ("tokio::time::interval", Clock::Sleep),
    ("tokio::time::interval_at", Clock::Sleep),
    ("tokio::time::Instant::now", Clock::Now),
    ("async_std::task::sleep", Clock::Sleep),
    ("chrono::Utc::now", Clock::Now),
    ("chrono::Local::now", Clock::Now),
    ("tokio::time::pause", Clock::Fake),
    ("tokio::time::advance", Clock::Fake),
];

pub fn keeping_time(tcx: TyCtxt<'_>, def_id: DefId) -> Option<(&'static str, Clock)> {
    let krate = tcx.crate_name(def_id.krate).as_str().to_owned();
    let fn_name = tcx.item_name(def_id).as_str().to_owned();
    let owner = match tcx.opt_parent(def_id) {
        Some(parent) if matches!(tcx.def_kind(parent), DefKind::Impl { .. }) => {
            let self_ty = tcx.type_of(parent).instantiate_identity().skip_normalization();
            match self_ty.kind() {
                ty::Adt(adt, _) => Some(tcx.item_name(adt.did()).as_str().to_owned()),
                _ => None,
            }
        }
        _ => None,
    };
    let mut path = Vec::new();
    let mut cursor = tcx.opt_parent(def_id);
    while let Some(parent) = cursor {
        if matches!(tcx.def_kind(parent), DefKind::Mod) && !parent.is_crate_root() {
            path.push(tcx.item_name(parent).as_str().to_owned());
        }
        cursor = tcx.opt_parent(parent);
    }
    path.reverse();

    TABLE.iter().copied().find(|(call, _)| {
        let segments: Vec<&str> = call.split("::").collect();
        let [first, middle @ .., last] = segments.as_slice() else {
            return false;
        };
        let (modules, ty_name) = match middle {
            [modules @ .., ty_name] if ty_name.starts_with(char::is_uppercase) => {
                (modules, Some(*ty_name))
            }
            _ => (middle, None),
        };
        *first == krate
            && *last == fn_name
            && owner.as_deref() == ty_name
            && is_subsequence(modules, &path)
    })
}

pub fn is_tokio_start_paused_true<'tcx>(
    tcx: TyCtxt<'tcx>,
    def_id: DefId,
    args: &[Expr<'tcx>],
) -> bool {
    if tcx.crate_name(def_id.krate).as_str() != "tokio"
        || tcx.item_name(def_id).as_str() != "start_paused"
    {
        return false;
    }
    matches!(
        args.first().map(|arg| &arg.kind),
        Some(ExprKind::Lit(lit)) if matches!(lit.node, LitKind::Bool(true))
    )
}

/// `start.elapsed()` or `later.duration_since(start)` on a std or Tokio clock (a
/// `duration_since(UNIX_EPOCH)` timestamp is a nonce, not a measurement).
pub fn is_measurement(tcx: TyCtxt<'_>, def_id: DefId, args: &[Expr<'_>]) -> bool {
    if !matches!(tcx.crate_name(def_id.krate).as_str(), "std" | "tokio") {
        return false;
    }
    match tcx.item_name(def_id).as_str() {
        "elapsed" => true,
        "duration_since" | "checked_duration_since" | "saturating_duration_since" => {
            !args.first().is_some_and(references_unix_epoch)
        }
        _ => false,
    }
}

/// Whether the expression sits inside an `assert!`-family macro (`assert_eq!`,
/// `debug_assert!`, `pretty_assertions::assert_eq!`, ...).
pub fn in_assertion(tcx: TyCtxt<'_>, hir_id: HirId) -> bool {
    for (_, node) in tcx.hir_parent_iter(hir_id).take(24) {
        match node {
            Node::Expr(expr) if from_assert_macro(expr.span) => return true,
            Node::Item(_) | Node::ImplItem(_) | Node::TraitItem(_) => return false,
            _ => {}
        }
    }
    false
}

fn from_assert_macro(mut span: Span) -> bool {
    for _ in 0..8 {
        if !span.from_expansion() {
            return false;
        }
        let expn = span.ctxt().outer_expn_data();
        if let ExpnKind::Macro(MacroKind::Bang, name) = expn.kind
            && (name.as_str().starts_with("assert") || name.as_str().starts_with("debug_assert"))
        {
            return true;
        }
        span = expn.call_site;
    }
    false
}

/// The local a measurement is stored in: `let took = start.elapsed().as_millis();`.
pub fn measured_binding(tcx: TyCtxt<'_>, hir_id: HirId) -> Option<HirId> {
    for (_, node) in tcx.hir_parent_iter(hir_id).take(8) {
        match node {
            Node::Expr(_) => {}
            Node::LetStmt(local) => {
                return match local.pat.kind {
                    PatKind::Binding(_, binding, _, None) => Some(binding),
                    _ => None,
                };
            }
            _ => return None,
        }
    }
    None
}

fn references_unix_epoch(expr: &Expr<'_>) -> bool {
    match &expr.kind {
        ExprKind::Path(qpath) => last_segment_name(qpath) == Some("UNIX_EPOCH"),
        ExprKind::AddrOf(_, _, inner) | ExprKind::DropTemps(inner) => references_unix_epoch(inner),
        _ => false,
    }
}

pub fn waits_zero(args: &[Expr<'_>]) -> bool {
    args.last().is_some_and(written_zero)
}

fn written_zero(expr: &Expr<'_>) -> bool {
    match &expr.kind {
        ExprKind::Lit(lit) => match lit.node {
            LitKind::Int(val, _) => val.get() == 0,
            LitKind::Float(sym, _) => {
                let s = sym.as_str().replace('_', "");
                s.contains('0') && s.chars().all(|c| c == '0' || c == '.')
            }
            _ => false,
        },
        ExprKind::Path(qpath) => last_segment_name(qpath)
            .is_some_and(|name| matches!(name, "ZERO" | "zero")),
        ExprKind::Field(_, ident) => matches!(ident.as_str(), "ZERO" | "zero"),
        ExprKind::Call(_, args) => matches!(args, [only] if written_zero(only)),
        ExprKind::DropTemps(inner) => written_zero(inner),
        _ => false,
    }
}

fn last_segment_name<'a>(qpath: &'a QPath<'a>) -> Option<&'a str> {
    match qpath {
        QPath::Resolved(_, path) => path.segments.last().map(|s| s.ident.as_str()),
        QPath::TypeRelative(_, seg) => Some(seg.ident.as_str()),
    }
}

fn is_subsequence(wanted: &[&str], path: &[String]) -> bool {
    let mut iter = path.iter();
    wanted.iter().all(|segment| iter.any(|part| part == segment))
}

/// `#[tokio::test(start_paused = true)]` (or any `#[...::test(..)]` with that argument), read
/// from the attribute's tokens.
pub fn starts_paused_attr(attrs: &[Attribute]) -> bool {
    attrs.iter().any(|attr| {
        let Attribute::Tool { item, .. } = attr else {
            return false;
        };
        let is_test = item
            .path
            .segments
            .last()
            .is_some_and(|seg| seg.as_str() == "test");
        let AttrArgs::Delimited(args) = &item.args else {
            return false;
        };
        let tokens: Vec<&TokenKind> = args
            .tokens
            .iter()
            .filter_map(|tree| match tree {
                TokenTree::Token(token, _) => Some(&token.kind),
                TokenTree::Delimited(..) => None,
            })
            .collect();
        is_test
            && tokens.windows(3).any(|window| {
                matches!(
                    window,
                    [TokenKind::Ident(key, _), TokenKind::Eq, TokenKind::Ident(value, _)]
                        if key.as_str() == "start_paused" && value.as_str() == "true"
                )
            })
    })
}
