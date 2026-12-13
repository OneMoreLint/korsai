use std::cmp::Reverse;
use std::collections::{BTreeMap, BTreeSet, HashMap};

use super::report::{HELD_IN_MIND, counted, listed, module_location};
use super::{Diagnostic, Lint};
use crate::facts::{ItemId, ItemKind, NodeId, NodeKind, Program, Tree};
use crate::graph::{Graph, ThingId};

const BREAK_EVEN: usize = 1;

pub fn check(program: &Program, graph: &Graph) -> Vec<Diagnostic> {
    let tree = &program.tree;
    let judged = judged(program);
    let home = |item: ItemId| graph.thing_of(item).map(|thing| graph.thing(thing).home);
    let working = |item: ItemId| {
        let function = program.item(item);
        function.kind == ItemKind::Function && !function.trait_impl && !program.wrappers.contains_key(&item)
    };
    let mut total: HashMap<NodeId, usize> = HashMap::new();
    for index in 0..program.items.len() {
        let item = ItemId::new(index);
        if let Some(home) = home(item).filter(|_| working(item)) {
            for module in modules_around(tree, home).filter(|m| judged.contains(m)) {
                *total.entry(module).or_default() += 1;
            }
        }
    }
    let mut shown: HashMap<NodeId, BTreeSet<ItemId>> = HashMap::new();
    for usage in &graph.uses {
        let Some(at) = home(usage.item).filter(|_| working(usage.item)) else {
            continue;
        };
        let Some(reference) = program.references.get(usage.reference) else {
            continue;
        };
        let user = usage.user.map_or(reference.from, |user| graph.thing(user).home);
        for module in modules_around(tree, at) {
            if within(tree, user, module) {
                break;
            }
            if judged.contains(&module) {
                shown.entry(module).or_default().insert(usage.item);
            }
        }
    }
    let known = types_known(program, graph);
    let mut shallow_mods: BTreeSet<NodeId> = BTreeSet::new();
    let mut candidates: Vec<(NodeId, usize, &BTreeSet<ItemId>, Vec<String>)> = Vec::new();
    for module in judged {
        let total = total.get(&module).copied().unwrap_or(0);
        let Some(shown) = shown.get(&module) else {
            continue;
        };
        let hidden = total.saturating_sub(shown.len());
        let notes = too_long(&lists(program, graph, &known, module, shown));
        let shallow = shown.len() > HELD_IN_MIND && !notes.is_empty() && hidden <= shown.len() * BREAK_EVEN;
        if shallow {
            shallow_mods.insert(module);
            candidates.push((module, total, shown, notes));
        }
    }
    let mut diagnostics = Vec::new();
    for (module, total, shown, notes) in candidates {
        let shadowed_by_child = shallow_mods.iter().any(|&child| {
            child != module
                && within(tree, child, module)
                && shown
                    .iter()
                    .filter(|&&item| home(item).is_none_or(|h| !within(tree, h, child)))
                    .count()
                    <= HELD_IN_MIND
        });
        if shadowed_by_child {
            continue;
        }
        let name = tree.display(module);
        diagnostics.push(Diagnostic {
            lint: Lint::ShallowModule,
            key: name.clone(),
            message: format!(
                "`{name}` is shallow: it shows {} of its {}",
                shown.len(),
                counted(total, "function")
            ),
            location: module_location(program, module),
            notes,
        });
    }
    diagnostics
}

fn types_known(program: &Program, graph: &Graph) -> HashMap<ThingId, BTreeSet<ThingId>> {
    let kind = |thing: ThingId| program.item(graph.thing(thing).item).kind;
    let mut known: HashMap<ThingId, BTreeSet<ThingId>> = HashMap::new();
    for usage in &graph.uses {
        if let (Some(user), Some(used)) = (usage.user, graph.thing_of(usage.item))
            && kind(user) == ItemKind::Function
            && kind(used) == ItemKind::Type
        {
            known.entry(user).or_default().insert(used);
        }
    }
    known
}

