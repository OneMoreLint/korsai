use std::collections::{BTreeMap, HashMap, HashSet, VecDeque};

use super::report::{
    HELD_IN_MIND, Site, clickable, item_display, item_location, legit, listed, subject,
    summarize_sites,
};
use super::{Diagnostic, Lint, Location};
use crate::facts::{BlockingCall, FileId, ItemId, ItemKind, Program};

const MAX_TRANSITIVE_DEPTH: usize = 4;

pub fn check(program: &Program) -> Vec<Diagnostic> {
    let mut direct: BTreeMap<(FileId, Option<ItemId>), Vec<&BlockingCall>> = BTreeMap::new();
    let mut direct_holders: HashSet<ItemId> = HashSet::new();
    let mut sync_blocking: HashMap<ItemId, Vec<&BlockingCall>> = HashMap::new();

    for call in &program.blocking_calls {
        let file = program.file(call.file);
        if file.generated || file.test {
            continue;
        }
        if call
            .holder
            .is_some_and(|holder| program.item(holder).is_test())
        {
            continue;
        }
        if call.in_async {
            direct
                .entry((call.file, call.holder))
                .or_default()
                .push(call);
            if let Some(holder) = call.holder {
                direct_holders.insert(holder);
            }
        } else if let Some(holder) = call.holder {
            sync_blocking.entry(holder).or_default().push(call);
        }
    }

    let mut diagnostics: Vec<Diagnostic> = direct
        .into_iter()
        .map(|((file, holder), calls)| report_direct(program, file, holder, calls))
        .collect();

    if sync_blocking.is_empty() {
        return diagnostics;
    }

    let callees_of = build_sync_call_graph(program);
    for (index, item) in program.items.iter().enumerate() {
        if item.is_test() || item.kind != ItemKind::Function || !(item.is_async || item.async_like)
        {
            continue;
        }
        let id = ItemId::new(index);
        if direct_holders.contains(&id) {
            continue;
        }
        if item
            .file
            .is_some_and(|f| program.file(f).generated || program.file(f).test)
        {
            continue;
        }
        if let Some((chain, calls)) = find_transitive_blocking(id, &callees_of, &sync_blocking) {
            diagnostics.push(report_transitive(program, id, &chain, calls));
        }
    }

    diagnostics
}

fn build_sync_call_graph(program: &Program) -> HashMap<ItemId, Vec<ItemId>> {
    let mut callees: HashMap<ItemId, Vec<ItemId>> = HashMap::new();
    for reference in &program.references {
        if reference.test || reference.offloaded {
            continue;
        }
        let Some(holder) = reference.holder else {
            continue;
        };
        if holder == reference.item {
            continue;
        }
        let source = program.item(holder);
        let target = program.item(reference.item);
        if source.is_test()
            || target.is_test()
            || source.kind != ItemKind::Function
            || target.kind != ItemKind::Function
            || target.is_async
        {
            continue;
        }
        callees.entry(holder).or_default().push(reference.item);
    }
    for list in callees.values_mut() {
        list.sort_unstable();
        list.dedup();
    }
    callees
}

fn find_transitive_blocking<'a>(
    start: ItemId,
    callees_of: &HashMap<ItemId, Vec<ItemId>>,
    sync_blocking: &'a HashMap<ItemId, Vec<&'a BlockingCall>>,
) -> Option<(Vec<ItemId>, &'a [&'a BlockingCall])> {
    let mut visited: HashSet<ItemId> = HashSet::from([start]);
    let mut parent: HashMap<ItemId, ItemId> = HashMap::new();
    let mut queue: VecDeque<(ItemId, usize)> = VecDeque::from([(start, 0)]);

    while let Some((current, depth)) = queue.pop_front() {
        if depth >= MAX_TRANSITIVE_DEPTH {
            continue;
        }
        let Some(neighbors) = callees_of.get(&current) else {
            continue;
        };
        for &next in neighbors {
            if !visited.insert(next) {
                continue;
            }
            parent.insert(next, current);
            if let Some(calls) = sync_blocking.get(&next) {
                let mut chain = vec![next];
                let mut cursor = next;
                while let Some(&prev) = parent.get(&cursor) {
                    chain.push(prev);
                    cursor = prev;
                }
                chain.reverse();
                return Some((chain, calls.as_slice()));
            }
            queue.push_back((next, depth + 1));
        }
    }
    None
}

fn report_direct(
    program: &Program,
    file: FileId,
    holder: Option<ItemId>,
    calls: Vec<&BlockingCall>,
) -> Diagnostic {
    let path = &program.file(file).path;
    let subject = subject(program, file, holder);
    let runs = holder.map_or_else(
        || format!("async code in `{subject}`"),
        |id| runs_async(program, id),
    );
    let fix = format!(
        "in `{subject}`, {}",
        offload(calls.iter().map(|call| call.call.as_str()))
    );
    let legit_if = legit_if(program, holder);
    let sites = calls
        .into_iter()
        .map(|entry| Site {
            line: entry.line,
            column: entry.column,
            end: entry.end,
            label: entry.call.as_str(),
            here: format!(
                "`{}` holds the executor thread until it returns, so other tasks on it wait",
                entry.call
            ),
        })
        .collect();
    let mut summary = summarize_sites(path, sites, "more call");
    summary
        .notes
        .extend(holder.and_then(|id| startup_note(program, id)));

    Diagnostic {
        lint: Lint::BlockingInAsync,
        key: subject,
        message: format!(
            "{runs} calls blocking operations directly: {}",
            summary.labels
        ),
        location: summary.location,
        evidence: summary.notes,
        fix,
        legit_if,
    }
}

