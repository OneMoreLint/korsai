use std::collections::{BTreeSet, HashMap, HashSet};

use rustc_hir::def::Res;
use rustc_hir::{Expr, ExprKind, HirId, QPath};

use korsai::wire::{CanonicalKey, CrateFacts, RawClock, Role};

use crate::clock::{self, Clock};
use crate::walk::sites::Site;
use crate::walk::{Call, Collector, Cx, FnOwner, Function};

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
            && clock::starts_paused_attr(
                cx.tcx
                    .hir_attrs(cx.tcx.local_def_id_to_hir_id(function.def_id)),
            )
        {
            self.paused.push(Some(key.clone()));
        }
    }

    fn expr(&mut self, cx: &mut Cx<'_, 'tcx>, expr: &'tcx Expr<'tcx>) {
        if let ExprKind::Path(QPath::Resolved(None, path)) = expr.kind
            && let Res::Local(binding) = path.res
            && self.measured_locals.contains(&binding)
            && clock::in_assertion(cx.tcx, expr.hir_id)
        {
            self.measured.insert(cx.scope.holder());
        }
    }

    fn call(&mut self, cx: &mut Cx<'_, 'tcx>, call: &Call<'tcx>) {
        if !self.enabled || cx.keys.is_workspace_def(call.def_id) {
            return;
        }
        if clock::is_tokio_start_paused_true(cx.tcx, call.def_id, call.args) {
            self.paused.push(cx.scope.holder());
            return;
        }
        if clock::is_measurement(cx.tcx, call.def_id, call.args) {
            if clock::in_assertion(cx.tcx, call.expr.hir_id) {
                self.measured.insert(cx.scope.holder());
            } else if let Some(binding) = clock::measured_binding(cx.tcx, call.expr.hir_id) {
                self.measured_locals.insert(binding);
            }
            return;
        }
        if cx.sites.written_by_another_package(call.span) {
            return;
        }
        let Some((name, clock)) = clock::keeping_time(cx.tcx, call.def_id) else {
            return;
        };
        if clock::waits_zero(call.args) {
            return;
        }
        let Some(site) = cx.position(call.span) else {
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
