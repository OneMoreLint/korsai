//! `log-and-swallow` and `error-source-erasure`: one finding per site.

use super::{Diagnostic, Lint, Location};
use crate::facts::{FileId, ItemId, LogSwallow, Program, SourceErasure};

pub fn check(program: &Program) -> Vec<Diagnostic> {
    let mut diagnostics: Vec<Diagnostic> = program
        .log_swallows
        .iter()
        .filter(|site| production(program, site.file, site.holder))
        .map(|site| report_swallow(program, site))
        .collect();
    diagnostics.extend(
        program
            .source_erasures
            .iter()
            .filter(|site| production(program, site.file, site.holder))
            .map(|site| report_erasure(program, site)),
    );
    diagnostics
}

fn production(program: &Program, file: FileId, holder: Option<ItemId>) -> bool {
    let file = program.file(file);
    !file.generated && !file.test && !holder.is_some_and(|holder| program.item(holder).is_test())
}

fn subject(program: &Program, file: FileId, holder: Option<ItemId>) -> String {
    match holder {
        Some(id) => {
            let item = program.item(id);
            format!("{}::{}", program.tree.display(item.owner), item.name)
        }
        None => program.file(file).path.clone(),
    }
}

/// "the `std::io::Error` from `std::fs::read`", or "the `E` in `result`" for a local.
fn origin(error: &str, call: Option<&str>) -> String {
    match call {
        Some(local) if local.starts_with('`') => format!("the `{error}` in {local}"),
        Some(call) => format!("the `{error}` from `{call}`"),
        None => format!("a `{error}`"),
    }
}

/// `file:line:column`, which terminals and editors open at the column.
fn at(location: &Location, column: u32) -> String {
    format!("{}:{}:{column}", location.file, location.line)
}

fn report_swallow(program: &Program, site: &LogSwallow) -> Diagnostic {
    let subject = subject(program, site.file, site.holder);
    let location = Location {
        file: program.file(site.file).path.clone(),
        line: site.line,
    };
    let what = site.call.as_deref().unwrap_or(&site.error);
    Diagnostic {
        lint: Lint::LogAndSwallow,
        key: format!("{subject} {}", what.trim_matches('`')),
        message: format!(
            "`{subject}` logs {} and {}",
            origin(&site.error, site.call.as_deref()),
            site.outcome
        ),
        notes: vec![
            format!(
                "{}: the {} only calls `{}`, then {}",
                at(&location, site.column),
                site.shape,
                site.logger,
                site.outcome
            ),
            format!("{}, so `?` could have passed the error on", site.returns),
        ],
        location: Some(location),
    }
}

fn report_erasure(program: &Program, site: &SourceErasure) -> Diagnostic {
    let subject = subject(program, site.file, site.holder);
    let location = Location {
        file: program.file(site.file).path.clone(),
        line: site.line,
    };
    let what = site.call.as_deref().unwrap_or(&site.error);
    let origin = origin(&site.error, site.call.as_deref());
    let (message, how) = if site.via == "`|_|`" {
        (
            format!(
                "`{subject}` replaces {origin} with a new `{}`, dropping the error and its `source()` chain",
                site.target
            ),
            format!("{}: `map_err(|_| ..)` never looks at the error", at(&location, site.column)),
        )
    } else {
        (
            format!(
                "`{subject}` turns {origin} into text with {}, dropping its `source()` chain",
                site.via
            ),
            format!(
                "{}: `map_err` only uses the error through {} to build the `{}`",
                at(&location, site.column),
                site.via,
                site.target
            ),
        )
    };
    Diagnostic {
        lint: Lint::ErrorSourceErasure,
        key: format!("{subject} {}", what.trim_matches('`')),
        message,
        notes: vec![how, site.holds.clone()],
        location: Some(location),
    }
}
