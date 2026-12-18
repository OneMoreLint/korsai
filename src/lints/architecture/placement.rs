use std::collections::{BTreeSet, HashMap};

use crate::diagnostic::Edit;
use crate::facts::{Item, ItemFlags, ItemId, ItemKind, NodeId, Program, Visibility, Wrapper};
use crate::graph::Graph;
use crate::lints::architecture::cycles::MoveCycleIndex;
use crate::lints::report::{
    clickable, handwritten, item_display, item_location, legit, listed, narrow_pub,
};
use crate::lints::{Diagnostic, Lint};

#[allow(clippy::too_many_lines)]
pub fn impls_away(
    program: &Program,
    graph: &Graph,
    generated: &dyn Fn(&str) -> bool,
) -> Vec<Diagnostic> {
    let local_traits: HashMap<ItemId, ItemId> = program
        .trait_impls
        .iter()
        .filter(|imp| !imp.test)
        .filter_map(|imp| Some((imp.impl_item?, imp.trait_item)))
        .collect();
    let mut move_index: Option<MoveCycleIndex> = None;
    let mut diagnostics = Vec::new();
    for (id, item) in program.iter_items() {
        if item.kind != ItemKind::Impl || !handwritten(program, item) {
            continue;
        }
        let Some(self_type) = item.parent.filter(|&parent| {
            program
                .item(parent)
                .is_some_and(|item| item.kind == ItemKind::Type)
        }) else {
            continue;
        };
        if program
            .item(self_type)
            .and_then(|item| item.file)
            .and_then(|file| program.file(file))
            .is_some_and(|file| file.generated || generated(&file.path))
        {
            continue;
        }
        let Some(type_home) = program.item(self_type).map(|item| item.owner) else {
            continue;
        };
        // A module inside the type's own sees its private fields: splitting a long `impl`
        // into files under the type's module is not moving it away.
        if program.tree.is_within(item.owner, type_home) {
            continue;
        }
        let is_trait_impl = item.flags.contains(ItemFlags::TRAIT_IMPL);
        let trait_item = if is_trait_impl {
            let Some(&trait_item) = local_traits.get(&id) else {
                continue;
            };
            if program
                .item(trait_item)
                .is_none_or(|trait_def| program.tree.is_within(item.owner, trait_def.owner))
            {
                continue;
            }
            Some(trait_item)
        } else {
            None
        };
        let move_index = move_index.get_or_insert_with(|| MoveCycleIndex::new(program));
        let block_holders: Vec<ItemId> = program
            .children(self_type)
            .iter()
            .copied()
            .filter(|&holder| {
                program.item(holder).is_some_and(|member| {
                    member.parent == Some(self_type)
                        && member.owner == item.owner
                        && member.kind != ItemKind::Impl
                        && member.flags.contains(ItemFlags::TRAIT_IMPL) == is_trait_impl
                        && member
                            .name
                            .strip_prefix(item.name.as_str())
                            .is_some_and(|rest| rest.starts_with("::"))
                            == is_trait_impl
                })
            })
            .collect();
        let tangled = tangled_with_type(program, graph, move_index, self_type, &block_holders);
        let block_refs = (!tangled).then(|| move_index.block_refs(program, &block_holders));
        let closes = |destination| {
            block_refs
                .as_ref()
                .and_then(|block| move_index.move_closes_circle(&program.tree, destination, block))
        };
        let type_circle = closes(type_home);
        let trait_item = match trait_item {
            None => None,
            Some(trait_item) => {
                let trait_home = program.item(trait_item).map(|trait_def| trait_def.owner);
                let trait_blocked = trait_home.is_none_or(|trait_home| {
                    program.tree.package_of(trait_home) != program.tree.package_of(item.owner)
                        || closes(trait_home).is_some()
                });
                let open = match (type_circle.is_some(), trait_blocked) {
                    (true, true) => Open::Neither,
                    (true, false) => Open::Trait,
                    (false, true) => Open::Type,
                    (false, false) => Open::Both,
                };
                Some((trait_item, open))
            }
        };
        let circle = type_circle.map(|modules| {
            let mut names: Vec<String> = Vec::new();
            for module in modules {
                let name = format!("`{}`", program.tree.display(module));
                if names.last() != Some(&name) {
                    names.push(name);
                }
            }
            names.join(" -> ")
        });
        diagnostics.extend(diagnostic(
            program,
            id,
            self_type,
            trait_item,
            circle.as_deref(),
        ));
    }
    diagnostics
}

