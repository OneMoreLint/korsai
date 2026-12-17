use std::collections::hash_map::Entry;
use std::collections::{BTreeMap, BTreeSet, HashMap, VecDeque};

mod locks;

use super::report::{
    Site, is_production_fn, item_display, legit, production_callees, summarize_sites,
    when_it_panics,
};
use super::{Diagnostic, Lint};
use crate::facts::{FileId, ItemId, PanicKind, PanicSite, Program};
use crate::models::normalize_crate_name;
use crate::settings::PanicReachableOptions;
use locks::{Locks, Row};

/// What a finding is about: the panics of one function, or those that one workspace
/// `macro_rules!` writes into every function that calls it.
#[derive(PartialEq, Eq, PartialOrd, Ord)]
enum Subject<'p> {
    Function(ItemId),
    Macro(&'p str),
}

pub fn check(
    program: &Program,
    generated: &dyn Fn(&str) -> bool,
    options: &PanicReachableOptions,
) -> Vec<Diagnostic> {
    let mut sites: BTreeMap<(Subject<'_>, FileId), Vec<&PanicSite>> = BTreeMap::new();
    for site in &program.panic_sites {
        if is_ignored(site, options) {
            continue;
        }
        let Some(file) = program.file(site.file) else {
            continue;
        };
        if file.generated || file.test {
            continue;
        }
        if let Some(holder) = site.holder
            && is_production_fn(program, holder)
        {
            let subject = site
                .macro_body
                .as_deref()
                .map_or(Subject::Function(holder), Subject::Macro);
            sites.entry((subject, site.file)).or_default().push(site);
        }
    }
    if sites.is_empty() {
        return Vec::new();
    }
    let reached = reach_from_public_api(program);
    let locks = Locks::build(program);
    sites
        .into_iter()
        .filter_map(|((subject, file), found)| {
            let paths: Vec<Vec<ItemId>> = found
                .iter()
                .filter_map(|site| path_to(&reached, site.holder?))
                .collect();
            let by_hand = |path: &Vec<ItemId>| {
                matches!(subject, Subject::Function(_))
                    || path
                        .last()
                        .is_some_and(|&holder| !in_generated_file(program, holder, generated))
            };
            let shortest = |hand_only: bool| {
                paths
                    .iter()
                    .filter(|path| !hand_only || by_hand(path))
                    .min_by_key(|path| (path.len(), path.last().copied()))
            };
            let path = shortest(true).or_else(|| shortest(false))?.clone();
            let mut found = found;
            let written_in = match subject {
                Subject::Function(_) => None,
                Subject::Macro(name) => {
                    let mut callers: Vec<ItemId> =
                        found.iter().filter_map(|site| site.holder).collect();
                    callers.sort_unstable();
                    callers.dedup();
                    found.sort_by_key(|site| (site.line, site.column));
                    found.dedup_by_key(|site| (site.line, site.column));
                    Some((name, callers.len()))
                }
            };
            report(program, &locks, file, &path, &found, written_in)
        })
        .collect()
}

fn in_generated_file(program: &Program, id: ItemId, generated: &dyn Fn(&str) -> bool) -> bool {
    program
        .item(id)
        .and_then(|item| item.file)
        .and_then(|file| program.file(file))
        .is_some_and(|file| file.generated || generated(&file.path))
}

/// For every function reached from a function a library exports, the function it was reached
/// from (`None` for an exported one): one breadth-first search from all of them at once, so
/// each path is a shortest one.
fn reach_from_public_api(program: &Program) -> HashMap<ItemId, Option<ItemId>> {
    let callees = production_callees(program);

    let mut reached: HashMap<ItemId, Option<ItemId>> = HashMap::new();
    let mut queue: VecDeque<ItemId> = VecDeque::new();
    for (index, item) in program.items.iter().enumerate() {
        let id = ItemId::new(index);
        let skip_package = program.tree.package_of(item.owner).is_some_and(|package| {
            program.dev_only_packages.contains(&package)
                || program.build_only_packages.contains(&package)
        });
        if item.in_lib && item.exported && !skip_package && is_production_fn(program, id) {
            reached.insert(id, None);
            queue.push_back(id);
        }
    }
    while let Some(current) = queue.pop_front() {
        for &next in callees.get(&current).into_iter().flatten() {
            if let Entry::Vacant(slot) = reached.entry(next) {
                slot.insert(Some(current));
                queue.push_back(next);
            }
        }
    }
    reached
}

/// The call path from an exported function to `target`, exported function first.
fn path_to(reached: &HashMap<ItemId, Option<ItemId>>, target: ItemId) -> Option<Vec<ItemId>> {
    let mut path = vec![target];
    let mut cursor = *reached.get(&target)?;
    while let Some(previous) = cursor {
        path.push(previous);
        cursor = reached.get(&previous).copied().flatten();
    }
    path.reverse();
    Some(path)
}

fn report(
    program: &Program,
    locks: &Locks,
    file: FileId,
    path: &[ItemId],
    found: &[&PanicSite],
    written_in: Option<(&str, usize)>,
) -> Option<Diagnostic> {
    let names = path
        .iter()
        .map(|&id| item_display(program, id))
        .collect::<Option<Vec<String>>>()?;
    let holder = names.last()?.clone();
    let root = names.first()?.clone();
    let sites = found
        .iter()
        .map(|site| Site {
            line: site.line,
            column: site.column,
            end: site.end,
            label: site.call.as_str(),
            here: format!("`{}` {}", site.call, when_it_panics(site.kind)),
        })
        .collect();
    let mut summary = summarize_sites(&program.file(file)?.path, sites, "more panic");
    let call_path = format!("call path: {}", names.join(" -> "));
    let (key, subject, message) = if let Some((name, callers)) = written_in {
        summary.notes = std::iter::once(call_path).chain(summary.notes).collect();
        let functions = if callers == 1 {
            "function"
        } else {
            "functions"
        };
        let reach = if names.len() > 1 {
            format!("the public `{root}` reaches the one in `{holder}`")
        } else {
            format!("one of them is the public `{root}`")
        };
        let message = format!(
            "`{name}` writes code that can panic ({}) into {callers} {functions}, and {reach}",
            summary.labels
        );
        (name.to_owned(), name.to_owned(), message)
    } else if names.len() > 1 {
        summary.notes = std::iter::once(call_path).chain(summary.notes).collect();
        let message = format!(
            "`{holder}` can panic ({}) and the public `{root}` reaches it",
            summary.labels
        );
        (holder.clone(), holder.clone(), message)
    } else {
        let message = format!("the public `{root}` can panic: {}", summary.labels);
        (holder.clone(), holder.clone(), message)
    };
    let analysed = lock_analysis(program, locks, found);
    let mut evidence = summary.notes;
    evidence.extend(analysed.evidence);
    Some(Diagnostic {
        edits: Vec::new(),
        lint: Lint::PanicReachableFromPub,
        key,
        message,
        location: summary.location,
        evidence,
        fix: fix(&subject, &root, found, analysed.fix.as_deref()),
        legit_if: legit(Lint::PanicReachableFromPub, &legit_if(&root, found)),
    })
}

const LOCK_FIX: &str = "a poisoned lock means that another holder panicked while it held the lock; make the code that runs under this lock unable to panic: check the input before you take the lock, let that code return an error instead of panicking, and send or notify after the guard drops; `expect` on the lock result can stay";

/// How to make an index or a panicking call impossible by the shape of the code, so the
/// compiler holds the bound.
const INDEX_FIX: &str = "make the index unnecessary: iterate or `zip` instead of counting, carry the item instead of its position, take a slice apart with `first`, `split_first`, `split_at_checked`, `chunk_by` or a slice pattern, take items out by what they are with `extract_if`, merge parallel lists into one list of structs, or index with a type that only valid positions construct (a `get` that skips an index that cannot miss hides a bug instead of fixing it)";

/// How to make an `unwrap`, an assertion or an `unreachable!` impossible by a type.
const TYPE_FIX: &str = "let a type carry what the code knows: `match` or `let else` on the value instead of unwrapping it, an enum whose variants hold only what each state has instead of an `Option` that one state always fills, a type with only the reachable cases instead of an `unreachable!` arm";

/// What the analysis of the locks says about the poisoned-lock sites of a finding.
struct LockAnalysis {
    /// The advice for the locks, when a site is a poisoned lock.
    fix: Option<String>,
    /// One line about the locks the analysis looked at.
    evidence: Option<String>,
}

fn lock_analysis(program: &Program, locks: &Locks, found: &[&PanicSite]) -> LockAnalysis {
    let mut advice: BTreeMap<String, String> = BTreeMap::new();
    let mut undecided = false;
    let mut evidence: Vec<String> = Vec::new();
    for site in found.iter().filter(|site| site.kind == PanicKind::Poisoned) {
        let (label, row, line) = if let Some(selected) = locks.selected(site) {
            (
                selected.label.clone(),
                selected.row.clone(),
                selected.evidence(),
            )
        } else {
            let at = program
                .file(site.file)
                .map_or_else(String::new, |file| format!("{}:{}", file.path, site.line));
            let row = Row::Undecided {
                reason: format!(
                    "this site is `{}`, and korsai analyses the code under a guard only where `lock`, `read` or `write` returns it",
                    site.call
                ),
                at: at.clone(),
            };
            (
                format!("`{}` at `{at}`", site.call),
                row,
                format!("`{}` at `{at}`: no critical section analysed", site.call),
            )
        };
        undecided |= row.is_undecided();
        advice.insert(label, row.fix());
        if !evidence.contains(&line) {
            evidence.push(line);
        }
    }
    let distinct: BTreeSet<&String> = advice.values().collect();
    let mut fix = match (advice.len(), distinct.first()) {
        (0, _) => None,
        (_, Some(text)) if distinct.len() == 1 => Some((*text).clone()),
        _ => Some(
            advice
                .iter()
                .map(|(label, text)| format!("for {label}: {text}"))
                .collect::<Vec<_>>()
                .join("; "),
        ),
    };
    if undecided && let Some(text) = fix.as_mut() {
        text.push_str("; ");
        text.push_str(LOCK_FIX);
    }
    LockAnalysis {
        fix,
        evidence: (!evidence.is_empty()).then(|| format!("lock analysis: {}", evidence.join("; "))),
    }
}

fn fix(subject: &str, root: &str, found: &[&PanicSite], lock_fix: Option<&str>) -> String {
    let has = |kinds: &[PanicKind]| found.iter().any(|site| kinds.contains(&site.kind));
    let shapes: Vec<&str> = [
        (has(&[PanicKind::Indexing, PanicKind::Call]), INDEX_FIX),
        (
            has(&[PanicKind::Unwrap, PanicKind::Assert, PanicKind::Macro]),
            TYPE_FIX,
        ),
    ]
    .into_iter()
    .filter_map(|(found, text)| found.then_some(text))
    .collect();
    let lock_fix = lock_fix.unwrap_or(LOCK_FIX);
    if shapes.is_empty() {
        return if has(&[PanicKind::Poisoned]) {
            lock_fix.to_owned()
        } else {
            format!("in `{subject}`, {LOCK_FIX}")
        };
    }
    let general = format!(
        "in `{subject}`, {}; where real input can fail it, return the failure as an `Option` or a `Result` and pass it up to `{root}` (`get`, `checked_*`, `?`)",
        shapes.join("; ")
    );
    if has(&[PanicKind::Poisoned]) {
        format!("{general}; for the locks, {lock_fix}")
    } else {
        general
    }
}

fn legit_if(root: &str, found: &[&PanicSite]) -> String {
    if found.iter().all(|site| site.kind == PanicKind::Poisoned) {
        "a holder of this lock panics on purpose, and stopping is safer than a read of the broken data".to_owned()
    } else {
        format!(
            "no input of `{root}` can make it panic and no type of this code can carry why: a contract of another crate, or a constant that the code parses at run time; a check elsewhere in the code is a reason to restructure, not to suppress"
        )
    }
}

fn is_ignored(site: &PanicSite, options: &PanicReachableOptions) -> bool {
    if options.allow.iter().any(|&allowed| allowed.matches(site)) {
        return true;
    }
    site.error_type.as_deref().is_some_and(|actual| {
        options
            .ignore_error_types
            .iter()
            .any(|pattern| matches_error_type(pattern, actual))
    })
}

fn matches_error_type(pattern: &str, actual: &str) -> bool {
    let pattern = pattern.trim();
    let Some((actual_krate, actual_rest)) = actual.split_once("::") else {
        return false;
    };
    let (actual_mods, actual_name) = match actual_rest.rsplit_once("::") {
        Some((mods, name)) => (mods, name),
        None => ("", actual_rest),
    };
    if let Some(prefix) = pattern.strip_suffix("::*") {
        let (pat_krate, pat_mods) = match prefix.split_once("::") {
            Some((krate, mods)) => (krate, Some(mods)),
            None => (prefix, None),
        };
        return crate_matches(pat_krate, actual_krate)
            && pat_mods.is_none_or(|mods| is_subsequence(mods.split("::"), actual_mods));
    }
    let Some((pat_krate, pat_rest)) = pattern.split_once("::") else {
        return false;
    };
    let (pat_mods, pat_name) = match pat_rest.rsplit_once("::") {
        Some((mods, name)) => (Some(mods), name),
        None => (None, pat_rest),
    };
    crate_matches(pat_krate, actual_krate)
        && pat_name == actual_name
        && pat_mods.is_none_or(|mods| is_subsequence(mods.split("::"), actual_mods))
}

fn crate_matches(pattern_crate: &str, actual_crate: &str) -> bool {
    let norm = normalize_crate_name(pattern_crate);
    norm == actual_crate
        || (norm == "std" && matches!(actual_crate, "core" | "alloc"))
        || (actual_crate == "std" && matches!(norm.as_str(), "core" | "alloc"))
}

fn is_subsequence<'a>(needles: impl Iterator<Item = &'a str>, haystack: &str) -> bool {
    let mut hay = haystack.split("::").filter(|seg| !seg.is_empty());
    for needle in needles {
        if !hay.any(|seg| seg == needle) {
            return false;
        }
    }
    true
}

#[cfg(test)]
mod tests {
    use super::matches_error_type;

    #[test]
    fn error_type_matching_handles_reexports_and_std_aliases() {
        assert!(matches_error_type(
            "std::sync::PoisonError",
            "std::sync::poison::PoisonError"
        ));
        assert!(matches_error_type("std::fmt::Error", "core::fmt::Error"));
        assert!(matches_error_type(
            "std::string::FromUtf8Error",
            "alloc::string::FromUtf8Error"
        ));
        assert!(matches_error_type(
            "my-crate::MyErr",
            "my_crate::internal::MyErr"
        ));
        assert!(matches_error_type(
            "std::sync::*",
            "std::sync::poison::PoisonError"
        ));
        assert!(!matches_error_type(
            "std::sync::PoisonError",
            "std::io::Error"
        ));
        assert!(!matches_error_type("Error", "std::io::Error"));
    }
}
