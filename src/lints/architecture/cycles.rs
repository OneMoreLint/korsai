use std::collections::{BTreeMap, BTreeSet};

use crate::facts::{ItemId, ItemKind, NodeId, NodeKind, Program, Reference, Tree};
use crate::graph::circles;
use crate::lints::report::{Tie, circle_report, counted, legit, listed};
use crate::lints::{Diagnostic, Lint};

pub fn check(program: &Program) -> Vec<Diagnostic> {
    let tree = &program.tree;
    let mut ties: BTreeMap<NodeId, BTreeMap<(NodeId, NodeId), Tie>> = BTreeMap::new();
    for reference in program
        .references
        .iter()
        .filter(|r| !r.test && !r.foreign_macro)
    {
        let Some(item) = program.item(reference.item) else {
            continue;
        };
        if item.in_test_scope() || item.kind == ItemKind::Type {
            continue;
        }
        if let Some((parent, user, used)) = siblings(tree, reference.from, item.owner) {
            if is_split_inherent_method(program, reference.item, user) {
                continue;
            }
            ties.entry(parent)
                .or_default()
                .entry((user, used))
                .or_default()
                .add(program, reference.item, reference, user);
        }
    }
    let mut diagnostics = Vec::new();
    for (parent, ties) in ties {
        let mut children: Vec<NodeId> = ties.keys().flat_map(|&(a, b)| [a, b]).collect();
        children.sort();
        children.dedup();
        let mut uses = vec![Vec::new(); children.len()];
        for &(user, used) in ties.keys() {
            if let (Ok(user), Ok(used)) =
                (children.binary_search(&user), children.binary_search(&used))
                && let Some(list) = uses.get_mut(user)
            {
                list.push(used);
            }
        }
        for circle in circles(&uses) {
            let members: Vec<NodeId> = circle
                .into_iter()
                .filter_map(|at| children.get(at).copied())
                .collect();
            diagnostics.push(diagnostic(program, parent, &members, &ties));
        }
    }
    diagnostics
}

fn is_split_inherent_method(program: &Program, item_id: ItemId, user: NodeId) -> bool {
    let Some(item) = program.item(item_id) else {
        return false;
    };
    if item.kind != ItemKind::Function || item.trait_impl {
        return false;
    }
    let Some(parent_id) = item.parent else {
        return false;
    };
    let Some(parent) = program.item(parent_id) else {
        return false;
    };
    parent.kind == ItemKind::Type
        && program.tree.package_of(parent.owner) == program.tree.package_of(user)
        && (program.tree.is_within(parent.owner, user)
            || (program.tree.is_within(user, parent.owner)
                && program.tree.is_within(item.owner, parent.owner)))
}

