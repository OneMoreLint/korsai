use std::collections::BTreeMap;

use super::report::{Site, subject, summarize_sites};
use super::{Diagnostic, Lint};
use crate::facts::{ClockUse, FileId, ItemId, Program};

pub fn check(program: &Program) -> Vec<Diagnostic> {
    let mut tests: BTreeMap<(FileId, Option<ItemId>), Vec<&ClockUse>> = BTreeMap::new();
    for clock in &program.clock_uses {
        tests
            .entry((clock.file, clock.holder))
            .or_default()
            .push(clock);
    }
    tests
        .into_iter()
        .map(|((file, holder), uses)| report(program, file, holder, uses))
        .collect()
}

fn report(
    program: &Program,
    file: FileId,
    holder: Option<ItemId>,
    uses: Vec<&ClockUse>,
) -> Diagnostic {
    let path = &program.file(file).path;
    let test = subject(program, file, holder);
    let sites = uses
        .into_iter()
        .map(|clock| Site {
            line: clock.line,
            column: clock.column,
            label: clock.call,
        })
        .collect();
    let summary = summarize_sites(path, sites, "more call");
    Diagnostic {
        lint: Lint::TimeInTest,
        message: format!("`{test}` uses the real clock: {}", summary.labels),
        key: test,
        location: summary.location,
        notes: summary.notes,
    }
}
