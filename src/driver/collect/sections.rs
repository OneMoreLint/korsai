use std::collections::BTreeSet;

use rustc_hir::{Expr, ExprKind, Pat};
use rustc_span::Span;

use korsai::wire::{CanonicalKey, CrateFacts, RawLockSection, WireLock, WireSection, WireSpan};

use crate::paths;
use crate::sections::{self, ACQUIRING, Blocker, Callees, Lock, Outcome};
use crate::walk::{Call, Collector, Cx};

/// Acquisitions of standard library locks in production code, and the code under each guard.
#[derive(Default)]
pub struct LockSections {
    sections: Vec<RawLockSection>,
    known: Callees,
}

impl LockSections {
    fn push(&mut self, cx: &mut Cx<'_, '_>, span: Span, outcome: Outcome) {
        let Some(site) = cx.position(span) else {
            return;
        };
        let same_file = |cx: &mut Cx<'_, '_>, span: Span| {
            cx.position(span)
                .filter(|other| other.file == site.file)
                .map(|other| WireSpan {
                    line: other.line,
                    column: other.column,
                    end: other.end,
                })
        };
        let unwrapped_at = outcome
            .unwrapped
            .and_then(|(method, call)| same_file(cx, method.to(call)));
        let scope = outcome.scope.and_then(|(first, last)| {
            let from = same_file(cx, first)?;
            let to = same_file(cx, last)?;
            Some(WireSpan {
                line: from.line,
                column: from.column,
                end: to.end,
            })
        });
        let mut blocker = outcome.blocker;
        if blocker.is_none() && outcome.scope.is_some() && scope.is_none() {
            blocker = Some(Blocker {
                reason: "the code under the guard is spread over several files".to_owned(),
                span,
            });
        }
        let mut callees = BTreeSet::new();
        for did in outcome.callees {
            match cx.keys.key_for_def(did) {
                Some(key) => {
                    callees.insert(key);
                }
                None if blocker.is_none() => {
                    blocker = Some(Blocker {
                        reason: "a callee that has no key".to_owned(),
                        span,
                    });
                }
                None => {}
            }
        }
        let callees: Vec<CanonicalKey> = callees.into_iter().collect();
        let lock = match outcome.lock {
            Lock::Field { field, name, data } => match cx.keys.key_for_def(field) {
                Some(field) => WireLock::Field { field, name, data },
                None => WireLock::Opaque {
                    reason: "the field of the lock has no key".to_owned(),
                },
            },
            Lock::Opaque(reason) => WireLock::Opaque { reason },
        };
        let verdict = match blocker {
            None => WireSection::Clean { callees },
            Some(blocker) => WireSection::Unknown {
                at: cx.position(blocker.span).map_or_else(
                    || format!("{}:{}", site.file, site.line),
                    |at| format!("{}:{}", at.file, at.line),
                ),
                reason: blocker.reason,
                callees,
            },
        };
        self.sections.push(RawLockSection {
            file: site.file.clone(),
            line: site.line,
            column: site.column,
            end: site.end,
            module: cx.scope.module(),
            holder: cx.scope.holder(),
            lock,
            unwrapped_at,
            scope,
            verdict,
        });
    }

    fn unseen(&mut self, cx: &mut Cx<'_, '_>, span: Span, reason: &str, lock: Lock) {
        self.push(
            cx,
            span,
            Outcome {
                lock,
                unwrapped: None,
                scope: None,
                blocker: Some(Blocker {
                    reason: reason.to_owned(),
                    span,
                }),
                callees: Vec::new(),
            },
        );
    }
}

impl<'tcx> Collector<'tcx> for LockSections {
    fn call(&mut self, cx: &mut Cx<'_, 'tcx>, call: &Call<'tcx>) {
        if cx.scope.test || paths::lookup(cx.tcx, call.def_id, &ACQUIRING, |path| *path).is_none() {
            return;
        }
        let span = call.span.to(call.expr.span);
        let Some(typeck) = cx.scope.typeck_of(call.expr.hir_id) else {
            self.unseen(
                cx,
                span,
                "the acquisition has no type information",
                Lock::Opaque("the acquisition has no type information".to_owned()),
            );
            return;
        };
        let outcome = sections::acquisition(cx.tcx, cx.keys, typeck, &mut self.known, call.expr);
        self.push(cx, span, outcome);
    }

    fn expr(&mut self, cx: &mut Cx<'_, 'tcx>, expr: &'tcx Expr<'tcx>) {
        if cx.scope.test || !matches!(expr.kind, ExprKind::Field(..)) {
            return;
        }
        let Some(typeck) = cx.scope.typeck_of(expr.hir_id) else {
            return;
        };
        if !sections::escapes(cx.tcx, typeck, expr) {
            return;
        }
        if let lock @ Lock::Field { .. } = sections::identity(cx.tcx, cx.keys, typeck, expr) {
            self.unseen(
                cx,
                expr.span,
                "the lock is used other than by taking its guard: its address is taken, or it is moved or passed on",
                lock,
            );
        }
    }

    fn pat(&mut self, cx: &mut Cx<'_, 'tcx>, pat: &'tcx Pat<'tcx>) {
        if cx.scope.test {
            return;
        }
        let Some(typeck) = cx.scope.typeck_of(pat.hir_id) else {
            return;
        };
        for lock in sections::bound_locks(cx.tcx, cx.keys, typeck, pat) {
            if matches!(lock, Lock::Field { .. }) {
                self.unseen(
                    cx,
                    pat.span,
                    "the lock is bound by a pattern, not reached through its field",
                    lock,
                );
            }
        }
    }

    fn finish(self: Box<Self>, facts: &mut CrateFacts) {
        facts.lock_sections = self.sections;
    }
}
