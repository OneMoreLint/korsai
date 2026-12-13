use super::unwired;
use super::{Diagnostic, Lint, Location};
use crate::facts::{Program, StubFn};

/// Functions production can run whose body is a constant success value that ignores their
/// parameters.
pub fn check(program: &Program) -> Vec<Diagnostic> {
    if program.stub_fns.is_empty() {
        return Vec::new();
    }
    let reachable = unwired::reachable(program);
    program
        .stub_fns
        .iter()
        .filter(|stub| {
            let file = program.file(stub.file);
            // A foreign trait's protocol may make a constant answer right (`Visitor`,
            // `Service`): there only a placeholder comment says the body is unfinished.
            !file.generated
                && !file.test
                && reachable[stub.item.index()]
                && (!stub.foreign_trait || stub.marker.is_some())
        })
        .map(|stub| report(program, stub))
        .collect()
}

fn report(program: &Program, stub: &StubFn) -> Diagnostic {
    let item = program.item(stub.item);
    let name = format!("{}::{}", program.tree.display(item.owner), item.name);
    let unused: Vec<String> = stub.unused.iter().map(|param| format!("`{param}`")).collect();
    let mut notes = Vec::new();
    if let Some(marker) = &stub.marker {
        notes.push(format!("its comment calls it a placeholder: \"{marker}\""));
    }
    if stub.trait_impl {
        notes.push("it implements a trait method that has no default body".to_owned());
    }
    Diagnostic {
        lint: Lint::FakeImplementation,
        key: name.clone(),
        message: format!(
            "`{name}` ignores {} and always returns `{}`",
            unused.join(", "),
            stub.returns
        ),
        location: Some(Location {
            file: program.file(stub.file).path.clone(),
            line: stub.line,
        }),
        notes,
    }
}
