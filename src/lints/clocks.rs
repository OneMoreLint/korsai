use std::collections::{BTreeMap, HashMap, HashSet};

use super::report::{Site, legit, subject, summarize_sites};
use super::{Diagnostic, Lint};
use crate::facts::{ClockContextKind, ClockUse, FileId, ItemId, ItemKind, Program};

const PROPAGATION_DEPTH: usize = 8;

pub fn check(program: &Program) -> Vec<Diagnostic> {
    if program.clock_uses.is_empty() {
        return Vec::new();
    }
    let context = ClockGraph::build(program);
    let mut tests: BTreeMap<(FileId, Option<ItemId>), Vec<&ClockUse>> = BTreeMap::new();
    for clock in &program.clock_uses {
        if clock
            .holder
            .is_some_and(|holder| is_inside_any(program, holder, &context.skipped))
        {
            continue;
        }
        // Pausing fakes Tokio's clock only: `std::thread::sleep` still waits.
        if clock.call.starts_with("tokio::time::")
            && clock
                .holder
                .is_some_and(|holder| is_inside_any(program, holder, &context.paused))
        {
            continue;
        }
        tests
            .entry((clock.file, clock.holder))
            .or_default()
            .push(clock);
    }
    tests
        .into_iter()
        .filter_map(|((file, holder), uses)| report(program, &context, file, holder, uses))
        .collect()
}

struct ClockGraph {
    paused: HashSet<ItemId>,
    skipped: HashSet<ItemId>,
    real_io: HashMap<ItemId, String>,
    wall_clock: HashMap<ItemId, String>,
}

impl ClockGraph {
    fn build(program: &Program) -> ClockGraph {
        let (outgoing, incoming) = build_call_graph(program);
        let mut paused: HashSet<ItemId> = HashSet::new();
        let mut skipped: HashSet<ItemId> = HashSet::new();
        let mut env_helpers: HashSet<ItemId> = HashSet::new();
        let mut real_io: HashMap<ItemId, String> = HashMap::new();
        let mut wall_clock: HashMap<ItemId, String> = HashMap::new();

        for ctx in &program.clock_contexts {
            match ctx.kind {
                ClockContextKind::Paused => {
                    paused.insert(ctx.holder);
                }
                ClockContextKind::SkippedTest => {
                    skipped.insert(ctx.holder);
                }
                ClockContextKind::RealIo => {
                    record_smallest(&mut real_io, ctx.holder, &ctx.call);
                }
                ClockContextKind::WallClock => {
                    if program.item(ctx.holder).is_some_and(|item| !item.is_test()) {
                        record_smallest(&mut wall_clock, ctx.holder, &ctx.call);
                    }
                }
                ClockContextKind::EnvGateHelper => {
                    env_helpers.insert(ctx.holder);
                }
            }
        }
        for &(test, helper) in &program.env_gate_calls {
            if env_helpers.contains(&helper) {
                skipped.insert(test);
            }
        }

        // Upward: a test calling a helper that pauses Tokio's clock runs paused too.
        propagate_up_set(program, &incoming, &mut paused);
        // Downward: a test helper whose every caller runs paused runs paused too.
        propagate_down_set(program, &incoming, &mut paused);
        // Downward: a test helper whose every caller is `#[ignore]` / env-gated is skipped too.
        propagate_down_set(program, &incoming, &mut skipped);

        // Upward: callers of functions doing real I/O or reading the wall clock reach them too.
        propagate_up_map(&outgoing, &mut real_io);
        propagate_down_map(program, &incoming, &mut real_io);
        propagate_up_map(&outgoing, &mut wall_clock);

        ClockGraph {
            paused,
            skipped,
            real_io,
            wall_clock,
        }
    }
}

