//! `korsai fix`: makes the changes that findings with edits ask for, keeps those that build,
//! and reports what is left for a person.

use std::collections::{BTreeMap, HashMap};
use std::fmt::Write as _;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

use crate::diagnostic::{Change, Diagnostic, Edit, Error, Lint};
use crate::{Configuration, Fixing, Report, check};

mod hidden;

/// What `korsai fix` did.
#[derive(Debug)]
pub struct Fixed {
    /// Findings whose edits were kept.
    pub applied: Vec<Diagnostic>,
    /// Findings whose edits broke the build or did not match the source, and were undone.
    pub undone: Vec<Diagnostic>,
    /// Findings left alone because code that `#[cfg]` leaves out of this build mentions a
    /// name their edits remove or narrow: the build here cannot tell whether it still compiles.
    pub gated: Vec<Diagnostic>,
    /// Whether `cargo fmt` formatted the changed code.
    pub formatted: bool,
    /// The findings after the fixes; with `--dry-run`, those the fixes would leave.
    pub left: Report,
    /// Whether the files went back as they were.
    pub dry_run: bool,
}

/// Runs the selected rules, applies the edits of their findings, keeps the edits with which
/// the workspace still builds, and runs them again. With `--dry-run`, or on an error, the files
/// go back as they were.
///
/// # Errors
///
/// Returns an error when the workspace does not build or has uncommitted changes (unless
/// `--allow-dirty`), a file cannot be read or written, or the analysis fails.
pub fn fix(configuration: &Configuration, fixing: Fixing) -> Result<Fixed, Error> {
    let report = check(configuration)?;
    if !fixing.allow_dirty {
        clean_tree(&report.root)?;
    }
    let root = report.root.clone();
    let mut groups: Vec<Group> = Vec::new();
    let mut taken: Vec<(String, usize, usize)> = Vec::new();
    let mut originals: HashMap<String, String> = HashMap::new();
    let mut undone = Vec::new();
    let mut gated = Vec::new();
    let elsewhere = if report.diagnostics.iter().any(|d| !d.edits.is_empty()) {
        let active = hidden::Active::of(
            &root,
            configuration.target.as_deref(),
            configuration.all_features,
        );
        hidden::scan(&root, &active)?
    } else {
        Vec::new()
    };
    for diagnostic in report.diagnostics {
        if diagnostic.edits.is_empty() {
            continue;
        }
        match locate_all(&root, &diagnostic.edits, &mut originals)? {
            Some(spans) if mentioned_elsewhere(&root, &spans, &originals, &elsewhere) => {
                gated.push(diagnostic);
            }
            Some(spans) if !overlapping(&spans, &taken) => {
                taken.extend(
                    spans
                        .iter()
                        .map(|span| (span.file.clone(), span.from, span.to)),
                );
                groups.push(Group { diagnostic, spans });
            }
            _ => undone.push(diagnostic),
        }
    }
    let formatted_before = !fixing.dry_run && !groups.is_empty() && formatted(&root);
    let mut kept: Vec<usize> = Vec::new();
    let mut broke: Vec<usize> = Vec::new();
    let outcome = settle(
        configuration,
        &root,
        &groups,
        &originals,
        (0..groups.len()).collect(),
        &mut kept,
        &mut broke,
    )
    .and_then(|()| write(&root, &groups, &originals, &kept))
    .map(|()| !kept.is_empty() && formatted_before && run_fmt(&root))
    .and_then(|formatted| Ok((formatted, check(configuration)?)));
    if outcome.is_err() || fixing.dry_run {
        restore(&root, &originals)?;
    }
    let (formatted, left) = outcome?;
    let mut groups: Vec<Option<Group>> = groups.into_iter().map(Some).collect();
    let mut take = |index: usize| groups.get_mut(index).and_then(Option::take);
    let applied = kept
        .iter()
        .filter_map(|&i| take(i))
        .map(|g| g.diagnostic)
        .collect();
    undone.extend(broke.iter().filter_map(|&i| take(i)).map(|g| g.diagnostic));
    Ok(Fixed {
        applied,
        undone,
        gated,
        formatted,
        left,
        dry_run: fixing.dry_run,
    })
}

