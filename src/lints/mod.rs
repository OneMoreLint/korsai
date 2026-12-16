mod architecture;
mod blocking;
mod clocks;
mod config_fields;
mod crate_allow;
mod duplicates;
mod errors;
mod panics;
mod report;
mod stubs;
mod swallow;
mod tasks;
mod test_api;
mod traits;
mod unwired;

pub use crate::diagnostic::{Diagnostic, Lint, Location};
use crate::facts::Program;
use crate::graph::Graph;
use crate::settings::RuleOptions;
pub use report::counted;

pub fn check(
    program: &Program,
    options: &RuleOptions,
    generated: impl Fn(&str) -> bool,
) -> Vec<Diagnostic> {
    let graph = Graph::new(program);
    let liveness = unwired::Liveness::new(program);
    let mut diagnostics = architecture::check(program, &graph, options, &generated);
    diagnostics.extend(clocks::check(program));
    diagnostics.extend(errors::check(program));
    diagnostics.extend(blocking::check(program));
    diagnostics.extend(traits::check(program, options.single_impl_trait));
    diagnostics.extend(unwired::check(program, &liveness));
    diagnostics.extend(crate_allow::check(program, &liveness));
    diagnostics.extend(swallow::check(program));
    diagnostics.extend(tasks::check(program));
    diagnostics.extend(tasks::held_across_await(program));
    diagnostics.extend(stubs::check(program, &liveness));
    diagnostics.extend(config_fields::check(program));
    diagnostics.extend(duplicates::check(program));
    diagnostics.extend(duplicates::bodies(program));
    diagnostics.extend(test_api::check(program));
    diagnostics.extend(panics::check(program, &generated));
    diagnostics.sort_by(|a, b| {
        (&a.lint, &a.key, &a.location, &a.message).cmp(&(&b.lint, &b.key, &b.location, &b.message))
    });
    diagnostics
}
