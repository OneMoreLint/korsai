use std::collections::BTreeMap;

use super::report::{Site, item_display, item_location, legit, subject, summarize_sites};
use super::{Diagnostic, Lint};
use crate::facts::{FileId, ItemId, Program, SwallowedError};

pub fn check(program: &Program) -> Vec<Diagnostic> {
    let mut diagnostics = check_silent_errors(program);
    diagnostics.extend(check_stringly_errors(program));
    diagnostics
}

fn check_silent_errors(program: &Program) -> Vec<Diagnostic> {
    let mut grouped: BTreeMap<(FileId, Option<ItemId>), Vec<&SwallowedError>> = BTreeMap::new();
    for swallowed in &program.swallowed_errors {
        let file = program.file(swallowed.file);
        if file.generated || file.test {
            continue;
        }
        if swallowed
            .holder
            .is_some_and(|holder| program.item(holder).is_test())
        {
            continue;
        }
        grouped
            .entry((swallowed.file, swallowed.holder))
            .or_default()
            .push(swallowed);
    }
    grouped
        .into_iter()
        .map(|((file, holder), sites)| report_silent(program, file, holder, sites))
        .collect()
}

fn report_silent(
    program: &Program,
    file: FileId,
    holder: Option<ItemId>,
    sites: Vec<&SwallowedError>,
) -> Diagnostic {
    let path = &program.file(file).path;
    let subject = subject(program, file, holder);
    let sites = sites
        .into_iter()
        .map(|entry| Site {
            line: entry.line,
            column: entry.column,
            end: entry.end,
            label: entry.code.as_str(),
            here: format!(
                "`{}` drops a `{}` without returning, logging or explaining it",
                entry.code, entry.error
            ),
        })
        .collect();
    let summary = summarize_sites(path, sites, "more site");

    Diagnostic {
        lint: Lint::SilentError,
        message: format!("`{subject}` silently discards errors: {}", summary.labels),
        location: summary.location,
        evidence: summary.notes,
        fix: format!(
            "in `{subject}`, replace {} with `?` or real handling; where dropping an error is right, say why in a comment on that line",
            summary.labels
        ),
        legit_if: legit(
            Lint::SilentError,
            "every error dropped here cannot happen or does not matter, such as best-effort cleanup",
        ),
        key: subject,
    }
}

fn check_stringly_errors(program: &Program) -> Vec<Diagnostic> {
    let mut diagnostics = Vec::new();
    for (index, item) in program.items.iter().enumerate() {
        if item.is_test() || !item.stringly_error {
            continue;
        }
        if item
            .file
            .is_some_and(|f| program.file(f).generated || program.file(f).test)
        {
            continue;
        }
        let id = ItemId::new(index);
        let name = item_display(program, id);
        diagnostics.push(Diagnostic {
            lint: Lint::StringlyError,
            message: format!(
                "`{name}` returns a stringly-typed error (`Result<_, String>` or `&str`)"
            ),
            location: item_location(program, id),
            evidence: vec![format!(
                "`{name}` is public, so callers outside its module get the failure only as text"
            )],
            fix: format!(
                "give `{name}` an error enum with a variant per failure that implements `std::error::Error`, or return `anyhow::Error` when callers only report it"
            ),
            legit_if: legit(
                Lint::StringlyError,
                "every caller only shows the message to a person and never tells failures apart",
            ),
            key: name,
        });
    }
    diagnostics
}
