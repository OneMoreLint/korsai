use std::collections::hash_map::Entry;
use std::collections::{BTreeMap, HashMap, VecDeque};

use super::report::{Site, item_display, legit, summarize_sites};
use super::{Diagnostic, Lint};
use crate::facts::{FileId, ItemId, ItemKind, PanicKind, PanicSite, Program};

pub fn check(program: &Program) -> Vec<Diagnostic> {
    let mut sites: BTreeMap<(ItemId, FileId), Vec<&PanicSite>> = BTreeMap::new();
    for site in &program.panic_sites {
        if program
            .file(site.file)
            .is_none_or(|file| file.generated || file.test)
        {
            continue;
        }
        if let Some(holder) = site.holder
            && is_production_fn(program, holder)
        {
            sites.entry((holder, site.file)).or_default().push(site);
        }
    }
    if sites.is_empty() {
        return Vec::new();
    }
    let reached = reach_from_public_api(program);
    sites
        .into_iter()
        .filter_map(|((holder, file), found)| {
            let path = path_to(&reached, holder)?;
            report(program, file, &path, &found)
        })
        .collect()
}

fn is_production_fn(program: &Program, id: ItemId) -> bool {
    program
        .item(id)
        .is_some_and(|item| item.kind == ItemKind::Function && !item.is_test())
}

/// For every function reached from a function a library exports, the function it was reached
/// from (`None` for an exported one): one breadth-first search from all of them at once, so
/// each path is a shortest one.
fn reach_from_public_api(program: &Program) -> HashMap<ItemId, Option<ItemId>> {
    let mut callees: HashMap<ItemId, Vec<ItemId>> = HashMap::new();
    let edges = program
        .references
        .iter()
        .filter(|reference| !reference.test && !reference.debug_only)
        .filter_map(|reference| Some((reference.holder?, reference.item)))
        .chain(program.dispatches.iter().copied());
    for (caller, callee) in edges {
        if caller != callee
            && is_production_fn(program, caller)
            && is_production_fn(program, callee)
        {
            callees.entry(caller).or_default().push(callee);
        }
    }
    for list in callees.values_mut() {
        list.sort_unstable();
        list.dedup();
    }

    let mut reached: HashMap<ItemId, Option<ItemId>> = HashMap::new();
    let mut queue: VecDeque<ItemId> = VecDeque::new();
    for (index, item) in program.items.iter().enumerate() {
        let id = ItemId::new(index);
        let dev_only = program
            .tree
            .package_of(item.owner)
            .is_some_and(|package| program.dev_only_packages.contains(&package));
        if item.in_lib && item.exported && !dev_only && is_production_fn(program, id) {
            reached.insert(id, None);
            queue.push_back(id);
        }
    }
    while let Some(current) = queue.pop_front() {
        for &next in callees.get(&current).into_iter().flatten() {
            if let Entry::Vacant(slot) = reached.entry(next) {
                slot.insert(Some(current));
                queue.push_back(next);
            }
        }
    }
    reached
}

/// The call path from an exported function to `target`, exported function first.
fn path_to(reached: &HashMap<ItemId, Option<ItemId>>, target: ItemId) -> Option<Vec<ItemId>> {
    let mut path = vec![target];
    let mut cursor = *reached.get(&target)?;
    while let Some(previous) = cursor {
        path.push(previous);
        cursor = reached.get(&previous).copied().flatten();
    }
    path.reverse();
    Some(path)
}

fn report(
    program: &Program,
    file: FileId,
    path: &[ItemId],
    found: &[&PanicSite],
) -> Option<Diagnostic> {
    let names = path
        .iter()
        .map(|&id| item_display(program, id))
        .collect::<Option<Vec<String>>>()?;
    let holder = names.last()?.clone();
    let root = names.first()?.clone();
    let sites = found
        .iter()
        .map(|site| Site {
            line: site.line,
            column: site.column,
            end: site.end,
            label: site.call.as_str(),
            here: format!("`{}` {}", site.call, when_it_panics(site.kind)),
        })
        .collect();
    let mut summary = summarize_sites(&program.file(file)?.path, sites, "more panic");
    let message = if names.len() > 1 {
        summary.notes = std::iter::once(format!("call path: {}", names.join(" -> ")))
            .chain(summary.notes)
            .collect();
        format!(
            "`{holder}` can panic ({}) and the public `{root}` reaches it",
            summary.labels
        )
    } else {
        format!("the public `{root}` can panic: {}", summary.labels)
    };
    Some(Diagnostic {
        lint: Lint::PanicReachableFromPub,
        key: holder.clone(),
        message,
        location: summary.location,
        evidence: summary.notes,
        fix: format!(
            "in `{holder}`, return the failure as an `Option` or a `Result` and pass it up to `{root}` (`get`, `checked_*`, `?`), or take a type whose values cannot fail the check"
        ),
        legit_if: legit(
            Lint::PanicReachableFromPub,
            &format!(
                "no input of `{root}` can make it panic, because the code checks the value just before or a type makes the failure impossible"
            ),
        ),
    })
}

fn when_it_panics(kind: PanicKind) -> &'static str {
    match kind {
        PanicKind::Unwrap => "panics on `None` or `Err`",
        PanicKind::Indexing => "panics when the index is out of bounds or the key is missing",
        PanicKind::Macro => "panics whenever this code runs",
        PanicKind::Assert => "panics when the condition does not hold",
        PanicKind::Call => "panics on some arguments",
    }
}
