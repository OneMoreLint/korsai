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
use std::sync::atomic::{AtomicUsize, Ordering};

pub use crate::diagnostic::{Diagnostic, Lint, Location};
use crate::facts::Program;
use crate::graph::Graph;
use crate::settings::RuleOptions;
pub use report::counted;

#[derive(Clone, Copy)]
enum Pass {
    Architecture(architecture::Pass),
    Clocks,
    Errors,
    Blocking,
    Traits,
    Unwired,
    CrateAllow,
    Swallow,
    DetachedTasks,
    HeldAcrossAwait,
    Stubs,
    ConfigFields,
    SynonymFunction,
    DuplicateBody,
    TestApi,
    Panics,
}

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
    let passes = collect_passes(selected);
    if passes.is_empty() {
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
    let mut diagnostics = run_passes(&passes, &context);
    diagnostics.sort_by(|a, b| {
        (&a.lint, &a.key, &a.location, &a.message).cmp(&(&b.lint, &b.key, &b.location, &b.message))
    });
    diagnostics
}

fn collect_passes(selected: &BTreeSet<Lint>) -> Vec<Pass> {
    let mut passes = Vec::new();
    let has = |lint| selected.contains(&lint);
    if has(Lint::PanicReachableFromPub) {
        passes.push(Pass::Panics);
    }
    if has(Lint::SingleImplTrait) {
        passes.push(Pass::Traits);
    }
    if has(Lint::TimeInTest) {
        passes.push(Pass::Clocks);
    }
    if has(Lint::UnwiredCode) {
        passes.push(Pass::Unwired);
        passes.push(Pass::CrateAllow);
    }
    if has(Lint::BlockingInAsync) {
        passes.push(Pass::Blocking);
    }
    passes.extend(
        architecture::passes(selected)
            .into_iter()
            .map(Pass::Architecture),
    );
    if has(Lint::SynonymFunction) {
        passes.push(Pass::SynonymFunction);
    }
    if has(Lint::DuplicateBody) {
        passes.push(Pass::DuplicateBody);
    }
    if has(Lint::TestOnlyApi) {
        passes.push(Pass::TestApi);
    }
    if has(Lint::SilentError) || has(Lint::StringlyError) || has(Lint::StringlyMatchedError) {
        passes.push(Pass::Errors);
    }
    if has(Lint::LogAndSwallow) || has(Lint::ErrorSourceErasure) {
        passes.push(Pass::Swallow);
    }
    if has(Lint::DetachedFallibleTask) {
        passes.push(Pass::DetachedTasks);
    }
    if has(Lint::HeldAcrossAwait) {
        passes.push(Pass::HeldAcrossAwait);
    }
    if has(Lint::FakeImplementation) {
        passes.push(Pass::Stubs);
    }
    if has(Lint::InertConfigField) {
        passes.push(Pass::ConfigFields);
    }
    passes
}

fn run_passes(passes: &[Pass], context: &Context<'_>) -> Vec<Diagnostic> {
    let workers = crate::worker_count(passes.len());
    if workers <= 1 {
        let mut diagnostics = Vec::new();
        for &pass in passes {
            diagnostics.extend(run_pass(pass, context));
        }
        return diagnostics;
    }
    let next = AtomicUsize::new(0);
    let mut buckets: Vec<Vec<(usize, Vec<Diagnostic>)>> = vec![Vec::new(); workers];
    std::thread::scope(|scope| {
        let mut iter = buckets.iter_mut();
        let first = iter.next();
        for bucket in iter {
            let next = &next;
            scope.spawn(move || run_worker(next, passes, context, bucket));
        }
        if let Some(bucket) = first {
            run_worker(&next, passes, context, bucket);
        }
    });
    let mut per_pass: Vec<Vec<Diagnostic>> = vec![Vec::new(); passes.len()];
    for bucket in buckets {
        for (index, found) in bucket {
            if let Some(slot) = per_pass.get_mut(index) {
                *slot = found;
            }
        }
    }
    per_pass.into_iter().flatten().collect()
}

fn run_worker(
    next: &AtomicUsize,
    passes: &[Pass],
    context: &Context<'_>,
    out: &mut Vec<(usize, Vec<Diagnostic>)>,
) {
    loop {
        let index = next.fetch_add(1, Ordering::Relaxed);
        let Some(&pass) = passes.get(index) else {
            break;
        };
        let found = run_pass(pass, context);
        if !found.is_empty() {
            out.push((index, found));
        }
    }
}

fn run_pass(pass: Pass, context: &Context<'_>) -> Vec<Diagnostic> {
    let program = context.program;
    match pass {
        Pass::Architecture(arch) => architecture::run(
            arch,
            program,
            context.graph,
            context.selected,
            context.options,
            context.generated,
        ),
        Pass::Clocks => clocks::check(program),
        Pass::Errors => errors::check(program, context.selected),
        Pass::Blocking => blocking::check(program),
        Pass::Traits => traits::check(program, context.options.single_impl_trait),
        Pass::Unwired => context
            .liveness
            .map_or_else(Vec::new, |liveness| unwired::check(program, liveness)),
        Pass::CrateAllow => context
            .liveness
            .map_or_else(Vec::new, |liveness| crate_allow::check(program, liveness)),
        Pass::Swallow => swallow::check(program, context.selected),
        Pass::DetachedTasks => tasks::check(program),
        Pass::HeldAcrossAwait => tasks::held_across_await(program),
        Pass::Stubs => context
            .liveness
            .map_or_else(Vec::new, |liveness| stubs::check(program, liveness)),
        Pass::ConfigFields => config_fields::check(program),
        Pass::SynonymFunction => duplicates::check(program),
        Pass::DuplicateBody => duplicates::bodies(program),
        Pass::TestApi => test_api::check(program),
        Pass::Panics => panics::check(program, context.generated),
    }
}
