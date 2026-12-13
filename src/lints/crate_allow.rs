use std::collections::BTreeMap;

use super::report::counted;
use super::{Diagnostic, Lint, Location};
use crate::facts::{CrateAllow, Program};

const SHOWN: usize = 10;

/// A bare crate-root `#![allow(dead_code)]` (no reason, not through `cfg_attr`) keeps every item
/// of the crate out of `unwired-code`. The items stay unreported one by one; the attribute itself
/// is reported once, at its own line, listing the production-unreferenced items it hides.
pub fn check(program: &Program) -> Vec<Diagnostic> {
    let hidden_items = super::unwired::hidden_by_crate_allow(program);
    let mut hidden: BTreeMap<&CrateAllow, Vec<String>> = BTreeMap::new();
    for (index, item) in program.items.iter().enumerate() {
        // `hidden_by_crate_allow` already applies the rule's exemptions.
        let Some(allow) = item.crate_allow.as_ref().filter(|_| hidden_items[index]) else {
            continue;
        };
        hidden.entry(allow).or_default().push(format!(
            "{}::{}",
            program.tree.display(item.owner),
            item.name
        ));
    }

    let mut diagnostics = Vec::new();
    for (attr, mut names) in hidden {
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
                column: attr.column,
            }),
            notes,
        });
    }
    diagnostics
}
