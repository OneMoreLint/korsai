use std::collections::btree_map::Entry;
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet, VecDeque};

use super::{Lint, Location};
use crate::diagnostic::{Change, Edit};
use crate::facts::{
    FileId, Item, ItemFlags, ItemId, ItemKind, NodeId, Program, RefFlags, Reference,
};
use crate::graph::{Graph, ThingId};
use crate::wire::CanonicalKey;

pub const HELD_IN_MIND: usize = 7;

#[derive(Default)]
pub struct Tie {
    items: BTreeSet<ItemId>,
    written: BTreeMap<NodeId, (String, u32, u32)>,
}

impl Tie {
    pub fn add(&mut self, program: &Program, item: ItemId, reference: &Reference, module: NodeId) {
        self.items.insert(item);
        let Some(path) = program.file(reference.file).map(|file| &file.path) else {
            return;
        };
        let candidate = (path.as_str(), reference.line, reference.column);
        match self.written.entry(module) {
            Entry::Vacant(entry) => {
                entry.insert((path.clone(), reference.line, reference.column));
            }
            Entry::Occupied(mut entry) => {
                let first = entry.get_mut();
                if candidate < (first.0.as_str(), first.1, first.2) {
                    first.0.clone_from(path);
                    first.1 = reference.line;
                    first.2 = reference.column;
                }
            }
        }
    }

    fn cost(&self) -> usize {
        self.items.len()
    }

    fn site(&self) -> Option<Location> {
        self.written
            .values()
            .min()
            .map(|(file, line, column)| Location::at(file.clone(), *line, *column))
    }

    /// The tie in words, with where it is written unless it is `here`, at the finding's
    /// location.
    fn note(
        &self,
        program: &Program,
        verb: &str,
        (from, to): &(String, String),
        here: bool,
    ) -> String {
        let site = self.site();
        let firsts: BTreeSet<&(String, u32, u32)> = self.written.values().collect();
        let elsewhere: Vec<String> = firsts
            .into_iter()
            .filter(|(file, line, _)| {
                site.as_ref()
                    .is_none_or(|site| (file, *line) != (&site.file, site.line))
            })
            .map(|(file, line, column)| format!("{file}:{line}:{column}"))
            .collect();
        let also = if elsewhere.is_empty() {
            String::new()
        } else {
            format!("; also at {}", listed(&elsewhere))
        };
        let at = site
            .as_ref()
            .filter(|_| !here)
            .map_or_else(String::new, |site| format!("{}: ", clickable(site)));
        format!(
            "{at}`{from}` {verb} `{to}` by {}: {}{also}",
            counted(self.items.len(), "item"),
            listed(&names(program, &self.items))
        )
    }
}

fn names(program: &Program, items: &BTreeSet<ItemId>) -> Vec<String> {
    items
        .iter()
        .filter_map(|&item| program.item(item))
        .map(|item| item.name.clone())
        .collect()
}

pub struct Circle {
    /// Where the thinnest tie is written.
    pub location: Option<Location>,
    pub evidence: Vec<String>,
    /// The tie with the fewest items, where the circle is cheapest to cut: "`a` uses `b` only
    /// through `X`".
    pub thinnest: Option<String>,
}