fn lists(
    program: &Program,
    graph: &Graph,
    known: &HashMap<ThingId, BTreeSet<ThingId>>,
    module: NodeId,
    shown: &BTreeSet<ItemId>,
) -> Vec<(String, Vec<String>)> {
    let name = |item: ItemId| program.item(item).name.clone();
    let of_module = |ty: &ThingId| within(&program.tree, graph.thing(*ty).home, module);
    let mut lists: BTreeMap<ThingId, Vec<String>> = BTreeMap::new();
    for &function in shown {
        let Some(thing) = graph.thing_of(function) else {
            continue;
        };
        let mut on = vec![thing];
        if graph.thing(thing).item == function {
            let types: Vec<ThingId> = known
                .get(&thing)
                .into_iter()
                .flatten()
                .filter(|ty| of_module(ty))
                .copied()
                .collect();
            if !types.is_empty() {
                on = types;
            }
        }
        for list in on {
            lists.entry(list).or_default().push(name(function));
        }
    }
    let mut lists: Vec<(String, Vec<String>)> = lists
        .into_iter()
        .map(|(thing, mut functions)| {
            functions.sort();
            (name(graph.thing(thing).item), functions)
        })
        .collect();
    lists.sort();
    lists.sort_by_key(|(_, functions)| Reverse(functions.len()));
    lists
}

fn too_long(lists: &[(String, Vec<String>)]) -> Vec<String> {
    let mut notes = Vec::new();
    if lists.len() > HELD_IN_MIND {
        let names: Vec<String> = lists.iter().map(|(thing, _)| thing.clone()).collect();
        notes.push(format!("shows {}: {}", counted(lists.len(), "thing"), listed(&names)));
    }
    for (thing, functions) in lists {
        if functions.len() > HELD_IN_MIND {
            notes.push(format!(
                "`{thing}` shows {}: {}",
                counted(functions.len(), "function"),
                listed(functions)
            ));
        }
    }
    notes
}

fn judged(program: &Program) -> BTreeSet<NodeId> {
    let tree = &program.tree;
    let mut children: HashMap<NodeId, Vec<NodeId>> = HashMap::new();
    for id in tree.ids() {
        if let Some(parent) = tree.parent(id).filter(|_| !tree.is_test(id)) {
            children.entry(parent).or_default().push(id);
        }
    }
    let judged: BTreeSet<NodeId> = tree
        .ids()
        .filter(|&id| {
            !tree.is_test(id)
                && !is_generated_module(program, id)
                && match tree.node(id).kind {
                    NodeKind::Package => true,
                    NodeKind::Module => children.contains_key(&id),
                    NodeKind::Workspace => false,
                }
        })
        .collect();
    let holders: BTreeSet<NodeId> = program.items.iter().map(|item| item.owner).collect();
    let passes_on = |id: &NodeId| {
        !holders.contains(id)
            && matches!(children.get(id).map(Vec::as_slice), Some([only]) if judged.contains(only))
    };
    judged.iter().copied().filter(|id| !passes_on(id)).collect()
}

fn modules_around(tree: &Tree, node: NodeId) -> impl Iterator<Item = NodeId> + '_ {
    let package = tree.package_of(node);
    tree.ancestors(node)
        .take_while(move |&a| tree.package_of(a) == package && tree.node(a).kind != NodeKind::Workspace)
}

fn within(tree: &Tree, node: NodeId, module: NodeId) -> bool {
    tree.is_within(node, module) && tree.package_of(node) == tree.package_of(module)
}

fn is_generated_module(program: &Program, module: NodeId) -> bool {
    let mut generated_lines = 0usize;
    let mut total_lines = 0usize;
    for file in &program.files {
        if !file.test && within(&program.tree, file.module, module) {
            total_lines += file.prod_lines;
            if file.generated {
                generated_lines += file.prod_lines;
            }
        }
    }
    total_lines > 0 && generated_lines * 2 >= total_lines
}
