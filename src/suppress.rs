//! Inline suppressions, the same as tsuka's and kotachi's:
//! `// korsai-ignore[<rule>, ...]: <reason>` covers the next line of code, or its own line
//! when it follows code, and `// korsai-ignore-file[<rule>]: <reason>` covers the whole file.
//! The older `// korsai: allow(<rule>) — <reason>` and, in a file's header,
//! `//! korsai: allow(<rule>) — <reason>` still work, with a note naming the new form.
//! A comment without a rule, with an unknown rule or without a reason is ignored with a note.

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::Path;
use std::sync::atomic::{AtomicUsize, Ordering};

use crate::diagnostic::{Diagnostic, Lint, Location, Note};

const MARKER: &str = "korsai-ignore";
const LEGACY_MARKER: &str = "korsai:";

#[derive(Clone, Copy, PartialEq, Eq)]
enum Form {
    Ignore,
    IgnoreFile,
    /// `korsai: allow(..)`, covering the whole file when it is an inner doc comment in the
    /// file's header.
    LegacyAllow {
        file_wide: bool,
    },
}

struct Directive {
    /// Where the comment starts.
    at: Location,
    form: Form,
    rules: Vec<String>,
    /// Why the comment is ignored, or `None` when it is valid.
    problem: Option<String>,
    /// The lines it covers, first and last; ignored for file-wide forms.
    lines: (u32, u32),
}

impl Directive {
    fn file_wide(&self) -> bool {
        matches!(
            self.form,
            Form::IgnoreFile | Form::LegacyAllow { file_wide: true }
        )
    }

    fn covers(&self, line: u32) -> bool {
        let (first, last) = self.lines;
        self.file_wide() || (first..=last).contains(&line)
    }

    /// The comment as the notes name it: `korsai-ignore[a, b]` or `korsai: allow(a, b)`.
    fn label(&self) -> String {
        label_of(self.form, &self.rules)
    }

    /// The note that points an old `korsai: allow` comment to the new form.
    fn legacy_note(&self) -> Option<String> {
        let Form::LegacyAllow { file_wide } = self.form else {
            return None;
        };
        let marker = if file_wide {
            "korsai-ignore-file"
        } else {
            MARKER
        };
        Some(format!(
            "{} is the old form; write `// {marker}[{}]: <reason>`",
            self.label(),
            self.rules.join(", ")
        ))
    }
}

fn label_of(form: Form, rules: &[String]) -> String {
    let rules = rules.join(", ");
    match form {
        Form::Ignore => format!("{MARKER}[{rules}]"),
        Form::IgnoreFile => format!("{MARKER}-file[{rules}]"),
        Form::LegacyAllow { .. } => format!("`{LEGACY_MARKER} allow({rules})`"),
    }
}

fn compute_problem(form: Form, rules: &[String], has_reason: bool) -> Option<String> {
    let unknown: Vec<String> = rules
        .iter()
        .filter(|name| Lint::parse(name).is_none())
        .map(|name| format!("`{name}`"))
        .collect();
    if rules.is_empty() {
        let marker = if form == Form::IgnoreFile {
            "korsai-ignore-file"
        } else {
            MARKER
        };
        Some(format!(
            "{marker} names no rule and is ignored; write `{marker}[<rule>]: <reason>`"
        ))
    } else if !unknown.is_empty() {
        let noun = if unknown.len() == 1 { "rule" } else { "rules" };
        Some(format!(
            "{} names unknown {noun} {} and is ignored",
            label_of(form, rules),
            unknown.join(", ")
        ))
    } else if !has_reason {
        Some(format!(
            "{} has no reason and is ignored; write `: <reason>` after it",
            label_of(form, rules)
        ))
    } else {
        None
    }
}

