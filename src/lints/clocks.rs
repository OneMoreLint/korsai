use std::collections::BTreeMap;

use super::report::{HELD_IN_MIND, clickable, counted, listed};
use super::{Diagnostic, Lint, Location};
use crate::facts::{ClockUse, FileId, ItemId, Program};

pub fn check(program: &Program) -> Vec<Diagnostic> {
    let mut tests: BTreeMap<(FileId, Option<ItemId>), Vec<&ClockUse>> = BTreeMap::new();
    for clock in &program.clock_uses {
        tests.entry((clock.file, clock.holder)).or_default().push(clock);
    }
    tests
        .into_iter()
        .map(|((file, holder), uses)| report(program, file, holder, uses))
        .collect()
}

fn report(program: &Program, file: FileId, holder: Option<ItemId>, mut uses: Vec<&ClockUse>) -> Diagnostic {
    let path = &program.file(file).path;
    let test = match holder {
        Some(item) => {
            let item = program.item(item);
            format!("{}::{}", program.tree.display(item.owner), item.name)
        }
        None => path.clone(),
    };
    uses.sort_by_key(|clock| (clock.line, clock.column, clock.call));
    let site = |clock: &ClockUse| Location {
        file: path.clone(),
        line: clock.line,
        column: clock.column,
    };
    let mut notes: Vec<String> = uses
        .iter()
        .take(HELD_IN_MIND)
        .map(|clock| format!("{}: `{}`", clickable(&site(clock)), clock.call))
        .collect();
    if uses.len() > HELD_IN_MIND {
        notes.push(format!("and {}", counted(uses.len() - HELD_IN_MIND, "more call")));
    }
    let mut counts: BTreeMap<&str, usize> = BTreeMap::new();
    for clock in &uses {
        *counts.entry(clock.call).or_default() += 1;
    }
    let mut calls: Vec<(usize, &str)> = counts.into_iter().map(|(call, count)| (count, call)).collect();
    calls.sort_by(|(a, call_a), (b, call_b)| b.cmp(a).then_with(|| call_a.cmp(call_b)));
    let named: Vec<String> = calls.iter().map(|(_, call)| format!("`{call}`")).collect();
    Diagnostic {
        lint: Lint::TimeInTest,
        key: test.clone(),
        message: format!("`{test}` uses the real clock: {}", listed(&named)),
        location: uses.first().map(|clock| site(clock)),
        notes,
    }
}
