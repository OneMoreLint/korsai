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

use std::collections::BTreeSet;

use crate::facts::Program;
use crate::graph::Graph;
use crate::lints::{Diagnostic, Lint};
use crate::settings::RuleOptions;

#[derive(Clone, Copy)]
pub enum Pass {
    ImplsAway,
    Cycles,
    Visibility,
    Deps,
    Reexports,
    Tangles,
    Leaks,
    Passthrough,
    Generics,
    Calls,
    Layout,
    Accessors,
}

pub fn passes(selected: &BTreeSet<Lint>) -> Vec<Pass> {
    let mut out = Vec::new();
    let has = |lint| selected.contains(&lint);
    if has(Lint::ImplAwayFromType) {
        out.push(Pass::ImplsAway);
    }
    if has(Lint::ModuleCycle) {
        out.push(Pass::Cycles);
    }
    if has(Lint::PubWithoutWorkspaceUser) {
        out.push(Pass::Visibility);
    }
    if has(Lint::DependencyForOneItem) {
        out.push(Pass::Deps);
    }
    if has(Lint::ShimReexport) {
        out.push(Pass::Reexports);
    }
    if has(Lint::Tangle) {
        out.push(Pass::Tangles);
    }
    if has(Lint::FieldLeak) {
        out.push(Pass::Leaks);
    }
    if has(Lint::PassThroughLayer) || has(Lint::ForwardingWrapper) {
        out.push(Pass::Passthrough);
    }
    if has(Lint::SingleInstantiationGeneric) {
        out.push(Pass::Generics);
    }
    if has(Lint::BoolLiteralArgument) || has(Lint::TupleReturnIndexed) {
        out.push(Pass::Calls);
    }
    if has(Lint::WideDirectory) || has(Lint::LongFile) {
        out.push(Pass::Layout);
    }
    if has(Lint::AccessorBesidePubField) {
        out.push(Pass::Accessors);
    }
    out
}

pub fn run(
    pass: Pass,
    program: &Program,
    graph: Option<&Graph>,
    selected: &BTreeSet<Lint>,
    options: &RuleOptions,
    generated: &dyn Fn(&str) -> bool,
) -> Vec<Diagnostic> {
    match pass {
        Pass::ImplsAway => graph.map_or_else(Vec::new, |graph| {
            placement::impls_away(program, graph, generated)
        }),
        Pass::Cycles => cycles::check(program),
        Pass::Visibility => visibility::check(program),
        Pass::Deps => deps::check(program),
        Pass::Reexports => reexports::check(program, &options.shim_reexport),
        Pass::Tangles => graph.map_or_else(Vec::new, |graph| tangles::check(program, graph)),
        Pass::Leaks => graph.map_or_else(Vec::new, |graph| leaks::check(program, graph)),
        Pass::Passthrough => passthrough::check(program, selected),
        Pass::Generics => generics::check(program),
        Pass::Calls => calls::check(program, selected),
        Pass::Layout => layout::check(program, selected),
        Pass::Accessors => placement::accessors_beside_pub_fields(program),
    }
}
