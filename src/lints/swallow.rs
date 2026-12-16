//! `log-and-swallow` and `error-source-erasure`: one finding per site.

use std::collections::BTreeSet;

use super::report::{legit, subject};
use super::{Diagnostic, Lint, Location};
use crate::facts::{FileId, LogSwallow, Program, SourceErasure};

pub fn check(program: &Program, selected: &BTreeSet<Lint>) -> Vec<Diagnostic> {
    let mut diagnostics = Vec::new();
    if selected.contains(&Lint::LogAndSwallow) {
        diagnostics.extend(
            program
                .log_swallows
                .iter()
                .filter(|site| production(program, site.file))
                .filter_map(|site| report_swallow(program, site)),
        );
    }
    if selected.contains(&Lint::ErrorSourceErasure) {
        diagnostics.extend(
            program
                .source_erasures
                .iter()
                .filter(|site| production(program, site.file))
                .filter_map(|site| report_erasure(program, site)),
        );
    }
    diagnostics
}

fn production(program: &Program, file: FileId) -> bool {
    program
        .file(file)
        .is_some_and(|file| !file.generated && !file.test)
}

/// "the `std::io::Error` from `std::fs::read`", or "the `E` in `result`" for a local.
fn origin(error: &str, call: Option<&str>) -> String {
    match call {
        Some(local) if local.starts_with('`') => format!("the `{error}` in {local}"),
        Some(call) => format!("the `{error}` from `{call}`"),
        None => format!("a `{error}`"),
    }
}

fn report_swallow(program: &Program, site: &LogSwallow) -> Option<Diagnostic> {
    let subject = subject(program, site.file, site.holder)?;
    let location = Location {
        file: program.file(site.file)?.path.clone(),
        line: site.line,
        column: site.column,
        end: Some(site.end),
    };
    let what = site.call.as_deref().unwrap_or(&site.error);
    Some(Diagnostic {
        edits: Vec::new(),
        lint: Lint::LogAndSwallow,
        key: format!("{subject} {}", what.trim_matches('`')),
        message: format!(
            "`{subject}` logs {} and {}",
            origin(&site.error, site.call.as_deref()),
            site.outcome
        ),
        evidence: vec![
            format!(
                "the {} only calls `{}`, then {}",
                site.shape, site.logger, site.outcome
            ),
            format!("{}, so `?` could have passed the error on", site.returns),
        ],
        fix: format!(
            "in `{subject}`, return {} with `?` (add context with `.context(..)` or a variant of your error type) instead of logging it, or handle it",
            origin(&site.error, site.call.as_deref())
        ),
        legit_if: format!(
            "going on after the failure is the intended behavior and callers do not need to know; then say why in a comment in the {}",
            site.shape
        ),
        location: Some(location),
    })
}

fn report_erasure(program: &Program, site: &SourceErasure) -> Option<Diagnostic> {
    let subject = subject(program, site.file, site.holder)?;
    let location = Location {
        file: program.file(site.file)?.path.clone(),
        line: site.line,
        column: site.column,
        end: Some(site.end),
    };
    let what = site.call.as_deref().unwrap_or(&site.error);
    let origin = origin(&site.error, site.call.as_deref());
    let (message, how) = if site.via == "`|_|`" {
        (
            format!(
                "`{subject}` replaces {origin} with a new `{}`, dropping the error and its `source()` chain",
                site.target
            ),
            "`map_err(|_| ..)` never looks at the error".to_owned(),
        )
    } else {
        (
            format!(
                "`{subject}` turns {origin} into text with {}, dropping its `source()` chain",
                site.via
            ),
            format!(
                "{} only uses the error through {} to build the `{}`",
                site.shape, site.via, site.target
            ),
        )
    };
    Some(Diagnostic {
        edits: Vec::new(),
        lint: Lint::ErrorSourceErasure,
        key: format!("{subject} {}", what.trim_matches('`')),
        message,
        evidence: vec![how, site.holds.clone()],
        fix: format!(
            "in {}, keep {origin} as the source of the `{}`: {}",
            site.shape, site.target, site.holds
        ),
        legit_if: legit(
            Lint::ErrorSourceErasure,
            "the error crosses a boundary where its cause must not leak, such as a message sent to a client",
        ),
        location: Some(location),
    })
}