/// The edits of one finding, as byte ranges of the original files.
struct Group {
    diagnostic: Diagnostic,
    spans: Vec<Span>,
}

struct Span {
    file: String,
    from: usize,
    to: usize,
    text: String,
}

/// Keeps every group of `trying` with which the workspace builds on top of `kept`: all at
/// once when they build together, else each half on its own.
fn settle(
    configuration: &Configuration,
    root: &Path,
    groups: &[Group],
    originals: &HashMap<String, String>,
    trying: Vec<usize>,
    kept: &mut Vec<usize>,
    broke: &mut Vec<usize>,
) -> Result<(), Error> {
    if trying.is_empty() {
        return Ok(());
    }
    let with: Vec<usize> = kept.iter().chain(&trying).copied().collect();
    write(root, groups, originals, &with)?;
    if check(configuration).is_ok() {
        kept.extend(trying);
        return Ok(());
    }
    if let [only] = trying.as_slice() {
        broke.push(*only);
        return Ok(());
    }
    let Some((left, right)) = trying.split_at_checked(trying.len() / 2) else {
        return Ok(());
    };
    let right = right.to_vec();
    settle(
        configuration,
        root,
        groups,
        originals,
        left.to_vec(),
        kept,
        broke,
    )?;
    settle(configuration, root, groups, originals, right, kept, broke)
}

/// Writes every file that a group touches: the original text with the edits of `chosen`.
fn write(
    root: &Path,
    groups: &[Group],
    originals: &HashMap<String, String>,
    chosen: &[usize],
) -> Result<(), Error> {
    let mut by_file: BTreeMap<&str, Vec<&Span>> = BTreeMap::new();
    for file in originals.keys() {
        by_file.entry(file.as_str()).or_default();
    }
    for &index in chosen {
        for span in groups.get(index).into_iter().flat_map(|group| &group.spans) {
            by_file.entry(span.file.as_str()).or_default().push(span);
        }
    }
    for (file, mut spans) in by_file {
        let Some(original) = originals.get(file) else {
            continue;
        };
        spans.sort_by_key(|span| std::cmp::Reverse(span.from));
        let mut text = original.clone();
        for span in spans {
            text.replace_range(span.from..span.to, &span.text);
        }
        let path = root.join(file);
        fs::write(&path, text).map_err(|e| format!("cannot write {}: {e}", path.display()))?;
    }
    Ok(())
}

fn restore(root: &Path, originals: &HashMap<String, String>) -> Result<(), Error> {
    for (file, text) in originals {
        let path = root.join(file);
        fs::write(&path, text).map_err(|e| format!("cannot write {}: {e}", path.display()))?;
    }
    Ok(())
}

/// The byte ranges of `edits`, reading each file once into `originals`; `None` when one of
/// them does not match the source.
fn locate_all(
    root: &Path,
    edits: &[Edit],
    originals: &mut HashMap<String, String>,
) -> Result<Option<Vec<Span>>, Error> {
    let mut spans = Vec::new();
    for edit in edits {
        if !originals.contains_key(&edit.file) {
            let path = root.join(&edit.file);
            let text = fs::read_to_string(&path)
                .map_err(|e| format!("cannot read {}: {e}", path.display()))?;
            originals.insert(edit.file.clone(), text);
        }
        let Some(text) = originals.get(&edit.file) else {
            return Ok(None);
        };
        match locate(text, edit) {
            Some(span) => spans.push(span),
            None => return Ok(None),
        }
    }
    Ok(Some(spans))
}

fn locate(text: &str, edit: &Edit) -> Option<Span> {
    let from = offset(text, edit.start)?;
    let to = offset(text, edit.end)?;
    match &edit.change {
        Change::Replace { from: was, to: now } => (text.get(from..to)? == was).then(|| Span {
            file: edit.file.clone(),
            from,
            to,
            text: now.clone(),
        }),
        Change::Delete => {
            let (from, to) = whole_lines(text, from, to)?;
            Some(Span {
                file: edit.file.clone(),
                from,
                to,
                text: String::new(),
            })
        }
    }
}

