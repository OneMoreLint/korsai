use std::collections::btree_map::Entry;
use std::collections::{BTreeMap, BTreeSet, HashSet};

use crate::diagnostic::Location;
use crate::facts::{FileId, ItemId, NodeId, Program, ReexportKind};
use crate::lints::report::{clickable, item_display, item_location, legit};
use crate::lints::{Diagnostic, Lint};

/// A normal dependency on another workspace package of which production code uses one item.
pub fn check(program: &Program) -> Vec<Diagnostic> {
    let uses = Uses::collect(program);
    let mut diagnostics = Vec::new();
    for (&package, deps) in &program.workspace_deps {
        if program.dev_only_packages.contains(&package) {
            continue;
        }
        for &dep in deps {
            if uses.whole.contains(&(package, dep)) {
                continue;
            }
            let Some(items) = uses.items.get(&(package, dep)) else {
                continue;
            };
            if items.len() == 1
                && let Some((&item, first)) = items.iter().next()
            {
                diagnostics.extend(diagnostic(program, package, dep, item, first, &uses));
            }
        }
    }
    diagnostics
}

#[derive(Default)]
struct Uses {
    /// The items of a dependency that a package uses, with the first use.
    items: BTreeMap<(NodeId, NodeId), BTreeMap<ItemId, Location>>,
    /// Pairs where the package re-exports a module or the whole dependency.
    whole: HashSet<(NodeId, NodeId)>,
    /// The packages whose production code uses each item.
    users: BTreeMap<ItemId, BTreeSet<NodeId>>,
}

impl Uses {
    fn collect(program: &Program) -> Uses {
        let mut uses = Uses::default();
        let tree = &program.tree;
        let at = |file: FileId, line: u32, column: u32| {
            Some(Location {
                file: program.file(file)?.path.clone(),
                line,
                column,
                end: None,
            })
        };
        for reference in &program.references {
            if reference.test || tree.is_test(reference.from) {
                continue;
            }
            if let (Some(from), Some(dep)) = (
                tree.package_of(reference.from),
                program
                    .item(reference.item)
                    .and_then(|item| tree.package_of(item.owner)),
            ) && from != dep
            {
                uses.add((from, dep), reference.item, || {
                    at(reference.file, reference.line, reference.column)
                });
            }
        }
        for import in program.import_paths.iter().filter(|import| !import.test) {
            if let (Some(from), Some(file)) = (tree.package_of(import.from), import.file) {
                uses.add((from, import.via), import.target, || {
                    at(file, import.line, import.column)
                });
            }
        }
        for reexport in &program.reexports {
            let Some(from) = tree.package_of(reexport.owner) else {
                continue;
            };
            let pair = (from, reexport.target_package);
            match (reexport.kind, reexport.target, reexport.file) {
                (ReexportKind::Glob, _, _) => {
                    uses.whole.insert(pair);
                }
                (_, Some(target), Some(file)) => {
                    uses.add(pair, target, || at(file, reexport.line, reexport.column));
                }
                _ => {}
            }
        }
        uses
    }

    fn add(&mut self, pair: (NodeId, NodeId), item: ItemId, at: impl FnOnce() -> Option<Location>) {
        self.users.entry(item).or_default().insert(pair.0);
        if let Entry::Vacant(slot) = self.items.entry(pair).or_default().entry(item)
            && let Some(location) = at()
        {
            slot.insert(location);
        }
    }
}

fn diagnostic(
    program: &Program,
    package: NodeId,
    dep: NodeId,
    item: ItemId,
    first: &Location,
    uses: &Uses,
) -> Option<Diagnostic> {
    let tree = &program.tree;
    let here = &tree.node(package)?.name;
    let there = &tree.node(dep)?.name;
    let path = item_display(program, item)?;
    let mut evidence = vec![format!(
        "the only item of `{there}` that production code of `{here}` uses is `{path}`"
    )];
    if let Some(at) = item_location(program, item) {
        evidence.push(format!("`{path}` is defined at {}", clickable(&at)));
    }
    let others: Vec<&str> = uses
        .users
        .get(&item)
        .into_iter()
        .flatten()
        .filter(|&&user| user != package)
        .filter_map(|&user| tree.node(user).map(|node| node.name.as_str()))
        .collect();
    let fix = if others.is_empty() {
        evidence.push(format!("no other workspace crate uses `{path}`"));
        format!(
            "move `{path}` into `{here}` and remove `{there}` from the `[dependencies]` of `{here}`"
        )
    } else {
        evidence.push(format!(
            "`{path}` is also used by `{}`",
            others.join("`, `")
        ));
        format!(
            "move `{path}` into a crate that `{here}` and its other users already depend on, and remove `{there}` from the `[dependencies]` of `{here}`"
        )
    };
    Some(Diagnostic {
        lint: Lint::DependencyForOneItem,
        key: format!("{here} -> {there}"),
        message: format!("`{here}` depends on `{there}` for one item, `{path}`"),
        location: Some(first.clone()),
        evidence,
        fix,
        legit_if: legit(
            Lint::DependencyForOneItem,
            &format!(
                "`{there}` is a small crate that owns `{path}`, and `{here}` depends on it on purpose"
            ),
        ),
    })
}
