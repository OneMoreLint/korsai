use std::collections::{BTreeMap, BTreeSet};

use super::report::{clickable, handwritten, item_display, item_location, legit, listed};
use super::{Diagnostic, Lint, Location};
use crate::facts::{BodyHash, ItemId, NodeId, Program, Wrapper};

/// Bodies with fewer expressions are too small to call a copy (`self.items.len()`).
const MIN_EXACT_SIZE: u32 = 8;
/// With literal values ignored, small bodies of one shape are common, so a near copy needs more.
const MIN_NEAR_SIZE: u32 = 16;

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Reading {
    Copy,
    Borrow,
}

/// Getters of one type that read the same field the same way under different names.
pub fn check(program: &Program) -> Vec<Diagnostic> {
    let mut groups: BTreeMap<(ItemId, ItemId, Reading), Vec<ItemId>> = BTreeMap::new();
    for (&getter, wrapper) in &program.wrappers {
        let Wrapper::Accessor {
            lent,
            copied,
            stored,
            to_read: true,
        } = wrapper
        else {
            continue;
        };
        let reading = match (lent.as_slice(), copied.as_slice()) {
            ([field], []) => (*field, Reading::Borrow),
            ([], [field]) => (*field, Reading::Copy),
            _ => continue,
        };
        let item = program.item(getter);
        let Some(owner) = item.parent else {
            continue;
        };
        if !stored.is_empty() || !handwritten(program, item) {
            continue;
        }
        groups
            .entry((owner, reading.0, reading.1))
            .or_default()
            .push(getter);
    }
    groups
        .into_iter()
        .filter(|(_, getters)| getters.len() > 1)
        .map(|((owner, field, _), getters)| diagnostic(program, owner, field, getters))
        .collect()
}

fn diagnostic(program: &Program, owner: ItemId, field: ItemId, getters: Vec<ItemId>) -> Diagnostic {
    let field_name = bare_name(program, field).to_owned();
    let mut placed: Vec<(Option<Location>, ItemId)> = getters
        .into_iter()
        .map(|getter| (item_location(program, getter), getter))
        .collect();
    placed.sort();
    let mut names: Vec<String> = placed
        .iter()
        .map(|&(_, getter)| bare_name(program, getter).to_owned())
        .collect();
    let quoted: Vec<String> = placed
        .iter()
        .map(|&(_, getter)| format!("`{}`", program.item(getter).name))
        .collect();
    // The first getter is the finding's location, so it needs none of its own.
    let evidence = placed
        .iter()
        .enumerate()
        .filter_map(|(index, (at, getter))| {
            let name = &program.item(*getter).name;
            at.as_ref().map(|at| {
                if index == 0 {
                    format!("here: `{name}` reads `{field_name}`")
                } else {
                    format!("{}: `{name}` reads `{field_name}`", clickable(at))
                }
            })
        })
        .collect();
    let owner_name = item_display(program, owner);
    let location = placed.first().and_then(|(at, _)| at.clone());
    names.sort();
    Diagnostic {
        lint: Lint::SynonymFunction,
        key: format!("{}::{}", item_display(program, owner), names.join(",")),
        message: format!(
            "{} all read the field `{}` the same way",
            listed(&quoted),
            field_name
        ),
        location,
        evidence,
        fix: format!(
            "keep one of {} on `{owner_name}` and have callers use it; delete the others",
            listed(&quoted)
        ),
        legit_if: legit(
            Lint::SynonymFunction,
            &format!(
                "the getters of `{owner_name}` are the same read under names that callers of different layers use, and they cannot be merged"
            ),
        ),
    }
}

