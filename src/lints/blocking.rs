use std::collections::{BTreeMap, HashMap, HashSet, VecDeque};

use super::report::{
    HELD_IN_MIND, Site, clickable, item_display, item_location, legit, listed, subject,
    summarize_sites,
};
use super::{Diagnostic, Lint, Location};
use crate::facts::{BlockingCall, FileId, Item, ItemFlags, ItemId, ItemKind, Program, RefFlags};

const MAX_TRANSITIVE_DEPTH: usize = 4;

pub fn check(program: &Program) -> Vec<Diagnostic> {
    let mut direct: BTreeMap<(FileId, Option<ItemId>), Vec<&BlockingCall>> = BTreeMap::new();
    let mut direct_holders: HashSet<ItemId> = HashSet::new();
    let mut sync_blocking: HashMap<ItemId, Vec<&BlockingCall>> = HashMap::new();

    for call in &program.blocking_calls {
        let Some(file) = program.file(call.file) else {
            continue;
        };
        if file.generated || file.test {
            continue;
        }
        if call.holder.is_some_and(|holder| {
            program.item(holder).is_some_and(Item::is_test)
                || program.dev_only_gate(holder).is_some()
        }) {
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
        .filter_map(|((file, holder), calls)| report_direct(program, file, holder, calls))
        .collect();

    if sync_blocking.is_empty() {
        return diagnostics;
    }

    let callees_of = build_sync_call_graph(program);
    let can_reach_blocking = reverse_reach(&callees_of, &sync_blocking);
    for (id, item) in program.iter_items() {
        if item.is_test()
            || item.kind != ItemKind::Function
            || !item
                .flags
                .intersects(ItemFlags::ASYNC | ItemFlags::ASYNC_LIKE)
        {
            continue;
        }
        if !can_reach_blocking.contains(&id)
            || direct_holders.contains(&id)
            || program.dev_only_gate(id).is_some()
            || program
                .tree
                .package_of(item.owner)
                .is_some_and(|pkg| program.dev_only_packages.contains(&pkg))
        {
            continue;
        }
        if item
            .file
            .and_then(|f| program.file(f))
            .is_some_and(|file| file.generated || file.test)
        {
            continue;
        }
        if let Some((chain, calls)) = find_transitive_blocking(id, &callees_of, &sync_blocking) {
            diagnostics.extend(report_transitive(program, id, &chain, calls));
        }
    }

    diagnostics
}

fn build_sync_call_graph(program: &Program) -> HashMap<ItemId, Vec<ItemId>> {
    let mut callees: HashMap<ItemId, Vec<ItemId>> = HashMap::new();
    for reference in &program.references {
        if reference
            .flags
            .intersects(RefFlags::TEST | RefFlags::OFFLOADED)
        {
            continue;
        }
        let Some(holder) = reference.holder else {
            continue;
        };
        if holder == reference.item {
            continue;
        }
        let (Some(source), Some(target)) = (program.item(holder), program.item(reference.item))
        else {
            continue;
        };
        if source.is_test()
            || target.is_test()
            || source.kind != ItemKind::Function
            || target.kind != ItemKind::Function
            || target.flags.contains(ItemFlags::ASYNC)
            || program.dev_only_gate(holder).is_some()
            || program.dev_only_gate(reference.item).is_some()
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

/// Reverse multi-source BFS from `sync_blocking` up to `MAX_TRANSITIVE_DEPTH` to prefilter
/// callers that can possibly reach a sync blocking call.
fn reverse_reach(
    callees_of: &HashMap<ItemId, Vec<ItemId>>,
    sync_blocking: &HashMap<ItemId, Vec<&BlockingCall>>,
) -> HashSet<ItemId> {
    let mut reverse: HashMap<ItemId, Vec<ItemId>> = HashMap::new();
    for (&caller, callees) in callees_of {
        for &callee in callees {
            reverse.entry(callee).or_default().push(caller);
        }
    }
    let mut visited: HashSet<ItemId> = sync_blocking.keys().copied().collect();
    let mut queue: VecDeque<(ItemId, usize)> = sync_blocking.keys().map(|&id| (id, 0)).collect();
    while let Some((current, depth)) = queue.pop_front() {
        if depth >= MAX_TRANSITIVE_DEPTH {
            continue;
        }
        for &caller in reverse.get(&current).into_iter().flatten() {
            if visited.insert(caller) {
                queue.push_back((caller, depth + 1));
            }
        }
    }
    visited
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
) -> Option<Diagnostic> {
    let path = &program.file(file)?.path;
    let subject = subject(program, file, holder)?;
    let runs = match holder {
        Some(id) => runs_async(program, id)?,
        None => format!("async code in `{subject}`"),
    };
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

    Some(Diagnostic {
        edits: Vec::new(),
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
    })
}

fn report_transitive(
    program: &Program,
    async_fn: ItemId,
    chain: &[ItemId],
    calls: &[&BlockingCall],
) -> Option<Diagnostic> {
    let subject = item_display(program, async_fn)?;
    let location = item_location(program, async_fn);
    let mut sorted_calls: Vec<&BlockingCall> = calls.to_vec();
    sorted_calls.sort_by(|a, b| (a.line, a.column, &a.call).cmp(&(b.line, b.column, &b.call)));
    let chain_str = chain
        .iter()
        .map(|&id| item_display(program, id))
        .collect::<Option<Vec<_>>>()?
        .join(" -> ");
    let mut evidence = vec![format!("call chain: {chain_str}")];
    for entry in sorted_calls.iter().take(HELD_IN_MIND) {
        let Some(file) = program.file(entry.file) else {
            continue;
        };
        let loc = Location::at(file.path.clone(), entry.line, entry.column);
        evidence.push(format!("{}: `{}`", clickable(&loc), entry.call));
    }
    let mut unique_calls: Vec<String> = sorted_calls
        .iter()
        .map(|c| format!("`{}`", c.call))
        .collect();
    unique_calls.sort();
    unique_calls.dedup();
    evidence.extend(startup_note(program, async_fn));
    let blocking_fn = match chain.last() {
        Some(&id) => item_display(program, id)?,
        None => subject.clone(),
    };
    let fix = format!(
        "call `{blocking_fn}` through `tokio::task::spawn_blocking` from `{subject}`; or make `{blocking_fn}` async and, in it, {}",
        offload(sorted_calls.iter().map(|call| call.call.as_str()))
    );

    Some(Diagnostic {
        edits: Vec::new(),
        lint: Lint::BlockingInAsync,
        key: subject.clone(),
        message: format!(
            "{} transitively calls blocking operations: {}",
            runs_async(program, async_fn)?,
            listed(&unique_calls)
        ),
        location,
        evidence,
        fix,
        legit_if: legit_if(program, Some(async_fn)),
    })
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
    let in_main = holder.is_some_and(|id| is_main(program, id));
    let condition = if in_main {
        "this is one-off setup in `main` that finishes before the runtime does other work"
    } else {
        "the calls cannot block for long, such as reading a small local file, or this code runs on a thread set aside for blocking work"
    };
    legit(Lint::BlockingInAsync, condition)
}

/// How the subject runs on the executor: an `async fn`, a function returning a future
/// built from an `async` block, or a plain function holding async blocks.
fn runs_async(program: &Program, id: ItemId) -> Option<String> {
    let item = program.item(id)?;
    let name = item_display(program, id)?;
    Some(if item.flags.contains(ItemFlags::ASYNC) {
        format!("async `{name}`")
    } else if item.flags.contains(ItemFlags::ASYNC_LIKE) {
        format!("`{name}` runs on the async executor and")
    } else {
        format!("async code in `{name}`")
    })
}

/// `#[tokio::main] async fn main` blocking before it spawns anything stalls only startup;
/// it is still reported, but marked so it can be told apart from request-path blocking.
fn startup_note(program: &Program, id: ItemId) -> Option<String> {
    is_main(program, id).then(|| {
        "startup code in `main`: it blocks the runtime before anything else runs; \
         move it before the runtime starts or offload it if it is not one-off setup"
            .to_owned()
    })
}

fn is_main(program: &Program, id: ItemId) -> bool {
    program
        .item(id)
        .is_some_and(|item| item.flags.contains(ItemFlags::ENTRY_OR_FFI) && item.name == "main")
}