pub fn circle_report(
    program: &Program,
    verb: &str,
    mut ties: Vec<(u8, (String, String), &Tie)>,
) -> Circle {
    ties.sort_by(|(rank_a, a, tie_a), (rank_b, b, tie_b)| {
        (rank_a, tie_a.cost(), a).cmp(&(rank_b, tie_b.cost(), b))
    });
    // The first tie is the thinnest (among the highest-priority rank) and the finding's location.
    let mut notes: Vec<String> = ties
        .iter()
        .take(HELD_IN_MIND)
        .enumerate()
        .map(|(index, (_, names, tie))| tie.note(program, verb, names, index == 0))
        .collect();
    push_overflow(&mut notes, ties.len(), "more tie");
    let circle = shortest_circle(&ties);
    let steps: Vec<String> = circle
        .iter()
        .filter_map(|&at| ties.get(at))
        .map(|(_, (from, to), _)| format!("{from} -> {to}"))
        .collect();
    if !steps.is_empty() {
        notes.push(format!("circle: {}", steps.join(", ")));
    }
    let thinnest = ties.first().map(|(_, (from, to), tie)| {
        let items: Vec<String> = names(program, &tie.items)
            .into_iter()
            .map(|name| format!("`{name}`"))
            .collect();
        format!("`{from}` {verb} `{to}` only through {}", listed(&items))
    });
    Circle {
        location: ties.first().and_then(|(_, _, tie)| tie.site()),
        evidence: notes,
        thinnest,
    }
}

fn shortest_circle(ties: &[(u8, (String, String), &Tie)]) -> Vec<usize> {
    let Some((_, (start, end), _)) = ties.first() else {
        return Vec::new();
    };
    let mut reached: BTreeMap<&str, Option<usize>> = BTreeMap::from([(end.as_str(), None)]);
    let mut queue = VecDeque::from([end.as_str()]);
    while let Some(at) = queue.pop_front().filter(|&at| at != start) {
        for (index, (_, (from, to), _)) in ties.iter().enumerate() {
            if from == at && !reached.contains_key(to.as_str()) {
                reached.insert(to, Some(index));
                queue.push_back(to);
            }
        }
    }
    if !reached.contains_key(start.as_str()) {
        return Vec::new();
    }
    let mut circle = vec![];
    let mut at = start.as_str();
    while let Some(&Some(index)) = reached.get(at) {
        circle.push(index);
        let Some((_, (from, _), _)) = ties.get(index) else {
            break;
        };
        at = from;
    }
    circle.push(0);
    circle.reverse();
    circle
}

/// A `legit_if` text: when the code is fine as it is, then the suppression comment that says so.
pub fn legit(lint: Lint, condition: &str) -> String {
    format!("{condition}; then add `{}`", lint.rule().suppression())
}

/// Production code written by hand: not a test, not from a macro, not in a generated file.
pub fn handwritten(program: &Program, item: &Item) -> bool {
    !item.is_test()
        && !item.flags.contains(ItemFlags::FROM_MACRO)
        && item
            .file
            .and_then(|file| program.file(file))
            .is_some_and(|file| !file.generated && !file.test)
}

/// `module::name` of an item.
pub fn item_display(program: &Program, id: ItemId) -> Option<String> {
    let item = program.item(id)?;
    Some(format!(
        "{}::{}",
        program.tree.display(item.owner),
        item.name
    ))
}

/// What a site is reported under: its holder, else its file.
pub fn subject(program: &Program, file: FileId, holder: Option<ItemId>) -> Option<String> {
    match holder {
        Some(id) => item_display(program, id),
        None => program.file(file).map(|file| file.path.clone()),
    }
}

/// `package::module::name` of a key.
pub fn key_path(key: &CanonicalKey) -> String {
    if key.module.is_empty() {
        format!("{}::{}", key.package, key.name)
    } else {
        format!("{}::{}::{}", key.package, key.module.join("::"), key.name)
    }
}

pub fn clickable(location: &Location) -> String {
    format!("{}:{}:{}", location.file, location.line, location.column)
}

pub fn item_location(program: &Program, id: ItemId) -> Option<Location> {
    let item = program.item(id)?;
    let file = program.file(item.file?)?;
    Some(Location::at(file.path.clone(), item.line, item.column))
}

pub struct Site<'a> {
    pub line: u32,
    pub column: u32,
    pub end: (u32, u32),
    /// The code at the site, as the message lists it.
    pub label: &'a str,
    /// The evidence for the site the finding points at, which needs no location of its own.
    pub here: String,
}

pub struct SiteSummary {
    pub location: Option<Location>,
    pub labels: String,
    pub notes: Vec<String>,
}

