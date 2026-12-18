use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};

use crate::facts::{ItemFlags, ItemId, ItemKind, NodeId, Program};
use crate::graph::{Graph, ThingId, Use};
use crate::lints::report::{HELD_IN_MIND, clickable, counted, item_display, legit, listed};
use crate::lints::{Diagnostic, Lint, Location};

pub fn check(program: &Program, graph: &Graph) -> Vec<Diagnostic> {
    let mut fields_by_type: BTreeMap<ItemId, (ThingId, Vec<ItemId>)> = BTreeMap::new();
    for (id, item) in program.iter_items() {
        if item.kind != ItemKind::Field
            || program.field(id).holds_nothing()
            || program.dev_only_gate(id).is_some()
            || item
                .file
                .and_then(|file| program.file(file))
                .is_some_and(|file| file.generated)
            || program
                .tree
                .package_of(item.owner)
                .is_some_and(|pkg| program.dev_only_packages.contains(&pkg))
        {
            continue;
        }
        let Some(owner_type) = item.parent.filter(|&parent| is_type(program, parent)) else {
            continue;
        };
        let Some(thing) = graph.thing_of(id) else {
            continue;
        };
        fields_by_type
            .entry(owner_type)
            .or_insert_with(|| (thing, Vec::new()))
            .1
            .push(id);
    }
    let mut outside: HashMap<ItemId, Vec<&Use>> = HashMap::new();
    let mut working: HashSet<ItemId> = HashSet::new();
    for usage in &graph.uses {
        let Some(field) = program.item(usage.item) else {
            continue;
        };
        if field.kind != ItemKind::Field {
            continue;
        }
        if let Some(reference) = program.references.get(usage.reference)
            && (reference
                .holder
                .is_some_and(|holder| program.dev_only_gate(holder).is_some())
                || program
                    .tree
                    .package_of(reference.from)
                    .is_some_and(|pkg| program.dev_only_packages.contains(&pkg)))
        {
            continue;
        }
        let Some(owner) = graph.thing_of(usage.item) else {
            continue;
        };
        let tangle = graph.tangle_of(owner);
        let insider = usage.user.is_some_and(|user| {
            user == owner || (tangle.is_some() && graph.tangle_of(user) == tangle)
        });
        if !insider {
            outside.entry(usage.item).or_default().push(usage);
        } else if usage.user == Some(owner)
            && works(program, usage)
            && let Some(declaring) = field.parent.filter(|&parent| is_type(program, parent))
        {
            working.insert(declaring);
        }
    }
    let mut diagnostics = Vec::new();
    for (owner_type, (thing, type_fields)) in fields_by_type {
        if program
            .item(owner_type)
            .is_none_or(|item| item.flags.contains(ItemFlags::CLI_DTO))
        {
            continue;
        }
        let kept = type_fields
            .iter()
            .any(|&field| !program.field(field).may_escape && !outside.contains_key(&field));
        if !kept || !working.contains(&owner_type) {
            continue;
        }
        let Some(owner_home) = graph.thing(thing).map(|thing| thing.home) else {
            continue;
        };
        for &field in &type_fields {
            let field_private = !program.field(field).may_escape;
            let uses: Vec<&Use> = outside
                .get(&field)
                .into_iter()
                .flatten()
                .copied()
                .filter(|usage| !is_benign_access(program, usage, field_private, owner_home))
                .collect();
            if uses.is_empty() {
                continue;
            }
            let others = others(program, field, &type_fields, &outside);
            diagnostics.extend(diagnostic(
                program, graph, owner_type, thing, field, &uses, &others,
            ));
        }
    }
    diagnostics
}

fn is_benign_access(
    program: &Program,
    usage: &Use,
    field_private: bool,
    owner_home: NodeId,
) -> bool {
    if usage.copies || is_wrapper_adapter(program, usage) || is_read_only_accessor(program, usage) {
        return true;
    }
    field_private
        && usage.through.is_none()
        && program
            .references
            .get(usage.reference)
            .is_some_and(|r| r.from == owner_home)
}

fn is_wrapper_adapter(program: &Program, usage: &Use) -> bool {
    usage.through.is_some_and(|wrapper| {
        matches!(
            bare_name(program, wrapper).as_deref(),
            Some("get_mut" | "into_inner")
        )
    })
}

fn is_read_only_accessor(program: &Program, usage: &Use) -> bool {
    usage.through.is_some_and(|wrapper| {
        matches!(
            program.wrappers.get(&wrapper),
            Some(crate::facts::Wrapper::Accessor { to_read: true, .. })
        )
    })
}

