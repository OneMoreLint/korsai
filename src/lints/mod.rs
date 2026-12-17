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

use std::collections::BTreeSet;

pub use crate::diagnostic::{Diagnostic, Lint, Location};
use crate::facts::Program;
use crate::graph::Graph;
use crate::settings::RuleOptions;
pub use report::counted;

type Task = fn(&Context<'_>) -> Vec<Diagnostic>;

struct Context<'a> {
    program: &'a Program,
    graph: Option<&'a Graph>,
    liveness: Option<&'a unwired::Liveness>,
    selected: &'a BTreeSet<Lint>,
    options: &'a RuleOptions,
    generated: &'a (dyn Fn(&str) -> bool + Sync),
}

pub fn check(
    program: &Program,
    selected: &BTreeSet<Lint>,
    options: &RuleOptions,
    generated: &(dyn Fn(&str) -> bool + Sync),
) -> Vec<Diagnostic> {
    let tasks = collect_tasks(selected);
    if tasks.is_empty() {
        return Vec::new();
    }
    let need_graph = [Lint::Tangle, Lint::FieldLeak, Lint::ImplAwayFromType]
        .iter()
        .any(|lint| selected.contains(lint));
    let need_liveness = [Lint::UnwiredCode, Lint::FakeImplementation]
        .iter()
        .any(|lint| selected.contains(lint));
    let (graph, liveness) = match (need_graph, need_liveness) {
        (true, true) => {
            let mut graph = None;
            let mut liveness = None;
            std::thread::scope(|scope| {
                let graph_slot = &mut graph;
                scope.spawn(move || {
                    *graph_slot = Some(Graph::new(program));
                });
                liveness = Some(unwired::Liveness::new(program));
            });
            (graph, liveness)
        }
        (true, false) => (Some(Graph::new(program)), None),
        (false, true) => (None, Some(unwired::Liveness::new(program))),
        (false, false) => (None, None),
    };
    let context = Context {
        program,
        graph: graph.as_ref(),
        liveness: liveness.as_ref(),
        selected,
        options,
        generated,
    };
    let mut diagnostics: Vec<Diagnostic> = crate::parallel_map(&tasks, |task| task(&context))
        .into_iter()
        .flatten()
        .collect();
    diagnostics.sort_by(|a, b| {
        (&a.lint, &a.key, &a.location, &a.message).cmp(&(&b.lint, &b.key, &b.location, &b.message))
    });
    diagnostics
}

fn collect_tasks(selected: &BTreeSet<Lint>) -> Vec<Task> {
    let mut tasks: Vec<Task> = Vec::new();
    let has = |lint| selected.contains(&lint);
    if has(Lint::PanicReachableFromPub) {
        tasks.push(|ctx| {
            panics::check(
                ctx.program,
                ctx.generated,
                &ctx.options.panic_reachable_from_pub,
            )
        });
    }
    if has(Lint::SingleImplTrait) {
        tasks.push(|ctx| traits::check(ctx.program, ctx.options.single_impl_trait));
    }
    if has(Lint::TimeInTest) {
        tasks.push(|ctx| clocks::check(ctx.program));
    }
    if has(Lint::UnwiredCode) {
        tasks.push(|ctx| {
            ctx.liveness
                .map_or_else(Vec::new, |live| unwired::check(ctx.program, live))
        });
        tasks.push(|ctx| {
            ctx.liveness
                .map_or_else(Vec::new, |live| crate_allow::check(ctx.program, live))
        });
    }
    if has(Lint::BlockingInAsync) {
        tasks.push(|ctx| blocking::check(ctx.program));
    }
    architecture::push_tasks(&mut tasks, selected);
    if has(Lint::SynonymFunction) {
        tasks.push(|ctx| duplicates::check(ctx.program));
    }
    if has(Lint::DuplicateBody) {
        tasks.push(|ctx| duplicates::bodies(ctx.program));
    }
    if has(Lint::TestOnlyApi) {
        tasks.push(|ctx| test_api::check(ctx.program));
    }
    if has(Lint::SilentError) {
        tasks.push(|ctx| errors::silent_errors(ctx.program));
    }
    if has(Lint::StringlyError) {
        tasks.push(|ctx| errors::stringly_errors(ctx.program));
    }
    if has(Lint::StringlyMatchedError) {
        tasks.push(|ctx| errors::matched_texts(ctx.program));
    }
    if has(Lint::LogAndSwallow) {
        tasks.push(|ctx| swallow::log_swallows(ctx.program));
    }
    if has(Lint::ErrorSourceErasure) {
        tasks.push(|ctx| swallow::source_erasures(ctx.program));
    }
    if has(Lint::DetachedFallibleTask) {
        tasks.push(|ctx| tasks::check(ctx.program));
    }
    if has(Lint::HeldAcrossAwait) {
        tasks.push(|ctx| tasks::held_across_await(ctx.program));
    }
    if has(Lint::FakeImplementation) {
        tasks.push(|ctx| {
            ctx.liveness
                .map_or_else(Vec::new, |live| stubs::check(ctx.program, live))
        });
    }
    if has(Lint::InertConfigField) {
        tasks.push(|ctx| config_fields::check(ctx.program));
    }
    tasks
}