/// The circle of sibling modules that moving the items of an `impl` block into `destination`
/// closes, from the module that holds `destination` back to it: a module that the items use
/// reaches `destination` through the code that stays. A
/// reference outside an item, such as a `use` line or the header of an `impl`, counts on neither
/// side. An inherent method counts as code of its type's module, wherever it is written.
pub(super) fn move_closes_circle(
    program: &Program,
    destination: NodeId,
    in_block: impl Fn(ItemId) -> bool,
) -> Option<Vec<NodeId>> {
    let tree = &program.tree;
    let structural = |reference: &&Reference| {
        !reference.test
            && !reference.foreign_macro
            && reference.holder.is_some()
            && program
                .item(reference.item)
                .is_some_and(|item| !item.is_test() && item.kind != ItemKind::Impl)
    };
    let reached: BTreeSet<NodeId> = program
        .references
        .iter()
        .filter(structural)
        .filter(|reference| reference.holder.is_some_and(&in_block))
        .filter_map(|reference| home(program, reference.item))
        .collect();
    let mut tried = BTreeSet::new();
    for module in reached {
        let Some((parent, target, start)) = siblings(tree, destination, module) else {
            continue;
        };
        if !tried.insert((parent, start)) {
            continue;
        }
        let mut edges: BTreeMap<NodeId, BTreeSet<NodeId>> = BTreeMap::new();
        for reference in program
            .references
            .iter()
            .filter(structural)
            .filter(|reference| !reference.holder.is_some_and(&in_block))
        {
            let (Some(from), Some(to)) = (
                reference.holder.and_then(|holder| home(program, holder)),
                home(program, reference.item),
            ) else {
                continue;
            };
            if let Some((common, from, to)) = siblings(tree, from, to)
                && common == parent
            {
                edges.entry(from).or_default().insert(to);
            }
        }
        let mut came_from: BTreeMap<NodeId, NodeId> = BTreeMap::new();
        let mut seen = BTreeSet::from([start]);
        let mut queue = vec![start];
        while let Some(at) = queue.pop() {
            if at == target {
                let mut circle = vec![target];
                let mut back = at;
                while let Some(&previous) = came_from.get(&back) {
                    circle.push(previous);
                    back = previous;
                }
                circle.reverse();
                circle.insert(0, target);
                return Some(circle);
            }
            for &next in edges.get(&at).into_iter().flatten() {
                if seen.insert(next) {
                    came_from.insert(next, at);
                    queue.push(next);
                }
            }
        }
    }
    None
}

fn home(program: &Program, item_id: ItemId) -> Option<NodeId> {
    let item = program.item(item_id)?;
    let type_home = item
        .parent
        .and_then(|parent| program.item(parent))
        .filter(|parent| {
            item.kind == ItemKind::Function
                && !item.trait_impl
                && parent.kind == ItemKind::Type
                && program.tree.package_of(parent.owner) == program.tree.package_of(item.owner)
        });
    Some(type_home.map_or(item.owner, |parent| parent.owner))
}

fn siblings(tree: &Tree, a: NodeId, b: NodeId) -> Option<(NodeId, NodeId, NodeId)> {
    let parent = tree.common_ancestor(a, b);
    if parent == a || parent == b || tree.node(parent)?.kind == NodeKind::Workspace {
        return None;
    }
    let child = |of: NodeId| {
        tree.ancestors(of)
            .find(|&node| tree.parent(node) == Some(parent))
    };
    Some((parent, child(a)?, child(b)?))
}

fn diagnostic(
    program: &Program,
    parent: NodeId,
    members: &[NodeId],
    ties: &BTreeMap<(NodeId, NodeId), Tie>,
) -> Diagnostic {
    let tree = &program.tree;
    let name = |module: NodeId| tree.node(module).map(|node| node.name.clone());
    let mut names: Vec<String> = members.iter().filter_map(|&member| name(member)).collect();
    names.sort();
    let mut keys: Vec<String> = members.iter().map(|&m| tree.display(m)).collect();
    keys.sort();
    let inside = ties
        .iter()
        .filter(|((user, used), _)| members.contains(user) && members.contains(used))
        .filter_map(|(&(user, used), tie)| Some(((name(user)?, name(used)?), tie)))
        .collect();
    let circle = circle_report(program, "uses", inside);
    let mut evidence = vec![format!("members: {}", listed(&names))];
    evidence.extend(circle.evidence);
    let fix = match circle.thinnest {
        Some(thinnest) => format!(
            "cut the circle where it is thinnest: {thinnest}, so move that into a module both can use, or merge the modules"
        ),
        None => {
            "move the items the modules share into a lower module, or merge the modules".to_owned()
        }
    };
    Diagnostic {
        edits: Vec::new(),
        lint: Lint::ModuleCycle,
        key: keys.join(","),
        message: format!(
            "{} in `{}` use each other in a circle",
            counted(members.len(), "module"),
            tree.display(parent)
        ),
        location: circle.location,
        evidence,
        fix,
        legit_if: legit(
            Lint::ModuleCycle,
            "the modules are one unit split into files for size, and neither is used on its own",
        ),
    }
}