fn works(program: &Program, usage: &Use) -> bool {
    program
        .references
        .get(usage.reference)
        .and_then(|reference| reference.holder)
        .and_then(|holder| program.item(holder))
        .is_some_and(|holder| {
            holder.kind == ItemKind::Function && holder.flags.contains(ItemFlags::TAKES_SELF)
        })
}

fn others(
    program: &Program,
    field: ItemId,
    fields: &[ItemId],
    outside: &HashMap<ItemId, Vec<&Use>>,
) -> Vec<String> {
    let (mut known, mut kept) = (Vec::new(), Vec::new());
    for &other in fields.iter().filter(|&&other| other != field) {
        match outside.get(&other) {
            None if !program.field(other).may_escape => kept.extend(bare_name(program, other)),
            Some(uses) if uses.iter().any(|usage| !usage.copies) => {
                known.extend(bare_name(program, other));
            }
            None | Some(_) => {}
        }
    }
    let mut others = Vec::new();
    if !known.is_empty() {
        others.push(format!("also known outside: {}", listed(&known)));
    }
    if !kept.is_empty() {
        others.push(format!("kept: {}", listed(&kept)));
    }
    others
}

fn bare_name(program: &Program, field: ItemId) -> Option<String> {
    let name = &program.item(field)?.name;
    Some(name.rsplit("::").next().unwrap_or(name).to_owned())
}

fn is_type(program: &Program, id: ItemId) -> bool {
    program
        .item(id)
        .is_some_and(|item| item.kind == ItemKind::Type)
}

fn diagnostic(
    program: &Program,
    graph: &Graph,
    owner_type: ItemId,
    thing: ThingId,
    field: ItemId,
    uses: &[&Use],
    others: &[String],
) -> Option<Diagnostic> {
    let tree = &program.tree;
    let mut sites: BTreeMap<(String, u32), (u32, String)> = BTreeMap::new();
    let mut places: BTreeMap<NodeId, BTreeSet<(String, u32)>> = BTreeMap::new();
    for usage in uses {
        let Some(reference) = program.references.get(usage.reference) else {
            continue;
        };
        let from = match reference.holder {
            Some(holder) => item_display(program, holder),
            None => Some(tree.display(reference.from)),
        };
        let Some(from) = from else {
            continue;
        };
        let through = match usage.through {
            Some(wrapper) => {
                let Some(wrapper) = program.item(wrapper) else {
                    continue;
                };
                format!(", through `{}`", wrapper.name)
            }
            None => String::new(),
        };
        let Some(file) = program.file(reference.file) else {
            continue;
        };
        // One place per line: the first reference on it gives the column.
        let site_key = (file.path.clone(), reference.line);
        places
            .entry(reference.from)
            .or_default()
            .insert(site_key.clone());
        sites
            .entry(site_key)
            .or_insert((reference.column, format!("`{from}`{through}")));
    }
    let home = tree.display(graph.thing(thing)?.home);
    let type_name = &program.item(owner_type)?.name;
    let field_name = &program.item(field)?.name;
    // The first place is the finding's location, so it needs none of its own.
    let mut evidence: Vec<String> = sites
        .iter()
        .take(HELD_IN_MIND)
        .enumerate()
        .map(|(index, ((file, line), (column, user)))| {
            if index == 0 {
                return format!("used here by {user}");
            }
            let at = Location::at(file.clone(), *line, *column);
            format!("{}: used by {user}", clickable(&at))
        })
        .collect();
    if sites.len() > HELD_IN_MIND {
        evidence.push(format!(
            "and {}",
            counted(sites.len() - HELD_IN_MIND, "more place")
        ));
    }
    evidence.extend(others.iter().cloned());
    let mut outsiders: Vec<String> = sites
        .values()
        .filter_map(|(_, user)| user.split(", through").next())
        .map(str::to_owned)
        .collect();
    outsiders.sort_unstable();
    outsiders.dedup();
    Some(Diagnostic {
        edits: Vec::new(),
        lint: Lint::FieldLeak,
        key: format!("{home}::{field_name}"),
        message: format!(
            "`{field_name}` is known outside `{type_name}`: {} in {}",
            counted(sites.len(), "place"),
            counted(places.len(), "module")
        ),
        location: sites
            .first_key_value()
            .map(|((file, line), (column, _))| Location::at(file.clone(), *line, *column)),
        evidence,
        fix: format!(
            "make `{field_name}` private and move the code in {} that uses it into methods of `{type_name}`",
            listed(&outsiders)
        ),
        legit_if: legit(
            Lint::FieldLeak,
            &format!(
                "`{type_name}` is plain data with no invariant tying `{field_name}` to its other fields"
            ),
        ),
    })
}
