use std::collections::{BTreeMap, BTreeSet, HashSet};

use crate::facts::{ItemId, ItemKind, NodeId, Program};
use crate::graph::{Graph, ThingId};
use crate::lints::report::{HELD_IN_MIND, Tie, circle_report, counted, full_name, legit, listed};
use crate::lints::{Diagnostic, Lint};

#[derive(Default)]
struct Written {
    modules: BTreeSet<NodeId>,
    ties: BTreeMap<(ThingId, ThingId), Tie>,
}

pub fn check(program: &Program, graph: &Graph) -> Vec<Diagnostic> {
    let mut written: Vec<Written> = graph
        .tangles
        .iter()
        .map(|members| Written {
            modules: members
                .iter()
                .filter_map(|&member| graph.thing(member))
                .map(|thing| thing.home)
                .collect(),
            ties: BTreeMap::new(),
        })
        .collect();
    for usage in &graph.uses {
        if program
            .item(usage.item)
            .is_none_or(|item| item.kind == ItemKind::Type)
        {
            continue;
        }
        let Some(from) = usage.user else { continue };
        let Some(to) = graph.thing_of(usage.item) else {
            continue;
        };
        let Some(tangle) = graph
            .tangle_of(from)
            .filter(|&t| from != to && graph.tangle_of(to) == Some(t))
        else {
            continue;
        };
        let Some(reference) = program.references.get(usage.reference) else {
            continue;
        };
        let Some(written) = written.get_mut(tangle.index()) else {
            continue;
        };
        written.modules.insert(reference.from);
        let tie = written.ties.entry((from, to)).or_default();
        tie.add(program, usage.item, reference, reference.from);
    }
    if graph.tangles.is_empty() {
        return Vec::new();
    }
    let trait_ids: HashSet<ItemId> = program.traits.iter().map(|t| t.item).collect();
    let mut diagnostics = Vec::new();
    for (members, written) in graph.tangles.iter().zip(written) {
        if !is_all_generated(program, &written.modules)
            && !is_single_module_recursion(program, graph, &trait_ids, &written.modules, members)
            && !is_static_lookup_table(program, graph, members)
            && (written.modules.len() > 1 || members.len() > HELD_IN_MIND)
        {
            diagnostics.push(diagnostic(program, graph, members, &written));
        }
    }
    diagnostics
}

fn is_all_generated(program: &Program, modules: &BTreeSet<NodeId>) -> bool {
    !modules.is_empty()
        && modules.iter().all(|&module| {
            let mut files = program
                .files
                .iter()
                .filter(|f| f.module == module)
                .peekable();
            files.peek().is_some() && files.all(|f| f.generated)
        })
}

fn is_single_module_recursion(
    program: &Program,
    graph: &Graph,
    trait_ids: &HashSet<ItemId>,
    modules: &BTreeSet<NodeId>,
    members: &[ThingId],
) -> bool {
    modules.len() == 1
        && members.iter().all(|&member| {
            let Some(item_id) = graph.thing(member).map(|thing| thing.item) else {
                return false;
            };
            program.item(item_id).is_some_and(|item| {
                matches!(item.kind, ItemKind::Function | ItemKind::Constant)
                    || (item.kind == ItemKind::Type && trait_ids.contains(&item_id))
            })
        })
}

fn is_static_lookup_table(program: &Program, graph: &Graph, members: &[ThingId]) -> bool {
    let mut types = 0usize;
    for &member in members {
        match graph
            .thing(member)
            .and_then(|thing| program.item(thing.item))
            .map(|item| item.kind)
        {
            Some(ItemKind::Type) => types += 1,
            Some(ItemKind::Constant) => {}
            _ => return false,
        }
    }
    types <= 1
}

fn diagnostic(
    program: &Program,
    graph: &Graph,
    members: &[ThingId],
    written: &Written,
) -> Diagnostic {
    let mut names: Vec<String> = members
        .iter()
        .filter_map(|&member| full_name(program, graph, member))
        .collect();
    names.sort();
    let ties = written
        .ties
        .iter()
        .filter_map(|(&(from, to), tie)| {
            let names = (
                full_name(program, graph, from)?,
                full_name(program, graph, to)?,
            );
            Some((names, tie))
        })
        .collect();
    let circle = circle_report(program, "knows", ties);
    let mut evidence = vec![format!("members: {}", listed(&names))];
    if written.modules.len() > 1 {
        let mut modules: Vec<String> = written
            .modules
            .iter()
            .map(|&module| program.tree.display(module))
            .collect();
        modules.sort();
        evidence.push(format!("written in: {}", listed(&modules)));
    }
    evidence.extend(circle.evidence);
    let fix = match circle.thinnest {
        Some(thinnest) => format!(
            "cut the circle where it is thinnest: {thinnest}, so move that, or invert the dependency behind a trait or a callback"
        ),
        None => "break the circle: pull the shared core into its own module, or invert one dependency behind a trait or a callback".to_owned(),
    };
    let count = names.len();
    let message = match (written.modules.len(), written.modules.first()) {
        (1, Some(&only)) => format!(
            "{count} things know each other in a circle, all in `{}`",
            program.tree.display(only)
        ),
        _ => format!(
            "{count} things know each other in a circle, across {}",
            counted(written.modules.len(), "module")
        ),
    };
    Diagnostic {
        edits: Vec::new(),
        lint: Lint::Tangle,
        key: names.join(","),
        message,
        location: circle.location,
        evidence,
        fix,
        legit_if: legit(
            Lint::Tangle,
            "the circle is one concept, such as a recursive data structure and the functions that walk it",
        ),
    }
}