/// The byte offset of a 1-based line and character column.
fn offset(text: &str, (line, column): (u32, u32)) -> Option<usize> {
    let line_start = if line <= 1 {
        0
    } else {
        text.match_indices('\n')
            .nth(usize::try_from(line).ok()? - 2)
            .map(|(at, _)| at + 1)?
    };
    let rest = text.get(line_start..)?;
    let column = usize::try_from(column).ok()?.checked_sub(1)?;
    let within = rest
        .char_indices()
        .map(|(at, _)| at)
        .chain(std::iter::once(rest.len()))
        .nth(column)?;
    Some(line_start + within)
}

/// The lines a definition from `from` to `to` takes, with the comments and attributes
/// right above it, and the blank line after it when one is also before it. `None` when other
/// code shares its first or last line.
fn whole_lines(text: &str, from: usize, to: usize) -> Option<(usize, usize)> {
    let mut start = line_start(text, from);
    if !text.get(start..from)?.trim().is_empty() {
        return None;
    }
    let mut end = text
        .get(to..)?
        .find('\n')
        .map_or(text.len(), |at| to + at + 1);
    if !text.get(to..end)?.trim().is_empty() {
        return None;
    }
    while let Some(top) = attribute_above(text, start) {
        start = top;
    }
    let before = text.get(..start)?;
    let blank_before = before.is_empty() || before.ends_with("\n\n");
    let after = text.get(end..)?;
    let next = after
        .find('\n')
        .map_or(after, |at| after.get(..at).unwrap_or(after));
    if blank_before && next.trim().is_empty() && !after.is_empty() {
        // One blank line stays between the neighbours.
        end += next.len() + 1;
    } else if blank_before
        && !before.is_empty()
        && (after.is_empty() || next.trim_start().starts_with('}'))
    {
        // The last definition of a block or file: the blank line above it goes too.
        start -= 1;
    }
    Some((start, end))
}

/// Where the comment or attribute that ends on the line above `start` begins.
fn attribute_above(text: &str, start: usize) -> Option<usize> {
    let above = line_start(text, start.checked_sub(1)?);
    let line = text.get(above..start)?.trim();
    if line.starts_with("//") && !line.starts_with("//!") {
        return Some(above);
    }
    if line.starts_with("#[") && brackets(line) == 0 {
        return Some(above);
    }
    if !line.ends_with(']') || brackets(line) <= 0 {
        return None;
    }
    // An attribute over several lines: climb to the `#[` that opens it.
    let mut depth = brackets(line);
    let mut top = above;
    while depth > 0 {
        let up = line_start(text, top.checked_sub(1)?);
        let line = text.get(up..top)?.trim();
        depth += brackets(line);
        top = up;
        if depth == 0 {
            return line.starts_with("#[").then_some(top);
        }
    }
    None
}

/// The start of the line that holds byte `at`.
fn line_start(text: &str, at: usize) -> usize {
    text.get(..at)
        .and_then(|before| before.rfind('\n'))
        .map_or(0, |newline| newline + 1)
}

/// `]` count minus `[` count: how many brackets a line closes that open above it.
fn brackets(line: &str) -> i32 {
    let mut depth = 0_i32;
    for c in line.chars() {
        match c {
            ']' => depth += 1,
            '[' => depth -= 1,
            _ => {}
        }
    }
    depth
}

/// Whether code that `#[cfg]` leaves out of this build, outside `spans`, mentions a name that
/// `spans` remove or narrow.
fn mentioned_elsewhere(
    root: &Path,
    spans: &[Span],
    originals: &HashMap<String, String>,
    elsewhere: &[hidden::Hidden],
) -> bool {
    let names: Vec<String> = spans
        .iter()
        .flat_map(|span| touched(originals.get(&span.file).map_or("", String::as_str), span))
        .collect();
    // A name that only loses its `pub` stays visible in its own library; another package
    // reaches it only through a dependency.
    let narrows = spans.iter().all(|span| !span.text.is_empty());
    let owners: Vec<(Option<PathBuf>, Option<String>)> = spans
        .iter()
        .map(|span| {
            let dir = hidden::package(&root.join(&span.file));
            let name = dir.as_deref().and_then(hidden::package_name);
            (dir, name)
        })
        .collect();
    elsewhere.iter().any(|gated| {
        let inside = spans.iter().any(|span| {
            gated.file == root.join(&span.file) && gated.from < span.to && span.from < gated.to
        });
        let reaches = owners.iter().any(|(dir, name)| {
            if *dir == gated.package {
                !(narrows && gated.in_library())
            } else {
                name.as_deref().is_none_or(|name| gated.may_depend_on(name))
            }
        });
        !inside && reaches && names.iter().any(|name| gated.mentions(name))
    })
}

