use std::collections::{BTreeMap, BTreeSet};

use super::report::{
    HELD_IN_MIND, Site, counted, item_display, item_location, legit, listed, subject,
    summarize_sites,
};
use super::{Diagnostic, Lint, Location};
use crate::facts::{ErrorTextMatch, FileId, Item, ItemId, Program, SwallowedError, Visibility};

pub fn check(program: &Program, selected: &BTreeSet<Lint>) -> Vec<Diagnostic> {
    let mut diagnostics = Vec::new();
    if selected.contains(&Lint::SilentError) {
        diagnostics.extend(check_silent_errors(program));
    }
    if selected.contains(&Lint::StringlyError) {
        diagnostics.extend(check_stringly_errors(program));
    }
    if selected.contains(&Lint::StringlyMatchedError) {
        diagnostics.extend(check_matched_texts(program));
    }
    diagnostics
}

fn check_silent_errors(program: &Program) -> Vec<Diagnostic> {
    let mut grouped: BTreeMap<(FileId, Option<ItemId>), Vec<&SwallowedError>> = BTreeMap::new();
    for swallowed in &program.swallowed_errors {
        let Some(file) = program.file(swallowed.file) else {
            continue;
        };
        if file.generated || file.test {
            continue;
        }
        if program
            .tree
            .package_of(file.module)
            .is_some_and(|pkg| program.dev_only_packages.contains(&pkg))
        {
            continue;
        }
        if swallowed.holder.is_some_and(|holder| {
            program.item(holder).is_some_and(Item::is_test)
                || program.dev_only_gate(holder).is_some()
        }) {
            continue;
        }
        grouped
            .entry((swallowed.file, swallowed.holder))
            .or_default()
            .push(swallowed);
    }
    grouped
        .into_iter()
        .filter_map(|((file, holder), sites)| report_silent(program, file, holder, sites))
        .collect()
}

fn report_silent(
    program: &Program,
    file: FileId,
    holder: Option<ItemId>,
    sites: Vec<&SwallowedError>,
) -> Option<Diagnostic> {
    let path = &program.file(file)?.path;
    let subject = subject(program, file, holder)?;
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

    Some(Diagnostic {
        edits: Vec::new(),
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
    })
}

fn check_stringly_errors(program: &Program) -> Vec<Diagnostic> {
    let mut diagnostics = Vec::new();
    for (index, item) in program.items.iter().enumerate() {
        if item.is_test() || !item.stringly_error {
            continue;
        }
        if item
            .parent
            .and_then(|parent| program.item(parent))
            .is_some_and(|parent| parent.visibility != Visibility::Public)
        {
            continue;
        }
        if item
            .file
            .and_then(|f| program.file(f))
            .is_some_and(|file| file.generated || file.test)
        {
            continue;
        }
        let id = ItemId::new(index);
        let Some(name) = item_display(program, id) else {
            continue;
        };
        diagnostics.push(Diagnostic {
            edits: Vec::new(),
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

fn check_matched_texts(program: &Program) -> Vec<Diagnostic> {
    let mut grouped: BTreeMap<ItemId, Vec<&ErrorTextMatch>> = BTreeMap::new();
    for found in &program.error_text_matches {
        let Some(file) = program.file(found.file) else {
            continue;
        };
        if file.generated || file.test {
            continue;
        }
        grouped.entry(found.producer).or_default().push(found);
    }
    grouped
        .into_iter()
        .filter_map(|(producer, sites)| report_matched(program, producer, sites))
        .collect()
}

fn report_matched(
    program: &Program,
    producer: ItemId,
    mut sites: Vec<&ErrorTextMatch>,
) -> Option<Diagnostic> {
    sites.sort_by_key(|site| {
        (
            program.file(site.file).map(|file| file.path.as_str()),
            site.line,
            site.column,
        )
    });
    let name = item_display(program, producer)?;
    let error = sites.first().map_or("", |site| site.error.as_str());
    let mut evidence: Vec<String> = sites
        .iter()
        .take(HELD_IN_MIND)
        .enumerate()
        .filter_map(|(index, site)| {
            let read = format!(
                "`{}` reads the text of the `{}` that `{name}` returns",
                site.code, site.error
            );
            if index == 0 {
                Some(read)
            } else {
                let path = &program.file(site.file)?.path;
                Some(format!("{path}:{}:{}: {read}", site.line, site.column))
            }
        })
        .collect();
    if sites.len() > HELD_IN_MIND {
        evidence.push(format!(
            "and {}",
            counted(sites.len() - HELD_IN_MIND, "more site")
        ));
    }
    let checks: BTreeSet<&str> = sites.iter().map(|site| site.method.as_str()).collect();
    let checks: Vec<String> = checks.iter().map(|check| format!("`{check}`")).collect();
    let location = sites.first().and_then(|site| {
        Some(Location {
            file: program.file(site.file)?.path.clone(),
            line: site.line,
            column: site.column,
            end: Some(site.end),
        })
    });
    let fix = if is_text_type(error) {
        format!(
            "give `{name}` an error enum with a variant for each failure that callers check, and match on the variants instead of the text"
        )
    } else {
        format!(
            "match on the variants of `{error}` instead of its text; add a variant to `{error}` for a failure that has none"
        )
    };
    Some(Diagnostic {
        edits: Vec::new(),
        lint: Lint::StringlyMatchedError,
        message: format!(
            "callers tell the errors of `{name}` apart by their text with {}",
            listed(&checks)
        ),
        location,
        evidence,
        fix,
        legit_if: legit(
            Lint::StringlyMatchedError,
            "the text comes from outside the program and has no structure to match, such as the message of a remote peer",
        ),
        key: name,
    })
}

fn is_text_type(error: &str) -> bool {
    matches!(
        error.trim_start_matches('&').trim_start_matches("'static "),
        "str" | "std::string::String" | "alloc::string::String"
    )
}
