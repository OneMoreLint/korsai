use std::collections::{BTreeMap, BTreeSet};

use crate::facts::{ItemKind, NodeId, Program};
use crate::graph::{Graph, ThingId};
use crate::lints::report::{HELD_IN_MIND, Tie, circle_report, counted, full_name, listed};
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
                .map(|&member| graph.thing(member).home)
                .collect(),
            ties: BTreeMap::new(),
        })
        .collect();
    for usage in &graph.uses {
        if program.item(usage.item).kind == ItemKind::Type {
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
    let mut diagnostics = Vec::new();
    for (members, written) in graph.tangles.iter().zip(written) {
        let all_generated = !written.modules.is_empty()
            && written.modules.iter().all(|&module| {
                let mut has_file = false;
                let all_gen = program
                    .files
                    .iter()
                    .filter(|f| f.module == module)
                    .all(|f| {
                        has_file = true;
                        f.generated
                    });
                has_file && all_gen
            });
        let single_module_recursive_logic = written.modules.len() == 1
            && members.iter().all(|&member| {
                let item_id = graph.thing(member).item;
                let kind = program.item(item_id).kind;
                matches!(kind, ItemKind::Function | ItemKind::Constant)
                    || (kind == ItemKind::Type && program.traits.iter().any(|t| t.item == item_id))
            });
        let static_lookup_table = {
            let mut types = 0usize;
            let mut non_const_or_type = false;
            for &member in members {
                match program.item(graph.thing(member).item).kind {
                    ItemKind::Type => types += 1,
                    ItemKind::Constant => {}
                    _ => {
                        non_const_or_type = true;
                        break;
                    }
                }
            }
            !non_const_or_type && types <= 1
        };
        if !all_generated
            && !single_module_recursive_logic
            && !static_lookup_table
            && (written.modules.len() > 1 || members.len() > HELD_IN_MIND)
        {
            diagnostics.push(diagnostic(program, graph, members, &written));
        }
    }
    diagnostics
}

fn diagnostic(
    program: &Program,
    graph: &Graph,
    members: &[ThingId],
    written: &Written,
) -> Diagnostic {
    let mut names: Vec<String> = members
        .iter()
        .map(|&member| full_name(program, graph, member))
        .collect();
    names.sort();
    let ties = written
        .ties
        .iter()
        .map(|(&(from, to), tie)| {
            let names = (
                full_name(program, graph, from),
                full_name(program, graph, to),
            );
            (names, tie)
        })
        .collect();
    let (location, ties) = circle_report(program, "knows", ties);
    let mut notes = vec![format!("members: {}", listed(&names))];
    if written.modules.len() > 1 {
        let mut modules: Vec<String> = written
            .modules
            .iter()
            .map(|&module| program.tree.display(module))
            .collect();
        modules.sort();
        notes.push(format!("written in: {}", listed(&modules)));
    }
    notes.extend(ties);
    let count = names.len();
    let message = match written.modules.iter().collect::<Vec<_>>()[..] {
        [only] => format!(
            "{count} things know each other in a circle, all in `{}`",
            program.tree.display(*only)
        ),
        _ => format!(
            "{count} things know each other in a circle, across {}",
            counted(written.modules.len(), "module")
        ),
    };
    Diagnostic {
        lint: Lint::Tangle,
        key: names.join(","),
        message,
        location,
        notes,
    }
}
