use std::collections::BTreeMap;

use super::report::{clickable, handwritten, item_display, item_location, legit, listed};
use super::{Diagnostic, Lint, Location};
use crate::facts::{ItemId, Program, Wrapper};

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