fn bare_name(program: &Program, id: ItemId) -> &str {
    let name = &program.item(id).name;
    name.rsplit("::").next().unwrap_or(name)
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Likeness {
    Identical,
    Near,
}

/// Functions of different packages whose signature and body are the same, up to local names,
/// and for large bodies also up to literal values and the order of commutative operands.
pub fn bodies(program: &Program) -> Vec<Diagnostic> {
    let mut near: BTreeMap<u64, Vec<BodyHash>> = BTreeMap::new();
    for body in &program.body_hashes {
        if body.size >= MIN_EXACT_SIZE && handwritten(program, program.item(body.item)) {
            near.entry(body.near).or_default().push(*body);
        }
    }
    let mut diagnostics = Vec::new();
    for group in near.into_values() {
        let Some(head) = group.first().copied() else {
            continue;
        };
        let identical = group.iter().all(|body| body.exact == head.exact);
        if head.size >= MIN_NEAR_SIZE && packages(program, &group).len() > 1 {
            let likeness = if identical {
                Likeness::Identical
            } else {
                Likeness::Near
            };
            diagnostics.extend(body_diagnostic(program, &group, likeness));
            continue;
        }
        let mut exact: BTreeMap<u64, Vec<BodyHash>> = BTreeMap::new();
        for body in group {
            exact.entry(body.exact).or_default().push(body);
        }
        for copies in exact.into_values() {
            if packages(program, &copies).len() > 1 {
                diagnostics.extend(body_diagnostic(program, &copies, Likeness::Identical));
            }
        }
    }
    diagnostics
}

fn package(program: &Program, item: ItemId) -> Option<NodeId> {
    program.tree.package_of(program.item(item).owner)
}

fn packages(program: &Program, bodies: &[BodyHash]) -> BTreeSet<NodeId> {
    bodies
        .iter()
        .filter_map(|body| package(program, body.item))
        .collect()
}

/// The copy that others can call: one in a package that another copy's package depends on,
/// with the copies in those dependent packages.
fn original_and_callers(program: &Program, copies: &[ItemId]) -> Option<(ItemId, Vec<ItemId>)> {
    copies.iter().find_map(|&original| {
        let home = package(program, original)?;
        let callers: Vec<ItemId> = copies
            .iter()
            .copied()
            .filter(|&copy| {
                package(program, copy)
                    .and_then(|from| program.workspace_deps.get(&from))
                    .is_some_and(|deps| deps.contains(&home))
            })
            .collect();
        (!callers.is_empty()).then_some((original, callers))
    })
}

fn body_diagnostic(
    program: &Program,
    bodies: &[BodyHash],
    likeness: Likeness,
) -> Option<Diagnostic> {
    let mut placed: Vec<(Option<Location>, ItemId)> = bodies
        .iter()
        .map(|body| (item_location(program, body.item), body.item))
        .collect();
    placed.sort();
    let copies: Vec<ItemId> = placed.iter().map(|&(_, item)| item).collect();
    let reuse = original_and_callers(program, &copies);
    let first = reuse
        .as_ref()
        .and_then(|(_, callers)| callers.first().copied())
        .or_else(|| copies.first().copied())?;
    let location = item_location(program, first);
    let quoted = |items: &[ItemId]| -> Vec<String> {
        items
            .iter()
            .map(|&item| format!("`{}`", item_display(program, item)))
            .collect()
    };
    let mut evidence = vec![format!("here: `{}`", item_display(program, first))];
    evidence.extend(
        placed
            .iter()
            .filter(|&&(_, item)| item != first)
            .filter_map(|(at, item)| {
                at.as_ref()
                    .map(|at| format!("{}: `{}`", clickable(at), item_display(program, *item)))
            }),
    );
    let same = match likeness {
        Likeness::Identical => "the same signature and body",
        Likeness::Near => "the same signature and body up to literal values and operand order",
    };
    let fix = match (&reuse, likeness) {
        (Some((original, callers)), Likeness::Identical) => format!(
            "delete {} and call `{}` from the dependency instead{}",
            listed(&quoted(callers)),
            item_display(program, *original),
            exported_note(program, *original)
        ),
        (Some((original, callers)), Likeness::Near) => format!(
            "give `{}` parameters for the values that differ, then delete {} and call it{}",
            item_display(program, *original),
            listed(&quoted(callers)),
            exported_note(program, *original)
        ),
        (None, _) => format!(
            "keep one of {} in a crate that all of their packages depend on, and call it from the others",
            listed(&quoted(&copies))
        ),
    };
    let mut names: Vec<String> = copies
        .iter()
        .map(|&item| item_display(program, item))
        .collect();
    names.sort();
    Some(Diagnostic {
        lint: Lint::DuplicateBody,
        key: names.join(","),
        message: format!("{} have {same}", listed(&quoted(&copies))),
        location,
        evidence,
        fix,
        legit_if: legit(
            Lint::DuplicateBody,
            "the copies must be able to change apart, for example because each follows its own external format",
        ),
    })
}

fn exported_note(program: &Program, original: ItemId) -> &'static str {
    if program.item(original).exported {
        ""
    } else {
        " (make it public first)"
    }
}