fn report_transitive(
    program: &Program,
    async_fn: ItemId,
    chain: &[ItemId],
    calls: &[&BlockingCall],
) -> Diagnostic {
    let subject = item_display(program, async_fn);
    let location = item_location(program, async_fn);
    let mut sorted_calls: Vec<&BlockingCall> = calls.to_vec();
    sorted_calls.sort_by(|a, b| (a.line, a.column, &a.call).cmp(&(b.line, b.column, &b.call)));
    let chain_str = chain
        .iter()
        .map(|&id| item_display(program, id))
        .collect::<Vec<_>>()
        .join(" -> ");
    let mut evidence = vec![format!("call chain: {chain_str}")];
    for entry in sorted_calls.iter().take(HELD_IN_MIND) {
        let loc = Location::at(
            program.file(entry.file).path.clone(),
            entry.line,
            entry.column,
        );
        evidence.push(format!("{}: `{}`", clickable(&loc), entry.call));
    }
    let mut unique_calls: Vec<String> = sorted_calls
        .iter()
        .map(|c| format!("`{}`", c.call))
        .collect();
    unique_calls.sort();
    unique_calls.dedup();
    evidence.extend(startup_note(program, async_fn));
    let blocking_fn = chain
        .last()
        .map_or_else(|| subject.clone(), |&id| item_display(program, id));
    let fix = format!(
        "call `{blocking_fn}` through `tokio::task::spawn_blocking` from `{subject}`; or make `{blocking_fn}` async and, in it, {}",
        offload(sorted_calls.iter().map(|call| call.call.as_str()))
    );

    Diagnostic {
        lint: Lint::BlockingInAsync,
        key: subject.clone(),
        message: format!(
            "{} transitively calls blocking operations: {}",
            runs_async(program, async_fn),
            listed(&unique_calls)
        ),
        location,
        evidence,
        fix,
        legit_if: legit_if(program, Some(async_fn)),
    }
}

/// How to take `calls` off the executor: their async versions where korsai knows them, else
/// `spawn_blocking`.
fn offload<'a>(calls: impl Iterator<Item = &'a str>) -> String {
    let mut swaps: Vec<String> = calls
        .filter_map(|call| {
            async_version(call).map(|replacement| format!("`{call}` → `{replacement}`"))
        })
        .collect();
    swaps.sort();
    swaps.dedup();
    if swaps.is_empty() {
        "move the blocking calls into `tokio::task::spawn_blocking`, or use async equivalents"
            .to_owned()
    } else {
        format!(
            "use the async versions ({}) or move the blocking calls into `tokio::task::spawn_blocking`",
            listed(&swaps)
        )
    }
}

/// The Tokio counterpart of a blocking std call.
fn async_version(call: &str) -> Option<String> {
    if call == "std::thread::sleep" {
        return Some("tokio::time::sleep".to_owned());
    }
    ["fs", "process", "net", "sync::mpsc"]
        .into_iter()
        .find_map(|module| {
            call.strip_prefix(&format!("std::{module}::"))
                .map(|rest| format!("tokio::{module}::{rest}"))
        })
}

fn legit_if(program: &Program, holder: Option<ItemId>) -> String {
    let in_main = holder.is_some_and(|id| {
        let item = program.item(id);
        item.is_entry_or_ffi && item.name == "main"
    });
    let condition = if in_main {
        "this is one-off setup in `main` that finishes before the runtime does other work"
    } else {
        "the calls cannot block for long, such as reading a small local file, or this code runs on a thread set aside for blocking work"
    };
    legit(Lint::BlockingInAsync, condition)
}

/// How the subject runs on the executor: an `async fn`, a function returning a future
/// built from an `async` block, or a plain function holding async blocks.
fn runs_async(program: &Program, id: ItemId) -> String {
    let item = program.item(id);
    let name = item_display(program, id);
    if item.is_async {
        format!("async `{name}`")
    } else if item.async_like {
        format!("`{name}` runs on the async executor and")
    } else {
        format!("async code in `{name}`")
    }
}

/// `#[tokio::main] async fn main` blocking before it spawns anything stalls only startup;
/// it is still reported, but marked so it can be told apart from request-path blocking.
fn startup_note(program: &Program, id: ItemId) -> Option<String> {
    let item = program.item(id);
    (item.is_entry_or_ffi && item.name == "main").then(|| {
        "startup code in `main`: it blocks the runtime before anything else runs; \
         move it before the runtime starts or offload it if it is not one-off setup"
            .to_owned()
    })
}