/// The names a span removes, or the one it narrows: a `pub` before `fn name` or a field.
fn touched(original: &str, span: &Span) -> Vec<String> {
    let Some(changed) = original.get(span.from..span.to) else {
        return Vec::new();
    };
    if span.text.is_empty() {
        return hidden::defined(changed);
    }
    let rest = original.get(span.to..).unwrap_or_default();
    let line = rest.lines().next().unwrap_or_default();
    let mut names = hidden::defined(line);
    names.truncate(1);
    if names.is_empty() {
        // A field: `pub name: Type`.
        let field: String = hidden::code_only(line)
            .trim_start()
            .chars()
            .take_while(|&c| c.is_alphanumeric() || c == '_')
            .collect();
        names.extend((!field.is_empty()).then_some(field));
    }
    names
}

/// Whether two of `spans`, or one of them and one of `taken`, change the same text.
fn overlapping(spans: &[Span], taken: &[(String, usize, usize)]) -> bool {
    spans.iter().enumerate().any(|(index, span)| {
        let hits = |file: &str, from: usize, to: usize| {
            file == span.file && span.from < to && from < span.to
        };
        taken.iter().any(|(file, from, to)| hits(file, *from, *to))
            || spans
                .get(..index)
                .into_iter()
                .flatten()
                .any(|other| hits(&other.file, other.from, other.to))
    })
}

/// Fails when git shows uncommitted changes under `root`, or git does not track `root`:
/// then the fixes could not be told apart and undone.
fn clean_tree(root: &Path) -> Result<(), Error> {
    let output = Command::new("git")
        .arg("-C")
        .arg(root)
        .args(["status", "--porcelain", "--untracked-files=no", "--", "."])
        .output()
        .map_err(|e| format!("cannot run git: {e}; pass --allow-dirty to fix anyway"))?;
    // A workspace in a directory git ignores is not under version control either.
    let ignored = Command::new("git")
        .arg("-C")
        .arg(root)
        .args(["check-ignore", "-q", "."])
        .status()
        .is_ok_and(|status| status.success());
    if !output.status.success() || ignored {
        return Err(Error::new(format!(
            "git does not track {}, so the fixes could not be undone; pass --allow-dirty to fix anyway",
            root.display()
        )));
    }
    let changed = String::from_utf8_lossy(&output.stdout);
    if changed.trim().is_empty() {
        return Ok(());
    }
    Err(Error::new(format!(
        "the work tree has uncommitted changes; commit or stash them so the fixes can be reviewed apart, or pass --allow-dirty:\n{}",
        changed.trim_end()
    )))
}

/// Whether `cargo fmt --check` passes: then formatting the fixed code changes only the fixes.
fn formatted(root: &Path) -> bool {
    Command::new("cargo")
        .current_dir(root)
        .args(["fmt", "--all", "--check"])
        .output()
        .is_ok_and(|output| output.status.success())
}

fn run_fmt(root: &Path) -> bool {
    Command::new("cargo")
        .current_dir(root)
        .args(["fmt", "--all"])
        .output()
        .is_ok_and(|output| output.status.success())
}

