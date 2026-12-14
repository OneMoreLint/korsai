use super::report::{legit, subject};
use super::{Diagnostic, Lint, Location};
use crate::facts::{DetachedTask, Program};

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
