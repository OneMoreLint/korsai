use std::collections::{BTreeSet, HashMap, HashSet};

use rustc_ast::LitKind;
use rustc_ast::token::TokenKind;
use rustc_ast::tokenstream::TokenTree;
use rustc_attr_ir::{AttrArgs, Attribute};
use rustc_hir::def::Res;
use rustc_hir::def_id::DefId;
use rustc_hir::{Expr, ExprKind, HirId, Node, PatKind, QPath};
use rustc_middle::ty::TyCtxt;
use rustc_span::{ExpnKind, MacroKind, Span};

use korsai::wire::{CanonicalKey, CrateFacts, RawClock, Role};

use super::paths;
use super::sites::Site;
use super::walk::{Call, Collector, Cx, FnOwner, Function};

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
    paths::lookup(tcx, def_id, TABLE, |(path, _)| path).copied()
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

/// A call that keeps or reads time, before it is known whether the test's clock is paused.
struct Timed {
    call: &'static str,
    clock: Clock,
    site: Site,
    module: Vec<String>,
    holder: Option<CanonicalKey>,
    in_test: bool,
}

/// Tests that wait on or measure the real clock. Finishes after the items and references,
/// which tell which tests run on a paused Tokio clock.
pub struct Clocks {
    /// Clocks matter in test code only: a test target or the `--test` build, not a bench.
    enabled: bool,
    timed: Vec<Timed>,
    /// Holders that pause Tokio's clock: `None` for a pause outside any item.
    paused: Vec<Option<CanonicalKey>>,
    /// Holders that assert on an elapsed-time measurement.
    measured: BTreeSet<Option<CanonicalKey>>,
    /// Locals holding an elapsed-time measurement, until an assertion reads them.
    measured_locals: HashSet<HirId>,
}

impl Clocks {
    pub fn new(role: Role, is_test_harness: bool) -> Clocks {
        Clocks {
            enabled: role == Role::Test || (role == Role::Normal && is_test_harness),
            timed: Vec::new(),
            paused: Vec::new(),
            measured: BTreeSet::new(),
            measured_locals: HashSet::new(),
        }
    }
}

impl<'tcx> Collector<'tcx> for Clocks {
    fn function(&mut self, cx: &mut Cx<'_, 'tcx>, function: &Function<'_, 'tcx>) {
        if function.owner == FnOwner::Free
            && let Some(key) = function.key
            && starts_paused_attr(cx.tcx.hir_attrs(cx.tcx.local_def_id_to_hir_id(function.def_id)))
        {
            self.paused.push(Some(key.clone()));
        }
    }

    fn expr(&mut self, cx: &mut Cx<'_, 'tcx>, expr: &'tcx Expr<'tcx>) {
        if let ExprKind::Path(QPath::Resolved(None, path)) = expr.kind
            && let Res::Local(binding) = path.res
            && self.measured_locals.contains(&binding)
            && in_assertion(cx.tcx, expr.hir_id)
        {
            self.measured.insert(cx.scope.holder());
        }
    }

    fn call(&mut self, cx: &mut Cx<'_, 'tcx>, call: &Call<'tcx>) {
        if !self.enabled || cx.keys.is_workspace_def(call.def_id) {
            return;
        }
        if is_tokio_start_paused_true(cx.tcx, call.def_id, call.args) {
            self.paused.push(cx.scope.holder());
            return;
        }
        if is_measurement(cx.tcx, call.def_id, call.args) {
            if in_assertion(cx.tcx, call.expr.hir_id) {
                self.measured.insert(cx.scope.holder());
            } else if let Some(binding) = measured_binding(cx.tcx, call.expr.hir_id) {
                self.measured_locals.insert(binding);
            }
            return;
        }
        if cx.sites.written_by_another_package(call.span) {
            return;
        }
        let Some((name, clock)) = keeping_time(cx.tcx, call.def_id) else {
            return;
        };
        if waits_zero(call.args) {
            return;
        }
        let Some(site) = cx.sites.position(call.span, cx.scope) else {
            return;
        };
        self.timed.push(Timed {
            call: name,
            clock,
            site,
            module: cx.scope.module(),
            holder: cx.scope.holder(),
            in_test: cx.scope.test,
        });
    }

    fn finish(self: Box<Self>, facts: &mut CrateFacts) {
        let Clocks {
            timed,
            paused: pausing_holders,
            measured,
            ..
        } = *self;
        let parents: HashMap<&CanonicalKey, Option<&CanonicalKey>> = facts
            .items
            .iter()
            .map(|item| (&item.key, item.parent.as_ref()))
            .collect();
        let mut paused: BTreeSet<CanonicalKey> = BTreeSet::new();
        // A pause outside any item covers only clocks outside any item, not the whole crate.
        let mut paused_loose = false;
        let fakes = timed
            .iter()
            .filter(|timed| timed.clock == Clock::Fake)
            .map(|timed| timed.holder.clone())
            .chain(pausing_holders);
        for fake in fakes {
            match fake {
                Some(holder) => {
                    paused.insert(holder);
                }
                None => paused_loose = true,
            }
        }
        // A test that calls a helper which pauses the clock runs paused too.
        for _ in 0..3 {
            let callers: Vec<CanonicalKey> = facts
                .references
                .iter()
                .filter(|reference| paused.contains(&reference.item))
                .filter_map(|reference| reference.holder.clone())
                .filter(|holder| !paused.contains(holder))
                .collect();
            if callers.is_empty() {
                break;
            }
            paused.extend(callers);
        }

        let mut clocks = Vec::new();
        for timed in timed {
            // Pausing fakes Tokio's clock only: `std::thread::sleep` still waits.
            let on_paused_clock = timed.call.starts_with("tokio::time::")
                && match &timed.holder {
                    Some(holder) => paused.iter().any(|fake| is_inside(&parents, holder, fake)),
                    None => paused_loose,
                };
            // Sleeping synchronizes on real time; a timestamp only matters when a test
            // asserts on a measurement (`assert!(start.elapsed() < ..)`).
            let flaky = match timed.clock {
                Clock::Sleep => true,
                Clock::Now => measured.contains(&timed.holder),
                Clock::Fake => false,
            };
            if flaky && !on_paused_clock {
                clocks.push(RawClock {
                    file: timed.site.file,
                    line: timed.site.line,
                    column: timed.site.column,
                    module: timed.module,
                    holder: timed.holder,
                    call: timed.call.to_owned(),
                    in_test: timed.in_test,
                });
            }
        }
        facts.clocks = clocks;
    }
}

/// Whether `item` is `outer` or defined in it (a method of a paused test's impl, say).
fn is_inside(
    parents: &HashMap<&CanonicalKey, Option<&CanonicalKey>>,
    item: &CanonicalKey,
    outer: &CanonicalKey,
) -> bool {
    let mut current = Some(item);
    for _ in 0..16 {
        let Some(key) = current else {
            break;
        };
        if key == outer {
            return true;
        }
        current = parents.get(key).copied().flatten();
    }
    false
}