/// Whether the items of an `impl` block use a part of a type in one tangle with the block's own
/// type. Such a block hides the tangle from `module-cycle`, so a circle on its move is no reason
/// to keep it away from its type.
fn tangled_with_type(
    program: &Program,
    graph: &Graph,
    move_index: &MoveCycleIndex,
    self_type: ItemId,
    block_holders: &[ItemId],
) -> bool {
    let Some(own) = graph.thing_of(self_type) else {
        return false;
    };
    let Some(tangle) = graph.tangle_of(own) else {
        return false;
    };
    block_holders.iter().any(|&holder| {
        move_index.refs_of(holder).iter().any(|&ref_index| {
            program
                .references
                .get(ref_index)
                .and_then(|reference| graph.thing_of(reference.item))
                .is_some_and(|thing| thing != own && graph.tangle_of(thing) == Some(tangle))
        })
    })
}

/// The modules a trait `impl` can move into without closing a circle of modules.
#[derive(Clone, Copy)]
enum Open {
    Both,
    Type,
    Trait,
    Neither,
}

fn diagnostic(
    program: &Program,
    impl_item: ItemId,
    self_type: ItemId,
    trait_item: Option<(ItemId, Open)>,
    circle: Option<&str>,
) -> Option<Diagnostic> {
    let tree = &program.tree;
    let item = program.item(impl_item)?;
    let here = tree.display(item.owner);
    let self_def = program.item(self_type)?;
    let type_name = &self_def.name;
    let defined = |id: ItemId| {
        let path = item_display(program, id)?;
        Some(item_location(program, id).map_or_else(
            || format!("`{path}`"),
            |at| format!("`{path}` at {}", clickable(&at)),
        ))
    };
    let type_path = item_display(program, self_type)?;
    let type_home_path = tree.display(self_def.owner);
    let mut evidence = vec![format!("the type is {}", defined(self_type)?)];
    let (message, fix, legit_if) = match trait_item {
        None => (
            format!(
                "`{}` is written in `{here}`, away from its type `{type_name}`",
                item.name
            ),
            match circle {
                Some(circle) => wrong_layering(circle, &item.name),
                None => format!(
                    "move `{}` into `{type_home_path}`, beside `{type_name}`; if its methods need items of `{here}`, write them there as functions that take `{type_name}` and use its public API",
                    item.name
                ),
            },
            legit(
                Lint::ImplAwayFromType,
                &format!(
                    "`{here}` is meant to extend `{type_path}`, such as a module that adds the type's operations for one feature"
                ),
            ),
        ),
        Some((trait_item, open)) => {
            evidence.push(format!("the trait is {}", defined(trait_item)?));
            let trait_def = program.item(trait_item)?;
            let trait_home_path = tree.display(trait_def.owner);
            (
                format!(
                    "`{}` is written in `{here}`, a module of neither the type `{type_name}` nor the trait `{}`",
                    item.name, trait_def.name
                ),
                match open {
                    Open::Type => format!(
                        "move `{}` into `{type_home_path}` beside `{type_name}`; the module of the trait `{}` would close a circle of modules",
                        item.name, trait_def.name
                    ),
                    Open::Trait => format!(
                        "move `{}` into `{trait_home_path}` beside `{}`; the module of the type `{type_name}` would close a circle of modules",
                        item.name, trait_def.name
                    ),
                    Open::Neither => wrong_layering(circle.unwrap_or_default(), &item.name),
                    Open::Both => format!(
                        "move `{}` into `{type_home_path}` beside `{type_name}`, or into `{trait_home_path}` beside `{}`",
                        item.name, trait_def.name
                    ),
                },
                legit(
                    Lint::ImplAwayFromType,
                    &format!(
                        "`{here}` is where `{type_path}` is bound to the trait on purpose, such as an adapter module for one feature"
                    ),
                ),
            )
        }
    };
    Some(Diagnostic {
        edits: Vec::new(),
        lint: Lint::ImplAwayFromType,
        key: item_display(program, impl_item)?,
        message,
        location: item_location(program, impl_item),
        evidence,
        fix,
        legit_if,
    })
}