fn build_call_graph(
    program: &Program,
) -> (HashMap<ItemId, Vec<ItemId>>, HashMap<ItemId, Vec<ItemId>>) {
    let mut outgoing: HashMap<ItemId, Vec<ItemId>> = HashMap::new();
    let mut incoming: HashMap<ItemId, Vec<ItemId>> = HashMap::new();
    let is_fn = |id: ItemId| {
        program
            .item(id)
            .is_some_and(|item| item.kind == ItemKind::Function)
    };
    let mut add = |caller: ItemId, callee: ItemId| {
        if caller != callee && is_fn(caller) && is_fn(callee) {
            outgoing.entry(caller).or_default().push(callee);
            incoming.entry(callee).or_default().push(caller);
        }
    };
    for reference in &program.references {
        if let Some(caller) = reference.holder {
            add(caller, reference.item);
        }
    }
    for &(caller, callee) in &program.dispatches {
        add(caller, callee);
    }
    for list in outgoing.values_mut().chain(incoming.values_mut()) {
        list.sort_unstable();
        list.dedup();
    }
    (outgoing, incoming)
}

fn is_test_helper(program: &Program, id: ItemId) -> bool {
    let Some(item) = program.item(id) else {
        return false;
    };
    if item.kind != ItemKind::Function || item.own_test {
        return false;
    }
    item.is_test()
        || program
            .tree
            .package_of(item.owner)
            .is_some_and(|pkg| program.dev_only_packages.contains(&pkg))
}

fn propagate_up_set(
    program: &Program,
    callers_of: &HashMap<ItemId, Vec<ItemId>>,
    set: &mut HashSet<ItemId>,
) {
    for _ in 0..PROPAGATION_DEPTH {
        let mut added = Vec::new();
        for (&callee, callers) in callers_of {
            if !set.contains(&callee) || program.item(callee).is_some_and(|item| item.own_test) {
                continue;
            }
            for &caller in callers {
                if !set.contains(&caller) {
                    added.push(caller);
                }
            }
        }
        if added.is_empty() {
            break;
        }
        set.extend(added);
    }
}

fn propagate_down_set(
    program: &Program,
    callers_of: &HashMap<ItemId, Vec<ItemId>>,
    set: &mut HashSet<ItemId>,
) {
    for _ in 0..PROPAGATION_DEPTH {
        let mut added = Vec::new();
        for (&callee, callers) in callers_of {
            if !set.contains(&callee)
                && !callers.is_empty()
                && is_test_helper(program, callee)
                && callers.iter().all(|caller| set.contains(caller))
            {
                added.push(callee);
            }
        }
        if added.is_empty() {
            break;
        }
        set.extend(added);
    }
}

fn record_smallest(map: &mut HashMap<ItemId, String>, key: ItemId, call: &str) {
    map.entry(key)
        .and_modify(|existing| {
            if call < existing.as_str() {
                existing.clear();
                existing.push_str(call);
            }
        })
        .or_insert_with(|| call.to_owned());
}

fn propagate_up_map(
    callees_of: &HashMap<ItemId, Vec<ItemId>>,
    reached: &mut HashMap<ItemId, String>,
) {
    for _ in 0..PROPAGATION_DEPTH {
        let mut updates: Vec<(ItemId, String)> = Vec::new();
        for (&caller, callees) in callees_of {
            let best = callees
                .iter()
                .filter_map(|callee| reached.get(callee))
                .min();
            if let Some(best) = best
                && reached
                    .get(&caller)
                    .is_none_or(|existing| best.as_str() < existing.as_str())
            {
                updates.push((caller, best.clone()));
            }
        }
        if updates.is_empty() {
            break;
        }
        for (caller, call) in updates {
            record_smallest(reached, caller, &call);
        }
    }
}

fn propagate_down_map(
    program: &Program,
    callers_of: &HashMap<ItemId, Vec<ItemId>>,
    reached: &mut HashMap<ItemId, String>,
) {
    for _ in 0..PROPAGATION_DEPTH {
        let mut updates: Vec<(ItemId, String)> = Vec::new();
        for (&callee, callers) in callers_of {
            if reached.contains_key(&callee)
                || callers.is_empty()
                || !is_test_helper(program, callee)
            {
                continue;
            }
            if callers.iter().all(|caller| reached.contains_key(caller))
                && let Some(best) = callers
                    .iter()
                    .filter_map(|caller| reached.get(caller))
                    .min()
            {
                updates.push((callee, best.clone()));
            }
        }
        if updates.is_empty() {
            break;
        }
        for (callee, call) in updates {
            record_smallest(reached, callee, &call);
        }
    }
}

