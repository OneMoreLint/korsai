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
    /// Findings whose edits broke the build, and were undone.
    pub undone: Vec<Diagnostic>,
    /// Findings whose code is not in a shape their edits can change, or whose lines another
    /// finding's edits change.
    pub unmatched: Vec<Diagnostic>,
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
    // What the chosen findings change: file, byte range, and whether it is a deletion.
    let mut taken: Vec<(String, usize, usize, bool)> = Vec::new();
    let mut originals: HashMap<String, String> = HashMap::new();
    let mut unmatched = Vec::new();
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
                        .map(|span| (span.file.clone(), span.from, span.to, span.text.is_none())),
                );
                groups.push(Group { diagnostic, spans });
            }
            _ => unmatched.push(diagnostic),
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
    let undone = broke
        .iter()
        .filter_map(|&i| take(i))
        .map(|g| g.diagnostic)
        .collect();
    Ok(Fixed {
        applied,
        undone,
        unmatched,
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
    /// What replaces the range; `None` when a deletion takes it, which may overlap another.
    text: Option<String>,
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
        spans.sort_by_key(|span| (span.from, span.to));
        // Deletions of neighbours can share the blank line between them: one deletion each.
        let mut merged: Vec<(usize, usize, Option<&str>)> = Vec::new();
        for span in spans {
            match merged.last_mut() {
                Some(last) if span.text.is_none() && last.2.is_none() && span.from < last.1 => {
                    last.1 = last.1.max(span.to);
                }
                _ => merged.push((span.from, span.to, span.text.as_deref())),
            }
        }
        let mut text = original.clone();
        for (mut from, to, with) in merged.into_iter().rev() {
            // A run of deletions that ends a block takes the blank line above it too.
            let closes = original
                .get(to..)
                .is_some_and(|after| after.trim_start_matches([' ', '\t']).starts_with('}'));
            if with.is_none() && closes && original.get(..from).is_some_and(|b| b.ends_with("\n\n"))
            {
                from -= 1;
            }
            text.replace_range(from..to, with.unwrap_or_default());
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
            text: Some(now.clone()),
        }),
        Change::Delete => {
            let (from, to) = whole_lines(text, from, to)?;
            Some(Span {
                file: edit.file.clone(),
                from,
                to,
                text: None,
            })
        }
        Change::Rename { from: was, to: now } => {
            let line = text.get(from..)?;
            let line = line.get(..line.find('\n').unwrap_or(line.len()))?;
            let at = from + whole_word(line, was)?;
            Some(Span {
                file: edit.file.clone(),
                from: at,
                to: at + was.len(),
                text: Some(now.clone()),
            })
        }
        Change::DeleteUse => {
            let head = text.get(..from)?.rfind("pub use ")?;
            let end = to + text.get(to..)?.find(';')?;
            let name = text.get(from..to)?;
            let elsewhere = format!(
                "{} {}",
                hidden::code_only(text.get(..head)?),
                hidden::code_only(text.get(end..)?)
            );
            if hidden::mentions(&elsewhere, name) {
                // The module uses the name itself: it keeps a private `use` of a lone path.
                let alone = !text.get(head..end)?.contains('{');
                return alone.then(|| Span {
                    file: edit.file.clone(),
                    from: head,
                    to: head + "pub use".len(),
                    text: Some("use".to_owned()),
                });
            }
            let (from, to) = delete_use(text, from, to)?;
            Some(Span {
                file: edit.file.clone(),
                from,
                to,
                text: None,
            })
        }
    }
}

/// What goes when the name from `from` to `to` leaves its `pub use`: the whole statement
/// when it is the only name, else the name and a comma beside it in its `{ .. }` group.
fn delete_use(text: &str, from: usize, to: usize) -> Option<(usize, usize)> {
    let head = text.get(..from)?.rfind("pub use ")?;
    let path = text.get(head + "pub use ".len()..from)?;
    let end = to + text.get(to..)?.find(';')?;
    let plain = |c: char| c.is_alphanumeric() || "_:{},".contains(c) || c.is_whitespace();
    if !path.chars().all(plain) || !text.get(to..end)?.chars().all(plain) {
        return None;
    }
    let before = text.get(..from)?.trim_end();
    let after = text.get(to..)?;
    let next = after.trim_start();
    match (before.chars().next_back()?, next.chars().next()?) {
        // `pub use a::B;`, or `pub use a::{B};`.
        (':', ';') | ('{', '}') if path.matches('{').count() <= 1 => {
            whole_lines(text, head, end + 1)
        }
        // `B, ` up to the next name.
        ('{' | ',', ',') => {
            let comma = to + (after.len() - next.len()) + 1;
            let rest = text.get(comma..)?;
            Some((from, comma + (rest.len() - rest.trim_start().len())))
        }
        // `, B` after the last but one.
        (',', '}') => Some((before.len() - 1, to)),
        _ => None,
    }
}

