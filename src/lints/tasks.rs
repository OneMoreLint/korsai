use super::report::clickable;
use super::{Diagnostic, Lint, Location};
use crate::facts::{DetachedTask, Program};

/// One finding per spawn site whose fallible output nobody can observe.
pub fn check(program: &Program) -> Vec<Diagnostic> {
    program
        .detached_tasks
        .iter()
        .filter(|task| {
            let file = program.file(task.file);
            !file.generated && !file.test
        })
        .map(|task| report(program, task))
        .collect()
}

fn report(program: &Program, task: &DetachedTask) -> Diagnostic {
    let path = &program.file(task.file).path;
    let subject = task.holder.map_or_else(
        || path.clone(),
        |holder| {
            let item = program.item(holder);
            format!("{}::{}", program.tree.display(item.owner), item.name)
        },
    );
    let mut notes = Vec::new();
    if let Some(runs) = &task.runs {
        notes.push(format!(
            "the task runs `{runs}`; its `{}` goes nowhere",
            task.output
        ));
    }
    if let Some(line) = task.option_failure {
        let at = clickable(&Location {
            file: path.clone(),
            line,
        });
        notes.push(format!(
            "{at}: the task gives up with `?` on an `Option`, so `None` is its failure"
        ));
    }
    Diagnostic {
        lint: Lint::DetachedFallibleTask,
        key: subject.clone(),
        message: format!(
            "`{}` in `{subject}` detaches a task returning `{}`: its handle is {}, so the error is never seen",
            task.spawner, task.output, task.dropped
        ),
        location: Some(Location {
            file: path.clone(),
            line: task.line,
        }),
        notes,
    }
}