/// Whether `holder` or one of its enclosing items is in `set`.
fn is_inside_any(program: &Program, holder: ItemId, set: &HashSet<ItemId>) -> bool {
    let mut current = Some(holder);
    for _ in 0..16 {
        let Some(id) = current else {
            break;
        };
        if set.contains(&id) {
            return true;
        }
        current = program.item(id).and_then(|item| item.parent);
    }
    false
}

fn report(
    program: &Program,
    context: &ClockGraph,
    file: FileId,
    holder: Option<ItemId>,
    uses: Vec<&ClockUse>,
) -> Option<Diagnostic> {
    let path = &program.file(file)?.path;
    let test = subject(program, file, holder)?;
    let waits = uses.iter().any(|clock| !clock.call.ends_with("::now"));
    let reads = uses.iter().any(|clock| clock.call.ends_with("::now"));
    let real_io = holder.and_then(|id| context.real_io.get(&id).map(String::as_str));
    let wall_clock = holder.and_then(|id| context.wall_clock.get(&id).map(String::as_str));
    let wait_context = if real_io.is_some() {
        WaitContext::RealIo
    } else if wall_clock.is_some() {
        WaitContext::WallClock
    } else {
        WaitContext::Normal
    };
    let fix = fix(&test, waits, reads, wait_context);
    let sites = uses
        .into_iter()
        .map(|clock| Site {
            line: clock.line,
            column: clock.column,
            end: clock.end,
            label: clock.call,
            here: if clock.call.ends_with("::now") {
                format!(
                    "`{}` reads the system clock, so what the test sees depends on how fast it runs",
                    clock.call
                )
            } else {
                format!(
                    "`{}` waits in real time, so the test takes that long and races what it waits for",
                    clock.call
                )
            },
        })
        .collect();
    let mut summary = summarize_sites(path, sites, "more call");
    if waits {
        if let Some(io) = real_io {
            summary.notes.push(format!(
                "reaches real I/O (`{io}`), where `#[tokio::test(start_paused = true)]` auto-advances past in-flight I/O"
            ));
        } else if let Some(wc) = wall_clock {
            summary.notes.push(format!(
                "code under test reads `{wc}`, which a paused Tokio clock does not advance"
            ));
        }
    } else if let Some(io) = real_io {
        summary.notes.push(format!(
            "reaches real I/O (`{io}`), so wall-clock `elapsed()` asserts can flake under load"
        ));
    }
    Some(Diagnostic {
        edits: Vec::new(),
        lint: Lint::TimeInTest,
        message: format!("`{test}` uses the real clock: {}", summary.labels),
        key: test,
        location: summary.location,
        evidence: summary.notes,
        fix,
        legit_if: legit(
            Lint::TimeInTest,
            "the test measures real time on purpose, such as a timeout guard, and its margin is wide enough that a slow machine cannot fail it",
        ),
    })
}

#[derive(Clone, Copy)]
enum WaitContext {
    Normal,
    RealIo,
    WallClock,
}

fn fix(test: &str, waits: bool, reads: bool, context: WaitContext) -> String {
    let wait = match context {
        WaitContext::RealIo => {
            "wait for the event the test needs (a channel, `tokio::sync::Notify`) or poll the condition in a bounded loop with a deadline instead of a fixed sleep"
        }
        WaitContext::WallClock => {
            "wait for the event the test needs (a channel, `tokio::sync::Notify`), or give the code under test an injectable clock (or switch it to `tokio::time::Instant` with `#[tokio::test(start_paused = true)]`)"
        }
        WaitContext::Normal => {
            "wait for the event the test needs (a channel, `tokio::sync::Notify`) instead of sleeping, or pause Tokio's clock with `#[tokio::test(start_paused = true)]`"
        }
    };
    let read = if matches!(context, WaitContext::RealIo) {
        "wrap the call in `tokio::time::timeout` with a generous upper bound, or assert on the fast-fail error or request counter instead of wall-clock `elapsed()`"
    } else {
        "give the code under test a clock the test controls instead of reading the system clock"
    };
    match (waits, reads) {
        (true, true) => format!("in `{test}`, {wait}; {read}"),
        (true, false) => format!("in `{test}`, {wait}"),
        _ => format!("in `{test}`, {read}"),
    }
}