/// The byte offset of the first whole identifier `name` in `line`.
fn whole_word(line: &str, name: &str) -> Option<usize> {
    let word = |c: char| c.is_alphanumeric() || c == '_';
    line.match_indices(name)
        .find(|&(at, _)| {
            let before = line.get(..at).and_then(|b| b.chars().next_back());
            let after = line.get(at + name.len()..).and_then(|a| a.chars().next());
            !before.is_some_and(word) && !after.is_some_and(word)
        })
        .map(|(at, _)| at)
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
    // A name that becomes `pub(crate)` stays visible in its own library; another package
    // reaches it only through a dependency.
    let narrows = spans
        .iter()
        .all(|span| span.text.as_deref() == Some("pub(crate)"));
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
    if span.text.is_none() && !changed.ends_with('\n') {
        // A name taken out of a `use` group.
        return hidden::identifiers(changed);
    }
    if span.text.is_none() {
        let mut names = hidden::defined(changed);
        // A `pub use` takes away the last name of its path.
        for line in changed.lines() {
            if let Some(path) = line.trim_start().strip_prefix("pub use ") {
                let path = path.split(';').next().unwrap_or_default();
                names.extend(path.rsplit("::").next().map(|name| name.trim().to_owned()));
            }
        }
        return names;
    }
    let rest = original.get(span.to..).unwrap_or_default();
    let line = rest.lines().next().unwrap_or_default();
    if changed == "pub use" {
        // A re-export that turns into a private import: its last name.
        let path = line.split(';').next().unwrap_or_default();
        return path
            .rsplit("::")
            .next()
            .map_or_else(Vec::new, |name| vec![name.trim().to_owned()]);
    }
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
fn overlapping(spans: &[Span], taken: &[(String, usize, usize, bool)]) -> bool {
    spans.iter().enumerate().any(|(index, span)| {
        let hits = |file: &str, from: usize, to: usize| {
            file == span.file && span.from < to && from < span.to
        };
        // Two deletions may overlap: `write` makes one of them.
        let deletes = span.text.is_none();
        taken
            .iter()
            .any(|(file, from, to, other)| hits(file, *from, *to) && !(deletes && *other))
            || spans.get(..index).into_iter().flatten().any(|other| {
                hits(&other.file, other.from, other.to) && !(deletes && other.text.is_none())
            })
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
    for (left, why) in [
        (&fixed.undone, "the fix broke the build"),
        (
            &fixed.unmatched,
            "the code is not in a shape korsai can edit, or another fix changes the same lines",
        ),
    ] {
        if left.is_empty() {
            continue;
        }
        let _ = writeln!(
            out,
            "korsai: left {} as they were: {why}",
            counted(left.len(), "fixable finding")
        );
        for diagnostic in left {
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
    use super::{delete_use, offset, whole_lines};

    /// `text` without what `delete_use` takes for `name`.
    fn without(text: &str, name: &str) -> String {
        let from = text.rfind(name).unwrap_or(0);
        let (start, end) = delete_use(text, from, from + name.len()).unwrap_or((0, 0));
        let mut kept = text.to_owned();
        kept.replace_range(start..end, "");
        kept
    }

    #[test]
    fn a_name_leaves_its_pub_use() {
        let single = "use a::X;\n\npub use b::c::D;\n\nfn e() {}\n";
        assert_eq!(without(single, "D"), "use a::X;\n\nfn e() {}\n");
        let group = "pub use b::{C, D, E};\n";
        assert_eq!(without(group, "C"), "pub use b::{D, E};\n");
        assert_eq!(without(group, "D"), "pub use b::{C, E};\n");
        assert_eq!(without(group, "E"), "pub use b::{C, D};\n");
        let lines = "pub use b::{\n    C,\n    D,\n};\n";
        assert_eq!(without(lines, "C"), "pub use b::{\n    D,\n};\n");
        assert_eq!(without("pub use b::{C};\n", "C"), "");
        assert_eq!(delete_use("pub use b::C as D;\n", 11, 12), None);
    }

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
