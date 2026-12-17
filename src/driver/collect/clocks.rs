use std::collections::{BTreeMap, BTreeSet, HashSet};

use rustc_hir::def::Res;
use rustc_hir::{Expr, ExprKind, HirId, QPath};

use korsai::wire::{
    CanonicalKey, ClockContextKind, CrateFacts, RawClock, RawClockContext, RawDispatch,
    RawEnvGateCall,
};

use crate::clock::{self, Clock, EnvGate};
use crate::collect::panics::resolve_workspace_dispatch;
use crate::walk::scan::{self, CrateScan};
use crate::walk::sites::Site;
use crate::walk::{Call, Collector, Cx, FnOwner, Function};

/// A call that keeps or reads time in a test unit, before whole-program analysis resolves
/// paused clocks and skipped tests across the workspace call graph.
struct Timed {
    call: String,
    clock: Clock,
    site: Site,
    module: Vec<String>,
    holder: Option<CanonicalKey>,
    in_test: bool,
}

/// Collects test-side clock calls (in test units) and per-function clock contexts
/// (`Paused`, `SkippedTest`, `RealIo`, `WallClock`) across all units.
pub struct Clocks<'a> {
    scan: &'a CrateScan,
    test_unit: bool,
    timed: Vec<Timed>,
    /// A pause outside any item covers only clocks outside any item.
    paused_loose: bool,
    /// Per-function context facts, keyed by `(holder, kind)` with the smallest call name.
    contexts: BTreeMap<(CanonicalKey, ClockContextKind), String>,
    /// `(test, helper)` pairs where `test` returns early on a workspace helper call.
    env_gate_calls: BTreeSet<(CanonicalKey, CanonicalKey)>,
    /// Holders that assert on an elapsed-time measurement outside a bounded poll loop.
    measured: BTreeSet<Option<CanonicalKey>>,
    /// Locals holding an elapsed-time measurement, until an assertion reads them.
    measured_locals: HashSet<HirId>,
    /// Resolved workspace trait dispatches in test units, so `time-in-test` propagates
    /// paused/skipped/real-I/O context into trait-impl test helpers.
    dispatches: Vec<RawDispatch>,
}

impl<'a> Clocks<'a> {
    pub fn new(scan: &'a CrateScan, test_unit: bool) -> Clocks<'a> {
        Clocks {
            scan,
            test_unit,
            timed: Vec::new(),
            paused_loose: false,
            contexts: BTreeMap::new(),
            env_gate_calls: BTreeSet::new(),
            measured: BTreeSet::new(),
            measured_locals: HashSet::new(),
            dispatches: Vec::new(),
        }
    }

    fn record_context(&mut self, holder: CanonicalKey, kind: ClockContextKind, call: String) {
        self.contexts
            .entry((holder, kind))
            .and_modify(|existing| {
                if call < *existing {
                    existing.clone_from(&call);
                }
            })
            .or_insert(call);
    }
}

impl<'tcx> Collector<'tcx> for Clocks<'_> {
    fn function(&mut self, cx: &mut Cx<'_, 'tcx>, function: &Function<'_, 'tcx>) {
        let Some(key) = function.key else {
            return;
        };
        let is_test =
            function.owner == FnOwner::Free && scan::is_test_fn(cx.tcx, self.scan, function.def_id);
        if !is_test
            && cx.tcx.has_typeck_results(function.def_id)
            && let Some(kind) = clock::env_gate_helper(
                cx.tcx,
                cx.tcx.typeck(function.def_id),
                function.def_id,
                function.body,
            )
        {
            self.record_context(key.clone(), kind, String::new());
        }
        if !self.test_unit {
            return;
        }
        if function.owner == FnOwner::Free {
            if clock::starts_paused_attr(
                cx.tcx
                    .hir_attrs(cx.tcx.local_def_id_to_hir_id(function.def_id)),
            ) || scan::has_paused_test_macro(
                cx.tcx,
                function.def_id,
                function.body.value.span,
                cx.models,
            ) {
                self.record_context(key.clone(), ClockContextKind::Paused, String::new());
            }
            if self.scan.ignored_test_fns.contains(&function.def_id) {
                self.record_context(key.clone(), ClockContextKind::SkippedTest, String::new());
                return;
            }
        }
        if cx.tcx.has_typeck_results(function.def_id) {
            let typeck = cx.tcx.typeck(function.def_id);
            match clock::env_gate(cx.tcx, cx.keys, typeck, function.body) {
                EnvGate::Direct => {
                    self.record_context(key.clone(), ClockContextKind::SkippedTest, String::new());
                }
                EnvGate::Helpers(helpers) => {
                    for helper in helpers {
                        self.env_gate_calls.insert((key.clone(), helper));
                    }
                }
            }
        }
    }

