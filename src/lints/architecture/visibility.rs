use std::collections::{HashMap, HashSet};

use crate::diagnostic::Location;
use crate::facts::{ItemId, ItemKind, Program, TargetKind, Visibility};
use crate::lints::report::{clickable, handwritten, item_display, item_location, legit};
use crate::lints::{Diagnostic, Lint};

/// `pub` items of an unpublished library that only the library itself uses.
pub fn check(program: &Program) -> Vec<Diagnostic> {
    let uses = Uses::collect(program);
    let traits: HashSet<ItemId> = program.traits.iter().map(|info| info.item).collect();
    let candidate = |id: ItemId| {
        let item = program.item(id);
        item.visibility == Visibility::Public
            && item.in_lib
            && !item.trait_impl
            && !item.is_entry_or_ffi
            && matches!(
                item.kind,
                ItemKind::Function | ItemKind::Type | ItemKind::Constant
            )
            && handwritten(program, item)
            && item.parent.is_none_or(|parent| {
                !traits.contains(&parent) && program.item(parent).visibility == Visibility::Public
            })
            && program
                .tree
                .package_of(item.owner)
                .is_some_and(|pkg| !program.publishable_packages.contains(&pkg))
            && uses.inside.contains_key(&id)
            && !uses.outside.contains(&id)
    };
    let mut diagnostics = Vec::new();
    for index in 0..program.items.len() {
        let id = ItemId::new(index);
        let item = program.item(id);
        if !candidate(id) || item.parent.is_some_and(candidate) {
            continue;
        }
        diagnostics.push(diagnostic(program, id, uses.inside.get(&id)));
    }
    diagnostics
}

#[derive(Default)]
struct Uses {
    /// The first production use of an item or one of its members from elsewhere in its own
    /// library.
    inside: HashMap<ItemId, Location>,
    /// Items used, or with a member used, from another crate or another target.
    outside: HashSet<ItemId>,
}

impl Uses {
    fn collect(program: &Program) -> Uses {
        let mut uses = Uses::default();
        for reference in &program.references {
            let owner = program.item(reference.item).owner;
            let foreign = reference.unit != TargetKind::Lib
                || program.tree.package_of(reference.from) != program.tree.package_of(owner);
            if foreign {
                uses.mark_outside(program, reference.item);
            } else if let Some(holder) = reference.holder
                && !reference.test
                && !program.item(holder).is_test()
            {
                let location = Location {
                    file: program.file(reference.file).path.clone(),
                    line: reference.line,
                    column: reference.column,
                    end: None,
                };
                let holders: Vec<ItemId> = lineage(program, holder).collect();
                for id in lineage(program, reference.item).filter(|id| !holders.contains(id)) {
                    uses.inside.entry(id).or_insert_with(|| location.clone());
                }
            }
        }
        for target in program.reexports.iter().filter_map(|r| r.target) {
            uses.mark_outside(program, target);
        }
        let named: Vec<ItemId> = program
            .layer_fns
            .iter()
            .filter(|function| {
                program
                    .item_ids
                    .get(&function.item)
                    .is_some_and(|id| uses.outside.contains(id))
            })
            .flat_map(|function| &function.sig_types)
            .filter_map(|key| program.item_ids.get(key).copied())
            .collect();
        for id in named {
            uses.mark_outside(program, id);
        }
        uses.reach_through_fields(program);
        uses
    }

    /// Marks the types of the `pub` fields of types used outside, until nothing changes.
    fn reach_through_fields(&mut self, program: &Program) {
        let field_types: Vec<(ItemId, ItemId)> = program
            .references
            .iter()
            .filter_map(|reference| Some((reference.holder?, reference.item)))
            .filter(|&(holder, _)| {
                let field = program.item(holder);
                field.kind == ItemKind::Field && field.visibility == Visibility::Public
            })
            .collect();
        let mut changed = true;
        while changed {
            changed = false;
            for &(field, target) in &field_types {
                if !self.outside.contains(&target)
                    && lineage(program, field).any(|id| self.outside.contains(&id))
                {
                    self.mark_outside(program, target);
                    changed = true;
                }
            }
        }
    }

    fn mark_outside(&mut self, program: &Program, id: ItemId) {
        self.outside.extend(lineage(program, id));
    }
}

/// The item and the items it is a member of.
fn lineage(program: &Program, id: ItemId) -> impl Iterator<Item = ItemId> + '_ {
    std::iter::successors(Some(id), |&id| program.item(id).parent)
}

fn diagnostic(program: &Program, id: ItemId, first_use: Option<&Location>) -> Diagnostic {
    let item = program.item(id);
    let path = item_display(program, id);
    let package = program
        .tree
        .package_of(item.owner)
        .map_or_else(String::new, |pkg| program.tree.node(pkg).name.clone());
    let mut evidence = vec![format!(
        "`{package}` sets `publish = false`, so no crate outside the workspace can use `{}`",
        item.name
    )];
    if let Some(at) = first_use {
        evidence.push(format!("first used at {}", clickable(at)));
    }
    evidence.push(format!(
        "no other workspace crate and no binary, test or example target uses `{}` or its members",
        item.name
    ));
    Diagnostic {
        lint: Lint::PubWithoutWorkspaceUser,
        key: path.clone(),
        message: format!("`{path}` is `pub`, but only its own library uses it"),
        location: item_location(program, id),
        evidence,
        fix: format!(
            "change `pub` to `pub(crate)` on `{}`, and widen it again when another crate needs it",
            item.name
        ),
        legit_if: legit(
            Lint::PubWithoutWorkspaceUser,
            &format!("`{package}` is used outside this workspace, for example as a git dependency"),
        ),
    }
}