/// The suppression comments of `file`, in source order.
fn directives(file: &str, text: &str) -> Vec<Directive> {
    if !text.contains(MARKER) && !text.contains(LEGACY_MARKER) {
        return Vec::new();
    }
    let lines: Vec<&str> = text.lines().collect();
    let mut in_header = true;
    let mut found = Vec::new();
    for (index, text) in lines.iter().enumerate() {
        let trimmed = text.trim_start();
        in_header = in_header
            && (trimmed.is_empty()
                || ["//", "/*", "*", "#!["]
                    .iter()
                    .any(|p| trimmed.starts_with(p)));
        let Some(comment) = comment(text) else {
            continue;
        };
        let line = u32::try_from(index + 1).unwrap_or(u32::MAX);
        let Some((form, rules, has_reason)) = parse(comment.body, comment.inner && in_header)
        else {
            continue;
        };
        let problem = compute_problem(form, &rules, has_reason);
        found.push(Directive {
            at: Location::at(file.to_owned(), line, comment.column),
            form,
            rules,
            problem,
            lines: covered_lines(&lines, comment.after_code, line),
        });
    }
    found
}

struct Comment<'a> {
    /// The text after `//`, `///` or `//!`.
    body: &'a str,
    /// 1-based character column of the comment.
    column: u32,
    /// `//!`, which can stand for the whole file.
    inner: bool,
    after_code: bool,
}

/// The line comment on `line` that starts with a suppression marker. A marker inside a string
/// literal or later in a comment's text is not one.
fn comment(line: &str) -> Option<Comment<'_>> {
    let at = [MARKER, LEGACY_MARKER]
        .into_iter()
        .filter_map(|marker| line.find(marker))
        .min()?;
    let (before, body) = line.split_at_checked(at)?;
    let before = before.trim_end();
    let (code, opener) = ["//!", "///", "//"]
        .into_iter()
        .find_map(|opener| before.strip_suffix(opener).map(|code| (code, opener)))?;
    let quotes = code.matches('"').count() - code.matches("\\\"").count();
    if (!code.is_empty() && !code.ends_with(char::is_whitespace)) || quotes % 2 == 1 {
        return None;
    }
    Some(Comment {
        body,
        column: u32::try_from(code.chars().count() + 1).unwrap_or(u32::MAX),
        inner: opener == "//!",
        after_code: !code.trim().is_empty(),
    })
}

/// Reads `korsai-ignore[a, b]: reason`, `korsai-ignore-file[a]: reason` or the legacy
/// `korsai: allow(a, b) — reason`: the form, the rules named and whether a reason follows.
fn parse(body: &str, header_inner: bool) -> Option<(Form, Vec<String>, bool)> {
    // A placeholder such as `<rule>`, in docs or a usage text, is no rule name.
    let names = |list: &str| -> Option<Vec<String>> {
        list.split(',')
            .map(str::trim)
            .filter(|name| !name.is_empty())
            .map(|name| {
                name.chars()
                    .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
                    .then(|| name.to_owned())
            })
            .collect()
    };
    if let Some(rest) = body.strip_prefix(MARKER) {
        let (form, rest) = match rest.strip_prefix("-file") {
            Some(rest) => (Form::IgnoreFile, rest),
            None => (Form::Ignore, rest),
        };
        let (rules, rest) = match rest.strip_prefix('[').and_then(|rest| rest.split_once(']')) {
            Some((list, rest)) => (names(list)?, rest),
            None => (Vec::new(), rest),
        };
        let reason = rest.trim_start().strip_prefix(':').unwrap_or(rest).trim();
        return Some((form, rules, !reason.is_empty()));
    }
    let rest = body.strip_prefix(LEGACY_MARKER)?.trim_start();
    let (list, rest) = rest
        .strip_prefix("allow")?
        .trim_start()
        .strip_prefix('(')?
        .split_once(')')?;
    let rules = names(list).filter(|rules| !rules.is_empty())?;
    let rest = rest.trim();
    let reason = ["—", "–", "--", ":", "-"]
        .into_iter()
        .find_map(|separator| rest.strip_prefix(separator))
        .unwrap_or(rest);
    let form = Form::LegacyAllow {
        file_wide: header_inner,
    };
    Some((form, rules, !reason.trim().is_empty()))
}

