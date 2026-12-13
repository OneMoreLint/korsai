//! Inline suppressions: a `korsai: allow(<rule>, ...) — <reason>` line comment
//! on the reported line or right above it, or an inner doc comment in the
//! file's header for the whole file. A suppression without a reason is ignored.

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::Path;

use crate::diagnostic::{Diagnostic, Lint, Location, Note};

const MARK: &str = "korsai:";

struct Directive {
    line: u32,
    /// 1-based character column of the comment.
    column: u32,
    file_level: bool,
    rules: Vec<String>,
    has_reason: bool,
}

#[derive(Default)]
struct Source {
    lines: Vec<String>,
    directives: Vec<Directive>,
    matched: BTreeSet<(usize, Lint)>,
}

impl Source {
    fn read(path: &Path) -> Source {
        let Ok(text) = fs::read_to_string(path) else {
            return Source::default();
        };
        let lines: Vec<String> = text.lines().map(str::to_owned).collect();
        let mut in_header = true;
        let mut directives = Vec::new();
        for (index, text) in lines.iter().enumerate() {
            let trimmed = text.trim_start();
            in_header = in_header
                && (trimmed.is_empty()
                    || ["//", "/*", "*", "#!["]
                        .iter()
                        .any(|p| trimmed.starts_with(p)));
            let line = u32::try_from(index + 1).unwrap_or(u32::MAX);
            if let Some(directive) = parse_directive(text, line, in_header) {
                directives.push(directive);
            }
        }
        Source {
            lines,
            directives,
            matched: BTreeSet::new(),
        }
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

/// Reads a suppression comment at `line`.
fn parse_directive(text: &str, line: u32, in_header: bool) -> Option<Directive> {
    let at = text.find(MARK)?;
    let before = text[..at].trim_end();
    let (code, is_inner) = ["//!", "///", "//"].into_iter().find_map(|opener| {
        before
            .strip_suffix(opener)
            .map(|rest| (rest, opener == "//!"))
    })?;
    let quotes = code.matches('"').count() - code.matches("\\\"").count();
    if (!code.is_empty() && !code.ends_with(char::is_whitespace)) || quotes % 2 == 1 {
        return None;
    }
    let after = text[at + MARK.len()..].trim_start().strip_prefix("allow")?;
    let after = after.trim_start().strip_prefix('(')?;
    let close = after.find(')')?;
    let is_rule_name = |name: &str| {
        !name.is_empty()
            && name
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
    };
    let mut rules = Vec::new();
    for name in after[..close]
        .split(',')
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        if !is_rule_name(name) {
            return None;
        }
        rules.push(name.to_owned());
    }
    if rules.is_empty() {
        return None;
    }
    let rest = after[close + 1..].trim();
    let reason = ["—", "–", "--", ":", "-"]
        .into_iter()
        .find_map(|separator| rest.strip_prefix(separator))
        .unwrap_or(rest);
    Some(Directive {
        line,
        column: u32::try_from(code.chars().count() + 1).unwrap_or(u32::MAX),
        file_level: is_inner && in_header,
        rules,
        has_reason: !reason.trim().is_empty(),
    })
}

pub struct Outcome {
    pub kept: Vec<Diagnostic>,
    pub suppressed: usize,
    pub notes: Vec<Note>,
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
    let mut kept = Vec::new();
    let mut suppressed = 0;
    for mut diagnostic in diagnostics {
        let Some(location) = &diagnostic.location else {
            kept.push(diagnostic);
            continue;
        };
        let source = sources
            .entry(location.file.clone())
            .or_insert_with(|| Source::read(&workspace.join(&location.file)));
        let lint = diagnostic.lint;
        let name = lint.name();
        let mut allowed = false;
        let mut matching: Vec<(usize, bool, u32)> = Vec::new();
        for index in source.covering(location.line) {
            let directive = &source.directives[index];
            if directive.rules.iter().any(|rule| rule == name) {
                matching.push((index, directive.has_reason, directive.line));
            }
        }
        for (index, has_reason, directive_line) in matching {
            source.matched.insert((index, lint));
            if has_reason {
                allowed = true;
            } else {
                diagnostic.evidence.push(format!(
                    "`korsai: allow({name})` at {}:{directive_line} is ignored because it gives no reason; write `// korsai: allow({name}) — <reason>`",
                    location.file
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
                let location = Location {
                    file: file.clone(),
                    line: directive.line,
                    column: directive.column,
                };
                match Lint::parse(rule) {
                    None => notes.push(Note {
                        location,
                        message: format!("unknown rule `{rule}` in `korsai: allow`"),
                    }),
                    Some(lint)
                        if selected.contains(&lint) && !source.matched.contains(&(index, lint)) =>
                    {
                        notes.push(Note {
                            location,
                            message: format!("unused suppression `korsai: allow({rule})`"),
                        });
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
