use super::report::{HELD_IN_MIND, legit, subject};
use super::{Diagnostic, Lint, Location};
use crate::facts::{DetachedTask, HeldAcrossAwait, HeldGuardKind, Item, Program};

/// One finding per spawn site whose fallible output nobody can observe.
pub fn check(program: &Program) -> Vec<Diagnostic> {
    program
        .detached_tasks
        .iter()
        .filter(|task| {
            program
                .file(task.file)
                .is_some_and(|file| !file.generated && !file.test)
        })
        .filter_map(|task| report(program, task))
        .collect()
}

fn report(program: &Program, task: &DetachedTask) -> Option<Diagnostic> {
    let path = &program.file(task.file)?.path;
    let subject = subject(program, task.file, task.holder)?;
    let mut evidence = Vec::new();
    if let Some(runs) = &task.runs {
        evidence.push(format!(
            "the task runs `{runs}`; its `{}` goes nowhere",
            task.output
        ));
    }
    if let Some(line) = task.option_failure {
        evidence.push(format!(
            "{path}:{line}: the task gives up with `?` on an `Option`, so `None` is its failure"
        ));
    }
    if evidence.is_empty() {
        evidence.push(format!(
            "the task returns `{}`, and its handle is {}",
            task.output, task.dropped
        ));
    }
    let fix = if task.spawner.contains("thread") {
        format!(
            "keep the handle from `{}` and `.join()` it, or handle the error inside the thread so it returns `()`",
            task.spawner
        )
    } else {
        format!(
            "keep the handle from `{}` and `.await` it (a `JoinSet` holds many), or handle the error inside the task so it returns `()`",
            task.spawner
        )
    };
    Some(Diagnostic {
        edits: Vec::new(),
        lint: Lint::DetachedFallibleTask,
        key: subject.clone(),
        message: format!(
            "`{}` in `{subject}` detaches a task returning `{}`: its handle is {}, so the error is never seen",
            task.spawner, task.output, task.dropped
        ),
        location: Some(Location {
            file: path.clone(),
            line: task.line,
            column: task.column,
            end: Some(task.end),
        }),
        evidence,
        fix,
        legit_if: legit(
            Lint::DetachedFallibleTask,
            &format!(
                "the task never returns an `Err` in practice, for example a loop that runs until the process exits, so its `{}` holds nothing to see",
                task.output
            ),
        ),
    })
}

/// One finding per non-suspendable guard held alive across `.await` in production async code.
pub fn held_across_await(program: &Program) -> Vec<Diagnostic> {
    program
        .held_across_await
        .iter()
        .filter(|held| {
            program
                .file(held.file)
                .is_some_and(|file| !file.generated && !file.test)
        })
        .filter(|held| {
            !held.holder.is_some_and(|holder| {
                program.item(holder).is_some_and(Item::is_test)
                    || program.dev_only_gate(holder).is_some()
                    || program.item(holder).is_some_and(|item| {
                        program
                            .tree
                            .package_of(item.owner)
                            .is_some_and(|pkg| program.dev_only_packages.contains(&pkg))
                    })
            })
        })
        .filter_map(|held| report_held(program, held))
        .collect()
}

fn report_held(program: &Program, held: &HeldAcrossAwait) -> Option<Diagnostic> {
    let path = &program.file(held.file)?.path;
    let subject = subject(program, held.file, held.holder)?;
    let mut evidence = Vec::new();
    evidence.push(why_unsafe(&held.guard_type, held.kind));
    for site in held.await_sites.iter().take(HELD_IN_MIND) {
        evidence.push(format!(
            "{}:{}:{}: held across `.await`",
            site.file, site.line, site.column
        ));
    }
    if let Some(extra) = held.await_sites.len().checked_sub(HELD_IN_MIND)
        && extra > 0
    {
        evidence.push(format!("and {extra} more `.await` sites"));
    }

    Some(Diagnostic {
        edits: Vec::new(),
        lint: Lint::HeldAcrossAwait,
        key: format!("{subject}:{}", held.guard_type),
        message: format!(
            "`{}` is held across `.await` in `{subject}`",
            held.guard_type
        ),
        location: Some(Location {
            file: path.clone(),
            line: held.line,
            column: held.column,
            end: Some(held.end),
        }),
        evidence,
        fix: fix_guidance(&held.guard_type, held.kind, &subject),
        legit_if: legit(Lint::HeldAcrossAwait, legit_reason(held.kind)),
    })
}

fn why_unsafe(guard_type: &str, kind: HeldGuardKind) -> String {
    match kind {
        HeldGuardKind::Span => format!(
            "`{guard_type}` stores the active span in thread-local state; yielding at `.await` leaves it entered while other tasks run on the same thread"
        ),
        HeldGuardKind::Lock => format!(
            "`{guard_type}` holds a synchronous OS lock across `.await`, which can block or deadlock other tasks sharing the executor thread"
        ),
        HeldGuardKind::Borrow => format!(
            "`{guard_type}` keeps a `RefCell` borrow active across `.await`, so another task polling on the same thread can panic with `BorrowError` / `BorrowMutError`"
        ),
        HeldGuardKind::Custom => format!(
            "`{guard_type}` is marked as non-suspendable and stays alive across `.await` until dropped"
        ),
    }
}

fn fix_guidance(guard_type: &str, kind: HeldGuardKind, subject: &str) -> String {
    match kind {
        HeldGuardKind::Span => format!(
            "in `{subject}`, attach the span to the future with `tracing::Instrument::instrument` (`fut.instrument(span).await`) or `#[tracing::instrument]`, or drop `{guard_type}` before `.await`"
        ),
        HeldGuardKind::Lock => format!(
            "in `{subject}`, drop `{guard_type}` before `.await` (scope the lock in `{{ ... }}` and clone or extract what you need), or switch to an async lock (`tokio::sync::Mutex` / `RwLock`) if it must stay locked across `.await`"
        ),
        HeldGuardKind::Borrow => format!(
            "in `{subject}`, drop `{guard_type}` before `.await` (limit the `RefCell` borrow to a sync block `{{ ... }}`)"
        ),
        HeldGuardKind::Custom => format!(
            "in `{subject}`, drop `{guard_type}` before `.await` (limit it to a sync block `{{ ... }}`) so it is not held while the task is suspended"
        ),
    }
}

fn legit_reason(kind: HeldGuardKind) -> &'static str {
    match kind {
        HeldGuardKind::Span => {
            "this future drives a dedicated single-task executor with no concurrent tasks sharing thread-local tracing state"
        }
        HeldGuardKind::Lock => {
            "nothing else can contend on this lock while the future is suspended, and the awaited work cannot block on it"
        }
        HeldGuardKind::Borrow => {
            "no other task on the same thread can borrow this `RefCell` while the future is suspended"
        }
        HeldGuardKind::Custom => {
            "holding this guard across `.await` is safe in this executor because no concurrent task shares its thread-local or exclusive resource"
        }
    }
}
