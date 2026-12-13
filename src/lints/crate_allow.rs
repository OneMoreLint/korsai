use std::collections::{BTreeMap, HashSet};

use super::report::counted;
use super::{Diagnostic, Lint, Location};
use crate::facts::{ItemId, ItemKind, Program};

const SHOWN: usize = 10;

/// A bare crate-root `#![allow(dead_code)]` (no reason, not through `cfg_attr`) keeps every item
/// of the crate out of `unwired-code`. The items stay unreported one by one; the attribute itself
/// is reported once, at its own line, listing the production-unreferenced items it hides.
pub fn check(program: &Program) -> Vec<Diagnostic> {
    let trait_ids: HashSet<ItemId> = program.traits.iter().map(|t| t.item).collect();
    let hidden_items = super::unwired::hidden_by_crate_allow(program);
    let mut hidden: BTreeMap<usize, Vec<String>> = BTreeMap::new();
    for (index, item) in program.items.iter().enumerate() {
        let Some(allow) = item.crate_allow else {
            continue;
        };
        let id = ItemId::new(index);
        let is_pub_lib = program
            .tree
            .package_of(item.owner)
            .is_some_and(|pkg| program.publishable_packages.contains(&pkg));
        if !hidden_items[index]
            || item.is_test()
            || !matches!(
                item.kind,
                ItemKind::Function | ItemKind::Type | ItemKind::Constant
            )
            || item.trait_impl
            || item.is_entry_or_ffi
            || item.from_macro
            || (item.exported && is_pub_lib)
            || trait_ids.contains(&id)
            || item.parent.is_some_and(|parent| trait_ids.contains(&parent))
            || item
                .file
                .is_some_and(|f| program.file(f).generated || program.file(f).test)
            || item
                .name
                .rsplit("::")
                .next()
                .is_some_and(|leaf| leaf.starts_with('_'))
        {
            continue;
        }
        hidden.entry(allow).or_default().push(format!(
            "{}::{}",
            program.tree.display(item.owner),
            item.name
        ));
    }

    let mut diagnostics = Vec::new();
    for (allow, mut names) in hidden {
        let Some(attr) = program.crate_allows.get(allow) else {
            continue;
        };
        names.sort();
        names.dedup();
        let file = attr.file.clone().unwrap_or_default();
        let mut notes: Vec<String> = names
            .iter()
            .take(SHOWN)
            .map(|name| format!("hidden: `{name}`"))
            .collect();
        if let Some(more) = names.len().checked_sub(SHOWN).filter(|&more| more > 0) {
            notes.push(format!("and {more} more"));
        }
        notes.push(
            "give the allow a `reason = \"..\"`, narrow it to the items that need it, or remove the unused code"
                .to_owned(),
        );
        diagnostics.push(Diagnostic {
            lint: Lint::UnwiredCode,
            key: format!("{file}#![allow({})]", attr.lint),
            message: format!(
                "crate-level `#![allow({})]` without a reason hides {}",
                attr.lint,
                counted(names.len(), "unreferenced item")
            ),
            location: attr.file.clone().map(|file| Location {
                file,
                line: attr.line,
            }),
            notes,
        });
    }
    diagnostics
}