/// The summary `korsai fix` prints.
#[must_use]
pub fn render(fixed: &Fixed) -> String {
    let mut out = String::new();
    let verb = if fixed.dry_run { "would fix" } else { "fixed" };
    let _ = writeln!(
        out,
        "korsai: {verb} {}",
        counted(fixed.applied.len(), "finding")
    );
    for (lint, count) in by_rule(&fixed.applied) {
        let _ = writeln!(out, "  {count:>5}  {}", lint.name());
    }
    if !fixed.undone.is_empty() {
        let _ = writeln!(
            out,
            "korsai: left {} as they were: the fix broke the build or no longer matched the code",
            counted(fixed.undone.len(), "fixable finding")
        );
        for diagnostic in &fixed.undone {
            let _ = writeln!(out, "  {}", described(diagnostic));
        }
    }
    if !fixed.gated.is_empty() {
        let _ = writeln!(
            out,
            "korsai: left {} as they were: code that `#[cfg]` leaves out of this build mentions their names, so only a build with that platform or feature can tell",
            counted(fixed.gated.len(), "fixable finding")
        );
        for diagnostic in &fixed.gated {
            let _ = writeln!(out, "  {}", described(diagnostic));
        }
    }
    if fixed.formatted {
        let _ = writeln!(out, "korsai: formatted the fixed code with cargo fmt");
    }
    let left = &fixed.left.diagnostics;
    if left.is_empty() {
        let _ = writeln!(out, "korsai: no findings left");
    } else {
        let _ = writeln!(
            out,
            "korsai: {} left that korsai could not fix by itself; `korsai check` lists them",
            counted(left.len(), "finding")
        );
        for (lint, count) in by_rule(left) {
            let _ = writeln!(out, "  {count:>5}  {}", lint.name());
        }
    }
    out
}

/// The finding as `file:line:column: rule` and its key in backticks.
fn described(diagnostic: &Diagnostic) -> String {
    let at = diagnostic.location.as_ref().map_or_else(String::new, |at| {
        format!("{}:{}:{}: ", at.file, at.line, at.column)
    });
    format!("{at}{} `{}`", diagnostic.lint.name(), diagnostic.key)
}

fn by_rule(diagnostics: &[Diagnostic]) -> Vec<(Lint, usize)> {
    let mut counts: BTreeMap<Lint, usize> = BTreeMap::new();
    for diagnostic in diagnostics {
        *counts.entry(diagnostic.lint).or_default() += 1;
    }
    let mut counts: Vec<(Lint, usize)> = counts.into_iter().collect();
    counts.sort_by(|a, b| b.1.cmp(&a.1).then(a.0.cmp(&b.0)));
    counts
}

fn counted(count: usize, noun: &str) -> String {
    if count == 1 {
        format!("1 {noun}")
    } else {
        format!("{count} {noun}s")
    }
}

#[cfg(test)]
mod tests {
    use super::{offset, whole_lines};

    #[test]
    fn offsets_count_characters() {
        let text = "ab\nпривет x\n";
        assert_eq!(offset(text, (1, 1)), Some(0));
        assert_eq!(offset(text, (2, 1)), Some(3));
        assert_eq!(offset(text, (2, 8)), Some(3 + "привет ".len()));
    }

    #[test]
    fn a_deleted_definition_takes_its_docs_attributes_and_one_blank_line() {
        let text = "fn a() {}\n\n/// Doc.\n#[cfg_attr(\n    test,\n    allow(x)\n)]\n#[inline]\nfn b() {}\n\nfn c() {}\n";
        let from = text.find("fn b").unwrap_or(0);
        let to = from + "fn b() {}".len();
        let (start, end) = whole_lines(text, from, to).unwrap_or((0, 0));
        let mut kept = text.to_owned();
        kept.replace_range(start..end, "");
        assert_eq!(kept, "fn a() {}\n\nfn c() {}\n");
    }

    #[test]
    fn the_last_definition_of_a_block_takes_the_blank_line_above() {
        let text = "impl A {\n    fn a() {}\n\n    fn b() {}\n}\n";
        let from = text.find("fn b").unwrap_or(0);
        let (start, end) = whole_lines(text, from, from + "fn b() {}".len()).unwrap_or((0, 0));
        let mut kept = text.to_owned();
        kept.replace_range(start..end, "");
        assert_eq!(kept, "impl A {\n    fn a() {}\n}\n");
    }

    #[test]
    fn a_definition_that_shares_its_line_stays() {
        let text = "struct A; struct B;\n";
        let from = text.find("struct B").unwrap_or(0);
        assert_eq!(whole_lines(text, from, text.len() - 1), None);
    }
}
