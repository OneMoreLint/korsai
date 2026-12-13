use std::collections::BTreeMap;

use super::report::{Site, item_display, item_location, subject, summarize_sites};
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
            label: entry.kind.as_str(),
        })
        .collect();
    let summary = summarize_sites(path, sites, "more site");

    Diagnostic {
        lint: Lint::SilentError,
        message: format!("`{subject}` silently discards errors: {}", summary.labels),
        key: subject,
        location: summary.location,
        notes: summary.notes,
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
            key: name,
            location: item_location(program, id),
            notes: vec![
                "prefer a structured error enum or `anyhow::Error` over bare strings".to_owned(),
            ],
        });
    }
    diagnostics
}