/// The finding's location is the first site; its evidence is that site's `here`, then the
/// other sites by location.
pub fn summarize_sites(path: &str, mut sites: Vec<Site<'_>>, more_noun: &str) -> SiteSummary {
    sites.sort_by(|a, b| (a.line, a.column, a.label).cmp(&(b.line, b.column, b.label)));
    let mut notes: Vec<String> = sites
        .iter()
        .take(HELD_IN_MIND)
        .enumerate()
        .map(|(index, site)| {
            if index == 0 {
                site.here.clone()
            } else {
                format!("{path}:{}:{}: `{}`", site.line, site.column, site.label)
            }
        })
        .collect();
    push_overflow(&mut notes, sites.len(), more_noun);
    let mut counts: BTreeMap<&str, usize> = BTreeMap::new();
    for site in &sites {
        *counts.entry(site.label).or_default() += 1;
    }
    let mut ranked: Vec<(usize, &str)> = counts
        .into_iter()
        .map(|(label, count)| (count, label))
        .collect();
    ranked.sort_by(|(a, la), (b, lb)| b.cmp(a).then_with(|| la.cmp(lb)));
    let named: Vec<String> = ranked
        .iter()
        .map(|(_, label)| format!("`{label}`"))
        .collect();
    let location = sites.first().map(|site| Location {
        file: path.to_owned(),
        line: site.line,
        column: site.column,
        end: Some(site.end),
    });
    SiteSummary {
        location,
        labels: listed(&named),
        notes,
    }
}

pub fn full_name(program: &Program, graph: &Graph, thing: ThingId) -> Option<String> {
    let thing = graph.thing(thing)?;
    Some(format!(
        "{}::{}",
        program.tree.display(thing.home),
        program.item(thing.item)?.name
    ))
}

pub fn listed(names: &[String]) -> String {
    let shown = names.get(..HELD_IN_MIND).unwrap_or(names).join(", ");
    match names.len().saturating_sub(HELD_IN_MIND) {
        0 => shown,
        more => format!("{shown}, +{more} more"),
    }
}

#[must_use]
pub fn counted(count: usize, noun: &str) -> String {
    if count == 1 {
        format!("1 {noun}")
    } else {
        format!("{count} {noun}s")
    }
}

/// Appends `"and N more <noun>(s)"` when `total` exceeds [`HELD_IN_MIND`].
pub fn push_overflow(evidence: &mut Vec<String>, total: usize, more_noun: &str) {
    if let Some(more) = total.checked_sub(HELD_IN_MIND).filter(|&more| more > 0) {
        evidence.push(format!("and {}", counted(more, more_noun)));
    }
}

/// `id` followed by its enclosing items, bounded against malformed parent cycles.
pub fn ancestors(program: &Program, id: ItemId) -> impl Iterator<Item = ItemId> + '_ {
    std::iter::successors(Some(id), |&current| program.item(current)?.parent).take(16)
}

/// The trailing segment of a `::`-separated item name.
pub fn leaf_name(name: &str) -> &str {
    name.rsplit("::").next().unwrap_or(name)
}

/// The trailing segment of an item's name (without any `Type::` prefix).
pub fn bare_name(program: &Program, id: ItemId) -> Option<&str> {
    Some(leaf_name(&program.item(id)?.name))
}

pub fn module_location(program: &Program, module: NodeId) -> Option<Location> {
    program
        .files
        .iter()
        .filter(|file| !file.test && file.module == module)
        .min_by_key(|file| (module_file_rank(&file.path), file.path.as_str()))
        .map(|file| Location::file_start(file.path.clone()))
}

fn is_entry_file(path: &str) -> bool {
    path == "src/main.rs" || path.ends_with("/src/main.rs")
}

fn module_file_rank(path: &str) -> u8 {
    if path == "src/lib.rs" || path.ends_with("/src/lib.rs") {
        0
    } else if path == "mod.rs" || path.ends_with("/mod.rs") || is_entry_file(path) {
        1
    } else if path.starts_with("examples/") || path.contains("/examples/") {
        3
    } else {
        2
    }
}