/// Whether `field` is visible everywhere `accessor` is reachable: same or wider module scope
/// within the crate, and exported whenever `accessor` is exported.
fn field_covers_accessor(program: &Program, field: &Item, accessor: &Item) -> bool {
    if accessor.flags.contains(ItemFlags::EXPORTED) && !field.flags.contains(ItemFlags::EXPORTED) {
        return false;
    }
    let Some(mut accessor_scope) = visibility_scope(program, accessor) else {
        return false;
    };
    if let Some(parent) = accessor.parent.and_then(|parent| program.item(parent))
        && let Some(parent_scope) = visibility_scope(program, parent)
        && program.tree.is_within(parent_scope, accessor_scope)
    {
        accessor_scope = parent_scope;
    }
    let Some(field_scope) = visibility_scope(program, field) else {
        return false;
    };
    program.tree.is_within(accessor_scope, field_scope)
}

fn visibility_scope(program: &Program, item: &Item) -> Option<NodeId> {
    match item.visibility {
        Visibility::Public | Visibility::Crate => program.tree.package_of(item.owner),
        Visibility::Restricted => item.vis_scope,
        Visibility::Private => Some(item.owner),
    }
}

/// Pure getters that hand out a field which reaches at least as far as the getter itself.
pub fn accessors_beside_pub_fields(program: &Program) -> Vec<Diagnostic> {
    let mut diagnostics = Vec::new();
    for (&accessor_id, wrapper) in &program.wrappers {
        let Wrapper::Accessor {
            lent,
            copied,
            to_read: true,
            ..
        } = wrapper
        else {
            continue;
        };
        if lent.len() + copied.len() != 1 {
            continue;
        }
        let Some(accessor) = program.item(accessor_id) else {
            continue;
        };
        if !handwritten(program, accessor) {
            continue;
        }
        let open: BTreeSet<ItemId> = lent
            .iter()
            .chain(copied)
            .copied()
            .filter(|&field| {
                program.field(field).may_escape
                    && program
                        .item(field)
                        .is_some_and(|field| field_covers_accessor(program, field, accessor))
            })
            .collect();
        if open.is_empty() {
            continue;
        }
        let names: Vec<String> = open
            .iter()
            .filter_map(|&field| {
                let name = &program.item(field)?.name;
                Some(format!("`{}`", name.rsplit("::").next().unwrap_or(name)))
            })
            .collect();
        let evidence = open
            .iter()
            .filter_map(|&field| {
                let at = item_location(program, field)
                    .map_or_else(String::new, |at| format!(" at {}", clickable(&at)));
                Some(format!(
                    "the field `{}`{at} is not private, so callers reach it without `{}`",
                    program.item(field)?.name,
                    accessor.name
                ))
            })
            .collect();
        let Some(accessor_path) = item_display(program, accessor_id) else {
            continue;
        };
        // Only when every field is a bare `pub`: half the fields private fixes nothing.
        let privatized: Vec<Vec<Edit>> = open
            .iter()
            .map(|&field| narrow_pub(program, field, ""))
            .collect();
        let edits = if privatized.iter().all(|edits| !edits.is_empty()) {
            privatized.into_iter().flatten().collect()
        } else {
            Vec::new()
        };
        diagnostics.push(Diagnostic {
            edits,
            lint: Lint::AccessorBesidePubField,
            key: accessor_path.clone(),
            message: format!(
                "`{}` hands out the field {}, which its callers can already reach without it",
                accessor.name,
                listed(&names)
            ),
            location: item_location(program, accessor_id),
            evidence,
            fix: format!(
                "make the field {} private and keep `{accessor_path}`, or delete `{accessor_path}` and let callers use the field",
                listed(&names)
            ),
            legit_if: legit(
                Lint::AccessorBesidePubField,
                &format!(
                    "the field is open on purpose, such as for construction or pattern matching, and `{}` is a deliberate second path",
                    accessor.name
                ),
            ),
        });
    }
    diagnostics
}

fn wrong_layering(circle: &str, impl_name: &str) -> String {
    format!(
        "moving `{impl_name}` beside its type would close the circle {circle}, so the impl and its type are in the wrong layering; resolve the dependency (move the code the impl uses down, split the module of the type, or move the type), and do not keep the impl away from its type"
    )
}
