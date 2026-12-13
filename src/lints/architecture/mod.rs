//! Rules of the `architecture` profile: design opinions about the shape of the code.

mod cycles;
mod layout;
mod leaks;
mod passthrough;
mod placement;
mod tangles;

use crate::facts::Program;
use crate::graph::Graph;
use crate::lints::Diagnostic;

pub fn check(
    program: &Program,
    graph: &Graph,
    generated: impl Fn(&str) -> bool,
) -> Vec<Diagnostic> {
    let mut diagnostics = cycles::check(program);
    diagnostics.extend(tangles::check(program, graph));
    diagnostics.extend(leaks::check(program, graph));
    diagnostics.extend(layout::check(program));
    diagnostics.extend(passthrough::check(program));
    diagnostics.extend(placement::check(program, generated));
    diagnostics
}
