//! Rules of the `architecture` profile: design opinions about the shape of the code.

mod calls;
mod cycles;
mod deps;
mod generics;
mod layout;
mod leaks;
mod passthrough;
mod placement;
mod reexports;
mod tangles;
mod visibility;

use crate::facts::Program;
use crate::graph::Graph;
use crate::lints::Diagnostic;
use crate::settings::RuleOptions;

pub fn check(
    program: &Program,
    graph: &Graph,
    options: &RuleOptions,
    generated: impl Fn(&str) -> bool,
) -> Vec<Diagnostic> {
    let mut diagnostics = cycles::check(program);
    diagnostics.extend(tangles::check(program, graph));
    diagnostics.extend(leaks::check(program, graph));
    diagnostics.extend(layout::check(program));
    diagnostics.extend(passthrough::check(program));
    diagnostics.extend(placement::check(program, graph, generated));
    diagnostics.extend(reexports::check(program, &options.shim_reexport));
    diagnostics.extend(visibility::check(program));
    diagnostics.extend(deps::check(program));
    diagnostics.extend(calls::check(program));
    diagnostics.extend(generics::check(program));
    diagnostics
}