    fn expr(&mut self, cx: &mut Cx<'_, 'tcx>, expr: &'tcx Expr<'tcx>) {
        if !self.test_unit {
            return;
        }
        if let ExprKind::Path(QPath::Resolved(None, path)) = expr.kind
            && let Res::Local(binding) = path.res
            && self.measured_locals.contains(&binding)
            && clock::in_assertion(cx.tcx, expr.hir_id)
            && !cx.scope.typeck_of(expr.hir_id).is_some_and(|typeck| {
                clock::in_bounded_poll_loop(cx.tcx, typeck, expr.hir_id, cx.models)
            })
        {
            self.measured.insert(cx.scope.holder());
        }
    }

    fn call(&mut self, cx: &mut Cx<'_, 'tcx>, call: &Call<'tcx>) {
        let typeck = cx.scope.typeck_of(call.expr.hir_id);
        let checked_time = if let Some(io) =
            clock::real_io_call(cx.tcx, typeck, call.def_id, call.expr, cx.models)
        {
            if let Some(holder) = cx.scope.holder() {
                self.record_context(holder, ClockContextKind::RealIo, io);
            }
            None
        } else {
            let found = clock::keeping_time(cx.tcx, typeck, call.def_id, call.expr, cx.models);
            if let Some((ref name, Clock::Now)) = found
                && !name.starts_with("tokio::")
                && let Some(holder) = cx.scope.holder()
            {
                self.record_context(holder, ClockContextKind::WallClock, name.clone());
            }
            Some(found)
        };
        if !self.test_unit {
            return;
        }
        if let Some(holder) = cx.scope.holder()
            && let Some(callee) = resolve_workspace_dispatch(cx, call)
            && let Some(callee) = cx.keys.key_for_def(callee)
        {
            self.dispatches.push(RawDispatch { holder, callee });
        }
        if clock::is_tokio_start_paused_true(cx.tcx, call.def_id, call.args) {
            match cx.scope.holder() {
                Some(holder) => {
                    self.record_context(holder, ClockContextKind::Paused, String::new());
                }
                None => self.paused_loose = true,
            }
            return;
        }
        if clock::is_measurement(cx.tcx, call.def_id, call.args, cx.models) {
            if typeck.is_some_and(|typeck| {
                clock::in_bounded_poll_loop(cx.tcx, typeck, call.expr.hir_id, cx.models)
            }) {
                return;
            }
            if clock::in_assertion(cx.tcx, call.expr.hir_id) {
                self.measured.insert(cx.scope.holder());
            } else if let Some(binding) = clock::measured_binding(cx.tcx, call.expr.hir_id) {
                self.measured_locals.insert(binding);
            }
            return;
        }
        let Some((name, clock)) = checked_time.unwrap_or_else(|| {
            clock::keeping_time(cx.tcx, typeck, call.def_id, call.expr, cx.models)
        }) else {
            return;
        };
        if clock == Clock::Fake {
            match cx.scope.holder() {
                Some(holder) => {
                    self.record_context(holder, ClockContextKind::Paused, String::new());
                }
                None => self.paused_loose = true,
            }
            return;
        }
        if cx.sites.written_by_another_package(call.span) || clock::waits_zero(call.args) {
            return;
        }
        if clock == Clock::Sleep
            && typeck.is_some_and(|typeck| {
                clock::in_bounded_poll_loop(cx.tcx, typeck, call.expr.hir_id, cx.models)
            })
        {
            return;
        }
        // From the callee to the closing parenthesis.
        let Some(site) = cx.position(call.span.to(call.expr.span)) else {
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
            paused_loose,
            contexts,
            env_gate_calls,
            measured,
            dispatches,
            ..
        } = *self;
        facts.dispatches.extend(dispatches);
        facts.clock_contexts = contexts
            .into_iter()
            .map(|((holder, kind), call)| RawClockContext { holder, kind, call })
            .collect();
        facts.env_gate_calls = env_gate_calls
            .into_iter()
            .map(|(test, helper)| RawEnvGateCall { test, helper })
            .collect();
        if timed.is_empty() {
            return;
        }
        let mut clocks = Vec::new();
        for timed in timed {
            // A pause outside any item covers loose Tokio / MadSim clocks in this unit.
            let on_loose_paused_clock = timed.holder.is_none()
                && paused_loose
                && (timed.call.starts_with("tokio::time::")
                    || timed.call.starts_with("madsim::time::")
                    || timed.call.starts_with("madsim_tokio::time::"));
            // Sleeping synchronizes on real time; a timestamp only matters when a test
            // asserts on a measurement (`assert!(start.elapsed() < ..)`).
            let flaky = match timed.clock {
                Clock::Sleep => true,
                Clock::Now => measured.contains(&timed.holder),
                Clock::Fake => false,
            };
            if flaky && !on_loose_paused_clock {
                clocks.push(RawClock {
                    file: timed.site.file,
                    line: timed.site.line,
                    column: timed.site.column,
                    end: timed.site.end,
                    module: timed.module,
                    holder: timed.holder,
                    call: timed.call,
                    in_test: timed.in_test,
                    is_now: timed.clock == Clock::Now,
                });
            }
        }
        facts.clocks = clocks;
    }
}
