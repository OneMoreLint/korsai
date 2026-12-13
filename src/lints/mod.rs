mod architecture;
mod blocking;
mod clocks;
mod config_fields;
mod crate_allow;
mod errors;
mod report;
mod stubs;
mod swallow;
mod tasks;
mod traits;
mod unwired;

pub use crate::diagnostic::{Diagnostic, Lint, Location};
use crate::facts::Program;
use crate::graph::Graph;

pub fn check(program: &Program) -> Vec<Diagnostic> {
    let graph = Graph::new(program);
    let mut diagnostics = architecture::check(program, &graph);
    diagnostics.extend(clocks::check(program));
    diagnostics.extend(errors::check(program));
    diagnostics.extend(blocking::check(program));
    diagnostics.extend(traits::check(program));
    diagnostics.extend(unwired::check(program));
    diagnostics.extend(crate_allow::check(program));
    diagnostics.extend(swallow::check(program));
    diagnostics.extend(tasks::check(program));
    diagnostics.extend(stubs::check(program));
    diagnostics.extend(config_fields::check(program));
    diagnostics.sort_by(|a, b| {
        a.lint
            .cmp(&b.lint)
            .then_with(|| a.key.cmp(&b.key))
            .then_with(|| place(a).cmp(&place(b)))
            .then_with(|| a.message.cmp(&b.message))
    });
    diagnostics
}

fn place(diagnostic: &Diagnostic) -> Option<(&str, u32, u32)> {
    diagnostic
        .location
        .as_ref()
        .map(|location| (location.file.as_str(), location.line, location.column))
}
