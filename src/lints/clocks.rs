use std::collections::BTreeMap;

use super::report::{Site, legit, subject, summarize_sites};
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
        .filter_map(|((file, holder), uses)| report(program, file, holder, uses))
        .collect()
}

fn report(
    program: &Program,
    file: FileId,
    holder: Option<ItemId>,
    uses: Vec<&ClockUse>,
) -> Option<Diagnostic> {
    let path = &program.file(file)?.path;
    let test = subject(program, file, holder)?;
    let waits = uses.iter().any(|clock| !clock.call.ends_with("::now"));
    let reads = uses.iter().any(|clock| clock.call.ends_with("::now"));
    let fix = fix(&test, waits, reads);
    let sites = uses
        .into_iter()
        .map(|clock| Site {
            line: clock.line,
            column: clock.column,
            end: clock.end,
            label: clock.call,
            here: if clock.call.ends_with("::now") {
                format!(
                    "`{}` reads the system clock, so what the test sees depends on how fast it runs",
                    clock.call
                )
            } else {
                format!(
                    "`{}` waits in real time, so the test takes that long and races what it waits for",
                    clock.call
                )
            },
        })
        .collect();
    let summary = summarize_sites(path, sites, "more call");
    Some(Diagnostic {
        edits: Vec::new(),
        lint: Lint::TimeInTest,
        message: format!("`{test}` uses the real clock: {}", summary.labels),
        key: test,
        location: summary.location,
        evidence: summary.notes,
        fix,
        legit_if: legit(
            Lint::TimeInTest,
            "the test measures real time on purpose, such as a timeout guard, and its margin is wide enough that a slow machine cannot fail it",
        ),
    })
}

fn fix(test: &str, waits: bool, reads: bool) -> String {
    let wait = "wait for the event the test needs (a channel, `tokio::sync::Notify`) instead of sleeping, or pause Tokio's clock with `#[tokio::test(start_paused = true)]`";
    let read =
        "give the code under test a clock the test controls instead of reading the system clock";
    match (waits, reads) {
        (true, true) => format!("in `{test}`, {wait}; {read}"),
        (true, false) => format!("in `{test}`, {wait}"),
        _ => format!("in `{test}`, {read}"),
    }
}
