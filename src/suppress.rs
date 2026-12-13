//! Inline suppressions: a `korsai: allow(<rule>, ...) — <reason>` line comment
//! on the reported line or right above it, or an inner doc comment in the
//! file's header for the whole file. A suppression without a reason is ignored.

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::Path;

use crate::diagnostic::{Diagnostic, Lint};

const MARK: &str = "korsai:";

struct Directive {
    line: u32,
    file_level: bool,
    rules: Vec<String>,
    reason: bool,
}

#[derive(Default)]
struct Source {
    lines: Vec<String>,
    directives: Vec<Directive>,
}

impl Source {
    fn read(path: &Path) -> Source {
        let Ok(text) = fs::read_to_string(path) else {
            return Source::default();
        };
        let lines: Vec<String> = text.lines().map(str::to_owned).collect();
        let mut header = true;
        let mut directives = Vec::new();
        for (index, text) in lines.iter().enumerate() {
            let trimmed = text.trim_start();
            header = header
                && (trimmed.is_empty()
                    || ["//", "/*", "*", "#!["]
                        .iter()
                        .any(|p| trimmed.starts_with(p)));
            if let Some((rules, reason, inner)) = parse(text) {
                directives.push(Directive {
                    line: u32::try_from(index + 1).unwrap_or(u32::MAX),
                    file_level: inner && header,
                    rules,
                    reason,
                });
            }
        }
        Source { lines, directives }
    }

    /// Directives that cover `line`: file-level ones, one on the line itself
    /// and those in the comment and attribute block right above it.
    fn covering(&self, line: u32) -> impl Iterator<Item = usize> + '_ {
        let mut above = line.saturating_sub(1);
        while above > 0
            && self.lines.get(above as usize - 1).is_some_and(|text| {
                let text = text.trim_start();
                text.starts_with("//") || text.starts_with("#[")
            })
        {
            above -= 1;
        }
        self.directives
            .iter()
            .enumerate()
            .filter(move |(_, directive)| {
                directive.file_level
                    || directive.line == line
                    || (above < directive.line && directive.line < line)
            })
            .map(|(index, _)| index)
    }
}

/// Reads a suppression comment: its rule names, whether it gives a reason, and
/// whether it is an inner doc comment.
fn parse(text: &str) -> Option<(Vec<String>, bool, bool)> {
    let at = text.find(MARK)?;
    let before = text[..at].trim_end();
    let (opener, inner) = ["//!", "///", "//"].into_iter().find_map(|opener| {
        before
            .strip_suffix(opener)
            .map(|rest| (rest, opener == "//!"))
    })?;
    let quotes = opener.matches('"').count() - opener.matches("\\\"").count();
    if (!opener.is_empty() && !opener.ends_with(char::is_whitespace)) || quotes % 2 == 1 {
        return None;
    }
    let after = text[at + MARK.len()..].trim_start().strip_prefix("allow")?;
    let after = after.trim_start().strip_prefix('(')?;
    let close = after.find(')')?;
    let rules: Vec<String> = after[..close]
        .split(',')
        .map(str::trim)
        .filter(|name| !name.is_empty())
        .map(str::to_owned)
        .collect();
    let is_name = |name: &String| {
        name.chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
    };
    if rules.is_empty() || !rules.iter().all(is_name) {
        return None;
    }
    let rest = after[close + 1..].trim();
    let reason = ["—", "–", "--", ":", "-"]
        .into_iter()
        .find_map(|separator| rest.strip_prefix(separator))
        .unwrap_or(rest);
    Some((rules, !reason.trim().is_empty(), inner))
}

pub struct Outcome {
    pub kept: Vec<Diagnostic>,
    pub suppressed: usize,
    pub notes: Vec<String>,
}

/// Drops the diagnostics that a suppression with a reason covers, notes the
/// ones whose suppression lacks a reason, and notes suppressions in `files`
/// that cover no finding of a selected rule.
pub fn apply(
    workspace: &Path,
    files: &BTreeSet<String>,
    selected: &BTreeSet<Lint>,
    diagnostics: Vec<Diagnostic>,
) -> Outcome {
    let mut sources: BTreeMap<String, Source> = BTreeMap::new();
    let mut matched: BTreeSet<(String, usize, &'static str)> = BTreeSet::new();
    let mut kept = Vec::new();
    let mut suppressed = 0;
    for mut diagnostic in diagnostics {
        let Some(location) = diagnostic.location.clone() else {
            kept.push(diagnostic);
            continue;
        };
        let source = sources
            .entry(location.file.clone())
            .or_insert_with(|| Source::read(&workspace.join(&location.file)));
        let name = diagnostic.lint.name();
        let mut allowed = false;
        for index in source.covering(location.line) {
            let directive = &source.directives[index];
            if !directive.rules.iter().any(|rule| rule == name) {
                continue;
            }
            matched.insert((location.file.clone(), index, name));
            if directive.reason {
                allowed = true;
            } else {
                diagnostic.notes.push(format!(
                    "`korsai: allow({name})` at {}:{} is ignored because it gives no reason; write `// korsai: allow({name}) — <reason>`",
                    location.file, directive.line
                ));
            }
        }
        if allowed {
            suppressed += 1;
        } else {
            kept.push(diagnostic);
        }
    }
    let mut notes = Vec::new();
    for file in files {
        let source = sources
            .entry(file.clone())
            .or_insert_with(|| Source::read(&workspace.join(file)));
        for (index, directive) in source.directives.iter().enumerate() {
            for rule in &directive.rules {
                match Lint::parse(rule) {
                    None => notes.push(format!(
                        "{file}:{}: unknown rule `{rule}` in `korsai: allow`",
                        directive.line
                    )),
                    Some(lint)
                        if selected.contains(&lint)
                            && !matched.contains(&(file.clone(), index, lint.name())) =>
                    {
                        notes.push(format!(
                            "{file}:{}: unused suppression `korsai: allow({rule})`",
                            directive.line
                        ));
                    }
                    Some(_) => {}
                }
            }
        }
    }
    Outcome {
        kept,
        suppressed,
        notes,
    }
}
