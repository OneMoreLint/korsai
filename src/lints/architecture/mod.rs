//! Rules of the `architecture` profile: design opinions about the shape of the code.

mod calls;
mod cycles;
mod deps;
mod generics;
mod json;
mod layout;
mod leaks;
mod passthrough;
mod placement;
mod reexports;
mod tangles;
mod visibility;

use std::collections::BTreeSet;

use crate::lints::{Lint, Task};

pub(super) fn push_tasks(tasks: &mut Vec<Task>, selected: &BTreeSet<Lint>) {
    let has = |lint| selected.contains(&lint);
    if has(Lint::ImplAwayFromType) {
        tasks.push(|ctx| {
            ctx.graph.map_or_else(Vec::new, |graph| {
                placement::impls_away(ctx.program, graph, ctx.generated)
            })
        });
    }
    if has(Lint::ModuleCycle) {
        tasks.push(|ctx| cycles::check(ctx.program));
    }
    if has(Lint::PubWithoutWorkspaceUser) {
        tasks.push(|ctx| visibility::check(ctx.program));
    }
    if has(Lint::DependencyForOneItem) {
        tasks.push(|ctx| deps::check(ctx.program));
    }
    if has(Lint::ShimReexport) {
        tasks.push(|ctx| reexports::check(ctx.program, &ctx.options.shim_reexport));
    }
    if has(Lint::Tangle) {
        tasks.push(|ctx| {
            ctx.graph
                .map_or_else(Vec::new, |graph| tangles::check(ctx.program, graph))
        });
    }
    if has(Lint::FieldLeak) {
        tasks.push(|ctx| {
            ctx.graph
                .map_or_else(Vec::new, |graph| leaks::check(ctx.program, graph))
        });
    }
    if has(Lint::PassThroughLayer) || has(Lint::ForwardingWrapper) {
        tasks.push(|ctx| passthrough::check(ctx.program, ctx.selected));
    }
    if has(Lint::SingleInstantiationGeneric) {
        tasks.push(|ctx| generics::check(ctx.program));
    }
    if has(Lint::BoolLiteralArgument) {
        tasks.push(|ctx| calls::bool_literal_arguments(ctx.program));
    }
    if has(Lint::TupleReturnIndexed) {
        tasks.push(|ctx| calls::tuple_returns_indexed(ctx.program));
    }
    if has(Lint::LongFile) {
        tasks.push(|ctx| layout::long_files(ctx.program));
    }
    if has(Lint::WideDirectory) {
        tasks.push(|ctx| layout::wide_directories(ctx.program));
    }
    if has(Lint::AccessorBesidePubField) {
        tasks.push(|ctx| placement::accessors_beside_pub_fields(ctx.program));
    }
    if has(Lint::UntypedJson) {
        tasks.push(|ctx| json::untyped_json(ctx.program));
    }
}