/// The comment's own line when code comes before it on that line. Otherwise the next line of
/// code, through the attribute lines that start there to the item below them.
fn covered_lines(lines: &[&str], after_code: bool, line: u32) -> (u32, u32) {
    if after_code {
        return (line, line);
    }
    let blank_or_comment = |text: &str| {
        let text = text.trim_start();
        text.is_empty() || text.starts_with("//") || text.starts_with("/*") || text.starts_with('*')
    };
    let below = usize::try_from(line).unwrap_or(usize::MAX);
    let Some(first) = (below..lines.len())
        .find(|&index| lines.get(index).is_some_and(|text| !blank_or_comment(text)))
    else {
        return (line, line);
    };
    // Attributes may span lines (`#[derive(\n  Debug,\n)]`): track their brackets.
    let mut last = first;
    let mut depth = 0i32;
    for (index, text) in lines.iter().enumerate().skip(first) {
        last = index;
        let trimmed = text.trim_start();
        if depth == 0 && !trimmed.starts_with("#[") && !blank_or_comment(text) {
            break;
        }
        depth += i32::try_from(trimmed.matches('[').count()).unwrap_or(0);
        depth -= i32::try_from(trimmed.matches(']').count()).unwrap_or(0);
    }
    let number = |index: usize| u32::try_from(index + 1).unwrap_or(u32::MAX);
    (number(first), number(last))
}

pub struct Outcome {
    pub kept: Vec<Diagnostic>,
    pub suppressed: usize,
    pub notes: Vec<Note>,
}

/// Drops the diagnostics that a valid suppression covers. Notes the comments that are
/// ignored, the old `korsai: allow` form, and the comments in `files` that silence nothing
/// while one of their rules runs.
pub fn apply(
    workspace: &Path,
    files: &BTreeSet<String>,
    selected: &BTreeSet<Lint>,
    diagnostics: Vec<Diagnostic>,
) -> Outcome {
    let mut to_read: BTreeSet<&str> = files.iter().map(String::as_str).collect();
    for diagnostic in &diagnostics {
        if let Some(location) = &diagnostic.location {
            to_read.insert(location.file.as_str());
        }
    }
    let paths: Vec<&str> = to_read.into_iter().collect();
    let mut sources = load_sources(workspace, &paths);
    let mut kept = Vec::new();
    let mut suppressed = 0;
    for diagnostic in diagnostics {
        let Some(location) = &diagnostic.location else {
            kept.push(diagnostic);
            continue;
        };
        let covering = sources.get_mut(&location.file).and_then(|source| {
            source.iter_mut().find(|(directive, _)| {
                directive.problem.is_none()
                    && directive.covers(location.line)
                    && directive
                        .rules
                        .iter()
                        .any(|rule| rule == diagnostic.lint.name())
            })
        });
        match covering {
            Some((_, used)) => {
                *used = true;
                suppressed += 1;
            }
            None => kept.push(diagnostic),
        }
    }

    let mut notes = Vec::new();
    for file in files {
        let Some(source) = sources.get(file) else {
            continue;
        };
        for (directive, used) in source {
            let mut note = |message: String| {
                notes.push(Note {
                    location: directive.at.clone(),
                    message,
                });
            };
            if let Some(message) = directive.legacy_note() {
                note(message);
            }
            if let Some(problem) = &directive.problem {
                note(problem.clone());
            } else if !used
                && directive
                    .rules
                    .iter()
                    .filter_map(|name| Lint::parse(name))
                    .any(|lint| selected.contains(&lint))
            {
                note(format!(
                    "unused {}: nothing here is reported any more; remove it",
                    directive.label()
                ));
            }
        }
    }
    notes.sort();
    Outcome {
        kept,
        suppressed,
        notes,
    }
}

