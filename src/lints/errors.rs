use std::collections::BTreeMap;

use super::report::{HELD_IN_MIND, clickable, counted, listed};
use super::{Diagnostic, Lint, Location};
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
    mut sites: Vec<&SwallowedError>,
) -> Diagnostic {
    let path = &program.file(file).path;
    let subject = match holder {
        Some(id) => item_display(program, id),
        None => path.clone(),
    };
    sites.sort_by(|a, b| (a.line, a.column, &a.kind).cmp(&(b.line, b.column, &b.kind)));
    let site_loc = |entry: &SwallowedError| Location {
        file: path.clone(),
        line: entry.line,
        column: entry.column,
    };
    let mut notes: Vec<String> = sites
        .iter()
        .take(HELD_IN_MIND)
        .map(|entry| format!("{}: `{}`", clickable(&site_loc(entry)), entry.kind))
        .collect();
    if sites.len() > HELD_IN_MIND {
        notes.push(format!(
            "and {}",
            counted(sites.len() - HELD_IN_MIND, "more site")
        ));
    }
    let mut counts: BTreeMap<&str, usize> = BTreeMap::new();
    for entry in &sites {
        *counts.entry(entry.kind.as_str()).or_default() += 1;
    }
    let mut kinds: Vec<(usize, &str)> = counts
        .into_iter()
        .map(|(kind, count)| (count, kind))
        .collect();
    kinds.sort_by(|(a, ka), (b, kb)| b.cmp(a).then_with(|| ka.cmp(kb)));
    let named: Vec<String> = kinds.iter().map(|(_, kind)| format!("`{kind}`")).collect();

    Diagnostic {
        lint: Lint::SilentError,
        key: subject.clone(),
        message: format!("`{subject}` silently discards errors: {}", listed(&named)),
        location: sites.first().map(|entry| site_loc(entry)),
        notes,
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
        let location = item.file.map(|f| Location {
            file: program.file(f).path.clone(),
            line: item.line,
            column: item.column,
        });
        diagnostics.push(Diagnostic {
            lint: Lint::StringlyError,
            key: name.clone(),
            message: format!(
                "`{name}` returns a stringly-typed error (`Result<_, String>` or `&str`)"
            ),
            location,
            notes: vec![
                "prefer a structured error enum or `anyhow::Error` over bare strings".to_owned(),
            ],
        });
    }
    diagnostics
}

fn item_display(program: &Program, id: ItemId) -> String {
    let item = program.item(id);
    format!("{}::{}", program.tree.display(item.owner), item.name)
}