/// The edit that rewrites the bare `pub` of `id` as `to`: `pub(crate)`, or nothing for a
/// private definition. None when a macro wrote the `pub`.
pub fn narrow_pub(program: &Program, id: ItemId, to: &str) -> Vec<Edit> {
    let Some(item) = program.item(id) else {
        return Vec::new();
    };
    let (Some(at), Some(file)) = (item.pub_at, item.file.and_then(|file| program.file(file)))
    else {
        return Vec::new();
    };
    // Going private takes the space after `pub` with it.
    let from = if to.is_empty() { "pub " } else { "pub" };
    let width = u32::try_from(from.len()).unwrap_or(u32::MAX);
    vec![Edit {
        file: file.path.clone(),
        start: (at.line, at.column),
        end: (at.line, at.column.saturating_add(width)),
        change: Change::Replace {
            from: from.to_owned(),
            to: to.to_owned(),
        },
    }]
}

/// The edits that delete `ids` with their doc comments and attributes; an item inside
/// another one of `ids` goes with it. None when a macro wrote one of them.
pub fn delete_items(program: &Program, ids: &[ItemId]) -> Vec<Edit> {
    // A type goes with its `impl` blocks, which name it.
    let mut id_set: HashSet<ItemId> = ids.iter().copied().collect();
    let mut extra_impls = Vec::new();
    for &id in ids {
        for &child in program.children(id) {
            if program
                .item(child)
                .is_some_and(|item| item.kind == ItemKind::Impl)
                && id_set.insert(child)
            {
                extra_impls.push(child);
            }
        }
    }
    extra_impls.sort_unstable();
    let mut edits = Vec::new();
    for &id in ids.iter().chain(&extra_impls) {
        let Some(item) = program.item(id) else {
            return Vec::new();
        };
        // An `impl` block sits beside its type in the source, not inside it; a method of a
        // type that goes, inside one of its blocks.
        let inside = item.kind != ItemKind::Impl
            && ancestors(program, id)
                .skip(1)
                .any(|up| id_set.contains(&up));
        if inside {
            continue;
        }
        let (Some((start, end)), Some(file)) =
            (item.extent, item.file.and_then(|file| program.file(file)))
        else {
            return Vec::new();
        };
        edits.push(Edit {
            file: file.path.clone(),
            start: (start.line, start.column),
            end: (end.line, end.column),
            change: Change::Delete,
        });
    }
    edits
}

pub fn is_production_fn(program: &Program, id: ItemId) -> bool {
    program.item(id).is_some_and(|item| {
        item.kind == ItemKind::Function && !item.is_test() && program.dev_only_gate(id).is_none()
    })
}

/// Whether `(file, holder)` lies in handwritten production code (not generated, not test,
/// not in a dev-only package, and not inside a test or dev-only-gated holder).
pub fn is_production_site(program: &Program, file: FileId, holder: Option<ItemId>) -> bool {
    let Some(file) = program.file(file) else {
        return false;
    };
    if file.generated || file.test {
        return false;
    }
    if program
        .tree
        .package_of(file.module)
        .is_some_and(|pkg| program.dev_only_packages.contains(&pkg))
    {
        return false;
    }
    !holder.is_some_and(|holder| {
        program.item(holder).is_some_and(Item::is_test) || program.dev_only_gate(holder).is_some()
    })
}

/// `(holder, item)` of the references that carry none of `skip_ref_flags`.
pub fn reference_edges(
    program: &Program,
    skip_ref_flags: RefFlags,
) -> impl Iterator<Item = (ItemId, ItemId)> + '_ {
    program
        .references
        .iter()
        .filter(move |reference| !reference.flags.intersects(skip_ref_flags))
        .filter_map(|reference| Some((reference.holder?, reference.item)))
}