fn read_file_directives(workspace: &Path, file: &str) -> Vec<(Directive, bool)> {
    // A file that cannot be read has no suppressions; its findings stay.
    let Ok(text) = fs::read_to_string(workspace.join(file)) else {
        return Vec::new();
    };
    directives(file, &text)
        .into_iter()
        .map(|directive| (directive, false))
        .collect()
}

type FileDirectives = (String, Vec<(Directive, bool)>);

fn load_sources(workspace: &Path, paths: &[&str]) -> BTreeMap<String, Vec<(Directive, bool)>> {
    let workers = crate::worker_count(paths.len());
    if workers <= 1 {
        let mut sources = BTreeMap::new();
        for &file in paths {
            let found = read_file_directives(workspace, file);
            if !found.is_empty() {
                sources.insert(file.to_owned(), found);
            }
        }
        return sources;
    }
    let next = AtomicUsize::new(0);
    let mut buckets: Vec<Vec<FileDirectives>> = (0..workers).map(|_| Vec::new()).collect();
    std::thread::scope(|scope| {
        let mut iter = buckets.iter_mut();
        let first = iter.next();
        for bucket in iter {
            let next = &next;
            scope.spawn(move || load_worker(next, workspace, paths, bucket));
        }
        if let Some(bucket) = first {
            load_worker(&next, workspace, paths, bucket);
        }
    });
    let mut sources = BTreeMap::new();
    for bucket in buckets {
        for (file, found) in bucket {
            sources.insert(file, found);
        }
    }
    sources
}

fn load_worker(
    next: &AtomicUsize,
    workspace: &Path,
    paths: &[&str],
    out: &mut Vec<FileDirectives>,
) {
    loop {
        let index = next.fetch_add(1, Ordering::Relaxed);
        let Some(&file) = paths.get(index) else {
            break;
        };
        let found = read_file_directives(workspace, file);
        if !found.is_empty() {
            out.push((file.to_owned(), found));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_rules_form_and_reason() {
        let (form, rules, reason) = parse(
            "korsai-ignore[pass-through-layer, tangle]: the API is frozen",
            false,
        )
        .unwrap();
        assert!(form == Form::Ignore);
        assert_eq!(rules, ["pass-through-layer", "tangle"]);
        assert!(reason);

        let (form, rules, reason) = parse("korsai-ignore-file[module-cycle]", false).unwrap();
        assert!(form == Form::IgnoreFile);
        assert_eq!(rules, ["module-cycle"]);
        assert!(!reason);

        let (_, rules, reason) = parse("korsai-ignore: why", false).unwrap();
        assert_eq!(rules, Vec::<String>::new());
        assert!(reason);

        let (form, rules, reason) =
            parse("korsai: allow(silent-error) — best effort", true).unwrap();
        assert!(form == Form::LegacyAllow { file_wide: true });
        assert_eq!(rules, ["silent-error"]);
        assert!(reason);

        assert!(parse("korsai-ignore[<rule>]: <reason>", false).is_none());
        assert!(comment("see korsai-ignore in the README").is_none());
        assert!(comment(r#"let s = "// korsai-ignore[x]: y";"#).is_none());
        let trailing = comment("let x = f(); // korsai-ignore[silent-error]: y").unwrap();
        assert!(trailing.after_code);
        assert_eq!(trailing.column, 14);
    }

    #[test]
    fn covers_the_next_code_line_through_attributes() {
        let lines = [
            "// korsai-ignore[x]: y",
            "",
            "// more words",
            "#[derive(",
            "    Debug,",
            ")]",
            "#[allow(dead_code)]",
            "struct A;",
            "fn b() {}",
        ];
        assert_eq!(covered_lines(&lines, false, 1), (4, 8));
        assert_eq!(covered_lines(&lines, true, 1), (1, 1));
        assert_eq!(covered_lines(&lines, false, 9), (9, 9));
    }
}
