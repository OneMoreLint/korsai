use std::collections::{BTreeSet, HashMap};

use crate::facts::{ItemId, ItemKind, Program, Wrapper};
use crate::lints::report::{clickable, handwritten, item_display, item_location, legit, listed};
use crate::lints::{Diagnostic, Lint};

pub fn check(program: &Program, generated: impl Fn(&str) -> bool) -> Vec<Diagnostic> {
    let mut diagnostics = impls_away(program, generated);
    diagnostics.extend(accessors_beside_pub_fields(program));
    diagnostics
}

fn impls_away(program: &Program, generated: impl Fn(&str) -> bool) -> Vec<Diagnostic> {
    let local_traits: HashMap<ItemId, ItemId> = program
        .trait_impls
        .iter()
        .filter(|imp| !imp.test)
        .filter_map(|imp| Some((imp.impl_item?, imp.trait_item)))
        .collect();
    let mut diagnostics = Vec::new();
    for (index, item) in program.items.iter().enumerate() {
        let id = ItemId::new(index);
        if item.kind != ItemKind::Impl || !handwritten(program, item) {
            continue;
        }
        let Some(self_type) = item
            .parent
            .filter(|&parent| program.item(parent).kind == ItemKind::Type)
        else {
            continue;
        };
        if item_location(program, self_type).is_some_and(|at| generated(&at.file)) {
            continue;
        }
        let type_home = program.item(self_type).owner;
        if item.owner == type_home {
            continue;
        }
        let trait_item = if item.trait_impl {
            let Some(&trait_item) = local_traits.get(&id) else {
                continue;
            };
            if item.owner == program.item(trait_item).owner {
                continue;
            }
            Some(trait_item)
        } else {
            None
        };
        diagnostics.push(diagnostic(program, id, self_type, trait_item));
    }
    diagnostics
}

fn diagnostic(
    program: &Program,
    impl_item: ItemId,
    self_type: ItemId,
    trait_item: Option<ItemId>,
) -> Diagnostic {
    let tree = &program.tree;
    let item = program.item(impl_item);
    let here = tree.display(item.owner);
    let type_name = &program.item(self_type).name;
    let defined = |id: ItemId| {
        item_location(program, id).map_or_else(
            || format!("`{}`", item_display(program, id)),
            |at| format!("`{}` at {}", item_display(program, id), clickable(&at)),
        )
    };
    let type_path = item_display(program, self_type);
    let type_home_path = tree.display(program.item(self_type).owner);
    let mut evidence = vec![format!("the type is {}", defined(self_type))];
    let (message, fix, legit_if) = match trait_item {
        None => (
            format!(
                "`{}` is written in `{here}`, away from its type `{type_name}`",
                item.name
            ),
            format!(
                "move `{}` into `{type_home_path}`, beside `{type_name}`; if its methods need items of `{here}`, write them there as functions that take `{type_name}` and use its public API",
                item.name
            ),
            legit(
                Lint::ImplAwayFromType,
                &format!(
                    "`{here}` is meant to extend `{type_path}`, such as a module that adds the type's operations for one feature"
                ),
            ),
        ),
        Some(trait_item) => {
            evidence.push(format!("the trait is {}", defined(trait_item)));
            let trait_home_path = tree.display(program.item(trait_item).owner);
            (
                format!(
                    "`{}` is written in `{here}`, a module of neither the type `{type_name}` nor the trait `{}`",
                    item.name,
                    program.item(trait_item).name
                ),
                format!(
                    "move `{}` into `{type_home_path}` beside `{type_name}`, or into `{trait_home_path}` beside `{}`",
                    item.name,
                    program.item(trait_item).name
                ),
                legit(
                    Lint::ImplAwayFromType,
                    &format!(
                        "`{here}` is where `{type_path}` is bound to the trait on purpose, such as an adapter module for one feature"
                    ),
                ),
            )
        }
    };
    Diagnostic {
        lint: Lint::ImplAwayFromType,
        key: item_display(program, impl_item),
        message,
        location: item_location(program, impl_item),
        evidence,
        fix,
        legit_if,
    }
}

/// Pure getters that hand out a field which reaches at least as far as the getter itself.
fn accessors_beside_pub_fields(program: &Program) -> Vec<Diagnostic> {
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
        let accessor = program.item(accessor_id);
        if !handwritten(program, accessor) {
            continue;
        }
        let open: BTreeSet<ItemId> = lent
            .iter()
            .chain(copied)
            .copied()
            .filter(|&field| {
                program.field(field).may_escape
                    && (program.item(field).exported || !accessor.exported)
            })
            .collect();
        if open.is_empty() {
            continue;
        }
        let names: Vec<String> = open
            .iter()
            .map(|&field| {
                let name = &program.item(field).name;
                format!("`{}`", name.rsplit("::").next().unwrap_or(name))
            })
            .collect();
        let evidence = open
            .iter()
            .map(|&field| {
                let at = item_location(program, field)
                    .map_or_else(String::new, |at| format!(" at {}", clickable(&at)));
                format!(
                    "the field `{}`{at} is not private, so callers reach it without `{}`",
                    program.item(field).name,
                    accessor.name
                )
            })
            .collect();
        let accessor_path = item_display(program, accessor_id);
        diagnostics.push(Diagnostic {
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