/// The `edges` between production functions whose callee passes `allow_callee`, by caller,
/// sorted and without repeats.
pub fn production_call_graph(
    program: &Program,
    edges: impl Iterator<Item = (ItemId, ItemId)>,
    allow_callee: impl Fn(&Item) -> bool,
) -> HashMap<ItemId, Vec<ItemId>> {
    call_graph(program, edges, is_production_fn, allow_callee)
}

fn call_graph(
    program: &Program,
    edges: impl Iterator<Item = (ItemId, ItemId)>,
    is_node: impl Fn(&Program, ItemId) -> bool,
    allow_callee: impl Fn(&Item) -> bool,
) -> HashMap<ItemId, Vec<ItemId>> {
    let mut callees: HashMap<ItemId, Vec<ItemId>> = HashMap::new();
    for (caller, callee) in edges {
        if caller != callee
            && is_node(program, caller)
            && is_node(program, callee)
            && program.item(callee).is_some_and(&allow_callee)
        {
            callees.entry(caller).or_default().push(callee);
        }
    }
    for list in callees.values_mut() {
        list.sort_unstable();
        list.dedup();
    }
    callees
}

/// The production functions and constants each production function calls or reads, and what
/// a constant holds for its readers to call, sorted and without repeats. What else a constant
/// references runs while compiling, and the driver leaves it out of the dispatches.
pub fn production_callees(program: &Program) -> HashMap<ItemId, Vec<ItemId>> {
    let edges = reference_edges(program, RefFlags::TEST | RefFlags::DEBUG_ONLY)
        .filter(|&(caller, _)| is_production_fn(program, caller))
        .chain(program.dispatches.iter().copied());
    call_graph(program, edges, is_production_node, |_| true)
}

/// A production function, or a production `const` or `static` (`ItemKind::Constant`).
pub fn is_production_node(program: &Program, id: ItemId) -> bool {
    is_production_fn(program, id)
        || program.item(id).is_some_and(|item| {
            item.kind == ItemKind::Constant
                && !item.is_test()
                && program.dev_only_gate(id).is_none()
        })
}

#[cfg(test)]
mod tests {
    use super::{Tie, is_entry_file, module_file_rank, shortest_circle};

    #[test]
    fn shortest_circle_returns_empty_when_start_is_unreachable() {
        let tie = Tie::default();
        let ties = vec![
            (0, ("a".to_owned(), "b".to_owned()), &tie),
            (0, ("b".to_owned(), "c".to_owned()), &tie),
        ];
        assert_eq!(shortest_circle(&ties), Vec::<usize>::new());

        let cyclic = vec![
            (0, ("a".to_owned(), "b".to_owned()), &tie),
            (0, ("b".to_owned(), "c".to_owned()), &tie),
            (0, ("c".to_owned(), "a".to_owned()), &tie),
        ];
        assert_eq!(shortest_circle(&cyclic), vec![0, 1, 2]);
    }

    #[test]
    fn entry_file_and_examples_respect_path_boundaries() {
        assert!(is_entry_file("src/main.rs"));
        assert!(is_entry_file("crates/app/src/main.rs"));
        assert!(!is_entry_file("foosrc/main.rs"));
        assert!(!is_entry_file("crates/foosrc/main.rs"));

        assert_eq!(module_file_rank("src/lib.rs"), 0);
        assert_eq!(module_file_rank("crates/app/src/lib.rs"), 0);
        assert_eq!(module_file_rank("src/main.rs"), 1);
        assert_eq!(module_file_rank("mod.rs"), 1);
        assert_eq!(module_file_rank("src/foo/mod.rs"), 1);
        assert_eq!(module_file_rank("foosrc/main.rs"), 2);
        assert_eq!(module_file_rank("src/foo.rs"), 2);
        assert_eq!(module_file_rank("examples/a.rs"), 3);
        assert_eq!(module_file_rank("crates/app/examples/a.rs"), 3);
    }
}
