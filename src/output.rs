use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write;
use std::fs;
use std::path::Path;

use serde::Serialize;
use serde_json::{Value, json};

use crate::Report;
use crate::baseline::fingerprint;
use crate::diagnostic::{Diagnostic, Location};
use crate::lints::counted;
use crate::rules::RULES;

/// Version of the JSON output's shape; bumped when a field changes meaning or goes away.
const SCHEMA_VERSION: u32 = 2;
const VERSION: &str = env!("CARGO_PKG_VERSION");
const MAX_SNIPPET_WIDTH: usize = 120;
const TAB_WIDTH: usize = 4;

/// Findings sorted by file, line and column, each with its source line and a caret under
/// what it is about; findings without a location come last. Then the notes and a summary.
/// `color` adds tsuka's ANSI colors; without it the text has no escape codes.
pub fn text(report: &Report, color: bool) -> String {
    let palette = Palette::new(color);
    let Palette {
        bold,
        bold_red,
        bold_yellow,
        bold_cyan,
        bold_green,
        yellow,
        reset,
    } = palette;
    let mut sources = Sources::new(&report.root);
    let mut diagnostics: Vec<&Diagnostic> = report.diagnostics.iter().collect();
    diagnostics.sort_by_key(|&d| {
        (
            d.location.is_none(),
            &d.location,
            d.lint,
            &d.key,
            &d.message,
        )
    });
    let mut out = String::new();
    for diagnostic in diagnostics {
        let rule = diagnostic.lint.rule();
        let gutter = diagnostic
            .location
            .as_ref()
            .map_or(2, |at| at.line.to_string().len().max(2));
        let pad = " ".repeat(gutter);
        let severity = rule.profile.severity();
        let paint = if severity == "error" {
            bold_red
        } else {
            bold_yellow
        };
        let _ = writeln!(
            out,
            "{paint}{severity}[{}]{reset}{bold}: {}{reset}",
            rule.name, diagnostic.message
        );
        if let Some(at) = &diagnostic.location {
            let _ = writeln!(
                out,
                "{pad}{bold_cyan}-->{reset} {}:{}:{}",
                at.file, at.line, at.column
            );
            if let Some(snippet) = sources.snippet(at) {
                let (indent, carets) = (" ".repeat(snippet.offset), "^".repeat(snippet.width));
                let _ = writeln!(out, "{pad} {bold_cyan}|{reset}");
                let _ = writeln!(
                    out,
                    "{bold_cyan}{:>gutter$} |{reset} {}",
                    at.line, snippet.line
                );
                let _ = writeln!(
                    out,
                    "{pad} {bold_cyan}|{reset} {indent}{paint}{carets}{reset}"
                );
            }
        }
        for evidence in &diagnostic.evidence {
            let _ = writeln!(out, "{pad} {bold_cyan}= evidence:{reset} {evidence}");
        }
        let _ = writeln!(
            out,
            "{pad} {bold_cyan}={reset} {bold_green}fix:{reset} {}",
            diagnostic.fix
        );
        let _ = writeln!(
            out,
            "{pad} {bold_cyan}={reset} {yellow}legit if:{reset} {}",
            diagnostic.legit_if
        );
        out.push('\n');
    }
    for note in &report.notes {
        let at = &note.location;
        let _ = writeln!(out, "{bold_cyan}note{reset}: {}", note.message);
        let _ = writeln!(
            out,
            "  {bold_cyan}-->{reset} {}:{}:{}",
            at.file, at.line, at.column
        );
    }
    if !report.notes.is_empty() {
        out.push('\n');
    }
    let _ = writeln!(out, "{}", summary(report, &palette));
    if let Some(hint) = fix_hint(report) {
        let _ = writeln!(out, "{hint}");
    }
    out
}

/// tsuka's colors, or empty strings for plain text.
struct Palette {
    bold: &'static str,
    bold_red: &'static str,
    bold_yellow: &'static str,
    bold_cyan: &'static str,
    bold_green: &'static str,
    yellow: &'static str,
    reset: &'static str,
}

impl Palette {
    fn new(color: bool) -> Palette {
        let on = |code: &'static str| if color { code } else { "" };
        Palette {
            bold: on("\x1b[1m"),
            bold_red: on("\x1b[1;31m"),
            bold_yellow: on("\x1b[1;33m"),
            bold_cyan: on("\x1b[1;36m"),
            bold_green: on("\x1b[1;32m"),
            yellow: on("\x1b[33m"),
            reset: on("\x1b[0m"),
        }
    }
}

/// How many findings `korsai fix` can take, when any.
fn fix_hint(report: &Report) -> Option<String> {
    let fixable = report
        .diagnostics
        .iter()
        .filter(|diagnostic| !diagnostic.edits.is_empty())
        .count();
    let count = if fixable == report.diagnostics.len() {
        "all".to_owned()
    } else {
        fixable.to_string()
    };
    (fixable > 0).then(|| format!("korsai: `korsai fix` can fix {count} of them by itself"))
}

/// "2 findings in 1 file (1 suppressed, 3 baselined)", or "korsai: no findings"; the count
/// in bold red and the rest in bold, as tsuka prints it.
fn summary(report: &Report, palette: &Palette) -> String {
    let Palette {
        bold,
        bold_red,
        reset,
        ..
    } = *palette;
    let hidden: Vec<String> = [
        (report.suppressed, "suppressed"),
        (report.baselined, "baselined"),
    ]
    .into_iter()
    .filter(|&(count, _)| count > 0)
    .map(|(count, what)| format!("{count} {what}"))
    .collect();
    let hidden = if hidden.is_empty() {
        String::new()
    } else {
        format!(" ({})", hidden.join(", "))
    };
    let count = report.diagnostics.len();
    if count == 0 {
        return format!("{bold}korsai: no findings{hidden}{reset}");
    }
    let files = report
        .diagnostics
        .iter()
        .filter_map(|diagnostic| diagnostic.location.as_ref())
        .map(|at| &at.file)
        .collect::<BTreeSet<_>>()
        .len();
    let findings = counted(count, "finding");
    if files == 0 {
        format!("{bold_red}{findings}{reset}{bold}{hidden}{reset}")
    } else {
        format!(
            "{bold_red}{findings}{reset}{bold} in {}{hidden}{reset}",
            counted(files, "file")
        )
    }
}

#[derive(Serialize)]
struct Json<'a> {
    schema_version: u32,
    tool: Tool,
    count: usize,
    suppressed: usize,
    baselined: usize,
    findings: Vec<JsonFinding<'a>>,
    notes: Vec<JsonNote<'a>>,
}

#[derive(Serialize)]
struct Tool {
    name: &'static str,
    version: &'static str,
}

#[derive(Serialize)]
struct JsonFinding<'a> {
    rule: &'static str,
    severity: &'static str,
    profile: &'static str,
    category: &'static str,
    fingerprint: String,
    message: &'a str,
    location: Option<JsonLocation<'a>>,
    evidence: &'a [String],
    fix: &'a str,
    legit_if: &'a str,
    suppress: String,
    docs_url: String,
}

#[derive(Serialize)]
struct JsonNote<'a> {
    message: &'a str,
    location: JsonLocation<'a>,
}

#[derive(Serialize)]
struct JsonLocation<'a> {
    file: &'a str,
    line: u32,
    column: u32,
    end_line: u32,
    end_column: u32,
}

/// Findings in rule order, then by key, as the rules report them.
pub fn json(report: &Report) -> String {
    let mut sources = Sources::new(&report.root);
    let findings = report
        .diagnostics
        .iter()
        .map(|diagnostic| {
            let rule = diagnostic.lint.rule();
            JsonFinding {
                rule: rule.name,
                severity: rule.profile.severity(),
                profile: rule.profile.name(),
                category: rule.category,
                fingerprint: fingerprint(diagnostic),
                message: &diagnostic.message,
                location: diagnostic.location.as_ref().map(|at| sources.location(at)),
                evidence: &diagnostic.evidence,
                fix: &diagnostic.fix,
                legit_if: &diagnostic.legit_if,
                suppress: rule.suppression(),
                docs_url: rule.docs(),
            }
        })
        .collect();
    let notes = report
        .notes
        .iter()
        .map(|note| JsonNote {
            message: &note.message,
            location: sources.location(&note.location),
        })
        .collect();
    let report = Json {
        schema_version: SCHEMA_VERSION,
        tool: Tool {
            name: "korsai",
            version: VERSION,
        },
        count: report.diagnostics.len(),
        suppressed: report.suppressed,
        baselined: report.baselined,
        findings,
        notes,
    };
    // korsai-ignore[silent-error]: plain structs of strings and numbers always serialize
    let mut text = serde_json::to_string_pretty(&report).unwrap_or_default();
    text.push('\n');
    text
}

/// SARIF 2.1.0 for GitHub code scanning. Findings without a location point at
/// the workspace `Cargo.toml`, since code scanning needs a location.
pub fn sarif(report: &Report) -> String {
    let mut sources = Sources::new(&report.root);
    let rules: Vec<Value> = RULES
        .iter()
        .map(|rule| {
            let level = rule.profile.severity();
            json!({
                "id": rule.name,
                "name": rule.name,
                "shortDescription": { "text": rule.summary },
                "fullDescription": { "text": rule.summary },
                "help": { "text": format!("{}. Suppress with `{}`.", capitalized(rule.help), rule.suppression()) },
                "helpUri": rule.docs(),
                "defaultConfiguration": { "level": level },
                "properties": { "tags": [rule.category, rule.profile.name()] },
            })
        })
        .collect();
    let results: Vec<Value> = report
        .diagnostics
        .iter()
        .map(|diagnostic| {
            let rule = diagnostic.lint.rule();
            let fallback = Location::file_start("Cargo.toml".to_owned());
            let at = diagnostic.location.as_ref().unwrap_or(&fallback);
            let (end_line, end_column) = sources.end(at);
            let mut text = diagnostic.message.clone();
            for evidence in &diagnostic.evidence {
                let _ = write!(text, "\nevidence: {evidence}");
            }
            let _ = write!(
                text,
                "\nfix: {}\nlegit if: {}",
                diagnostic.fix, diagnostic.legit_if
            );
            json!({
                "ruleId": rule.name,
                "ruleIndex": diagnostic.lint as usize,
                "level": rule.profile.severity(),
                "message": { "text": text },
                "locations": [{
                    "physicalLocation": {
                        "artifactLocation": { "uri": at.file, "uriBaseId": "%SRCROOT%" },
                        "region": {
                            "startLine": at.line,
                            "startColumn": at.column,
                            "endLine": end_line,
                            "endColumn": end_column,
                        },
                    },
                }],
                "partialFingerprints": { "korsai/v1": fingerprint(diagnostic) },
            })
        })
        .collect();
    let value = json!({
        "$schema": "https://json.schemastore.org/sarif-2.1.0.json",
        "version": "2.1.0",
        "runs": [{
            "tool": {
                "driver": {
                    "name": "korsai",
                    "version": VERSION,
                    "semanticVersion": VERSION,
                    "informationUri": "https://github.com/PfauLabs/korsai",
                    "rules": rules,
                },
            },
            "results": results,
            "columnKind": "unicodeCodePoints",
        }],
    });
    format!("{value:#}\n")
}

fn capitalized(text: &str) -> String {
    let mut chars = text.chars();
    chars.next().map_or_else(String::new, |first| {
        first.to_uppercase().chain(chars).collect()
    })
}

struct CachedFile {
    text: String,
    lines: Vec<(usize, usize)>,
}

impl CachedFile {
    fn new(text: String) -> Self {
        let mut lines = Vec::new();
        let mut offset = 0usize;
        for segment in text.split_inclusive('\n') {
            let content = segment
                .strip_suffix('\n')
                .map_or(segment, |line| line.strip_suffix('\r').unwrap_or(line));
            lines.push((offset, offset + content.len()));
            offset += segment.len();
        }
        CachedFile { text, lines }
    }

    fn line(&self, line_number: u32) -> Option<&str> {
        let index = usize::try_from(line_number.checked_sub(1)?).ok()?;
        let &(start, end) = self.lines.get(index)?;
        self.text.get(start..end)
    }
}

/// The reported files' text, read once each. A file that cannot be read gives no snippet,
/// and its locations end one character after they start.
struct Sources<'a> {
    root: &'a Path,
    files: BTreeMap<String, Option<CachedFile>>,
}

impl<'a> Sources<'a> {
    fn new(root: &'a Path) -> Self {
        Sources {
            root,
            files: BTreeMap::new(),
        }
    }

    fn line(&mut self, at: &Location) -> Option<&str> {
        if !self.files.contains_key(&at.file) {
            // A file that cannot be read gives no snippet.
            let loaded = fs::read_to_string(self.root.join(&at.file))
                .ok()
                .map(CachedFile::new);
            self.files.insert(at.file.clone(), loaded);
        }
        self.files.get(&at.file)?.as_ref()?.line(at.line)
    }

    /// Where the code at `at` ends: as the driver measured it, or else the column after the
    /// token there, on the same line.
    fn end(&mut self, at: &Location) -> (u32, u32) {
        if let Some(end) = at.end {
            return end;
        }
        end_for_line(at, self.line(at))
    }

    fn location<'l>(&mut self, at: &'l Location) -> JsonLocation<'l> {
        let (end_line, end_column) = self.end(at);
        JsonLocation {
            file: &at.file,
            line: at.line,
            column: at.column,
            end_line,
            end_column,
        }
    }

    /// The line at `at`, underlined to the end of the code or, when that is on a later line,
    /// to the end of this one.
    fn snippet(&mut self, at: &Location) -> Option<Snippet> {
        let line = self.line(at)?;
        let (end_line, end_column) = end_for_line(at, Some(line));
        let end_column = if end_line == at.line {
            end_column
        } else {
            let width = line.trim_end().chars().count() + 1;
            u32::try_from(width).unwrap_or(u32::MAX)
        };
        extract_snippet(line, at.column, end_column)
    }
}

fn end_for_line(at: &Location, line: Option<&str>) -> (u32, u32) {
    if let Some(end) = at.end {
        return end;
    }
    let width = line.map_or(1, |line| token_width(line, at.column));
    (
        at.line,
        at.column.saturating_add(u32::try_from(width).unwrap_or(1)),
    )
}

/// How many characters the token starting at 1-based `column` spans: a whole comment, an
/// attribute up to its `]`, a name or path (`tokio::spawn`), or else one character.
fn token_width(line: &str, column: u32) -> usize {
    let start = usize::try_from(column.saturating_sub(1)).unwrap_or(usize::MAX);
    let Some(rest) = line
        .char_indices()
        .nth(start)
        .and_then(|(at, _)| line.get(at..))
    else {
        return 1;
    };
    let width = if rest.starts_with("//") {
        rest.trim_end().chars().count()
    } else if rest.starts_with('#') {
        rest.find(']')
            .and_then(|close| rest.get(..=close))
            .map_or(1, |attribute| attribute.chars().count())
    } else {
        path_width(rest)
    };
    width.max(1)
}

/// The characters of the name or `::`-separated path at the start of `text`.
fn path_width(text: &str) -> usize {
    let is_name = |c: char| c.is_alphanumeric() || c == '_';
    let mut width = 0usize;
    let mut rest = text;
    loop {
        let name = rest.chars().take_while(|&c| is_name(c)).count();
        width += name;
        let after = rest
            .char_indices()
            .nth(name)
            .and_then(|(at, _)| rest.get(at..))
            .unwrap_or_default();
        match after.strip_prefix("::") {
            Some(next) if name > 0 && next.starts_with(is_name) => {
                width += 2;
                rest = next;
            }
            _ => return width,
        }
    }
}

struct Snippet {
    line: String,
    offset: usize,
    width: usize,
}

/// One source line with tabs expanded, windowed around the span when it is long, and where
/// the carets go. `column` and `end_column` count characters, `end_column` exclusive.
fn extract_snippet(raw: &str, column: u32, end_column: u32) -> Option<Snippet> {
    let start_char = usize::try_from(column.saturating_sub(1)).ok()?;
    let end_char = usize::try_from(end_column.saturating_sub(1)).ok()?;
    let span_chars = end_char.saturating_sub(start_char).max(1);

    let mut expanded = String::with_capacity(raw.len());
    let mut vis_len = 0usize;
    let mut vis_start = None;
    let mut vis_end = None;
    for (idx, ch) in raw.chars().enumerate() {
        if idx == start_char {
            vis_start = Some(vis_len);
        }
        if ch == '\t' {
            let spaces = TAB_WIDTH - (vis_len % TAB_WIDTH);
            expanded.extend(std::iter::repeat_n(' ', spaces));
            vis_len += spaces;
        } else if ch != '\r' {
            expanded.push(ch);
            vis_len += 1;
        }
        if idx + 1 == start_char + span_chars {
            vis_end = Some(vis_len);
        }
    }
    let total = vis_len;
    let vis_start = vis_start.unwrap_or(total);
    let vis_end = vis_end.unwrap_or_else(|| total.max(vis_start + 1));
    let vis_width = vis_end.saturating_sub(vis_start).max(1);

    if total <= MAX_SNIPPET_WIDTH {
        let clamped_width = vis_width.min(total.saturating_sub(vis_start).max(1));
        return Some(Snippet {
            line: expanded,
            offset: vis_start,
            width: clamped_width,
        });
    }

    let win_start = vis_start.saturating_sub(30);
    let has_left = win_start > 0;
    let budget = MAX_SNIPPET_WIDTH - usize::from(has_left);
    let remaining = total.saturating_sub(win_start);
    let has_right = remaining > budget;
    let body_len = if has_right {
        budget.saturating_sub(1)
    } else {
        remaining
    };
    let win_end = (win_start + body_len).min(total);

    let mut line = String::new();
    if has_left {
        line.push('…');
    }
    line.extend(expanded.chars().skip(win_start).take(win_end - win_start));
    if has_right {
        line.push('…');
    }
    let offset = (vis_start - win_start) + usize::from(has_left);
    let max_carets = win_end.saturating_sub(vis_start).max(1);
    Some(Snippet {
        line,
        offset,
        width: vis_width.min(max_carets),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn snippet_expands_tabs_and_windows_long_lines() {
        let tabbed = extract_snippet("\t\tlet value = 42;", 7, 12).unwrap();
        assert_eq!(tabbed.line, "        let value = 42;");
        assert_eq!(tabbed.offset, 12);
        assert_eq!(tabbed.width, 5);

        let fn_tab = extract_snippet("\tfn notify_reachability(&mut self) {", 5, 24).unwrap();
        assert_eq!(fn_tab.line, "    fn notify_reachability(&mut self) {");
        assert_eq!(
            &fn_tab.line[fn_tab.offset..fn_tab.offset + fn_tab.width],
            "notify_reachability"
        );

        let mid_tab = extract_snippet("let\tval = 1;", 5, 8).unwrap();
        assert_eq!(mid_tab.line, "let val = 1;");
        assert_eq!(
            &mid_tab.line[mid_tab.offset..mid_tab.offset + mid_tab.width],
            "val"
        );

        let long = format!("{}target{}", "a".repeat(80), "b".repeat(120));
        let windowed = extract_snippet(&long, 81, 87).unwrap();
        assert!(windowed.line.starts_with('…'));
        assert!(windowed.line.ends_with('…'));
        assert!(windowed.line.chars().count() <= MAX_SNIPPET_WIDTH);
        let highlighted: String = windowed
            .line
            .chars()
            .skip(windowed.offset)
            .take(windowed.width)
            .collect();
        assert_eq!(highlighted, "target");
    }

    #[test]
    fn findings_without_a_location_have_no_snippet_and_an_empty_run_says_so() {
        let report = Report {
            diagnostics: vec![Diagnostic {
                edits: Vec::new(),
                lint: crate::Lint::WideDirectory,
                key: "./".to_owned(),
                message: "`./` is wide".to_owned(),
                location: None,
                evidence: vec!["16 files".to_owned()],
                fix: "group them".to_owned(),
                legit_if: "they are parallel".to_owned(),
            }],
            ..Report::default()
        };
        assert_eq!(
            text(&report, false),
            "warning[wide-directory]: `./` is wide\n   = evidence: 16 files\n   = fix: group them\n   = legit if: they are parallel\n\n1 finding\n"
        );
        assert_eq!(
            text(&report, true),
            "\x1b[1;33mwarning[wide-directory]\x1b[0m\x1b[1m: `./` is wide\x1b[0m\n   \x1b[1;36m= evidence:\x1b[0m 16 files\n   \x1b[1;36m=\x1b[0m \x1b[1;32mfix:\x1b[0m group them\n   \x1b[1;36m=\x1b[0m \x1b[33mlegit if:\x1b[0m they are parallel\n\n\x1b[1;31m1 finding\x1b[0m\x1b[1m\x1b[0m\n"
        );
        let json: Value = serde_json::from_str(&json(&report)).unwrap();
        assert_eq!(json["findings"][0]["location"], Value::Null);

        let clean = Report {
            baselined: 1,
            ..Report::default()
        };
        assert_eq!(text(&clean, false), "korsai: no findings (1 baselined)\n");
        assert_eq!(
            text(&clean, true),
            "\x1b[1mkorsai: no findings (1 baselined)\x1b[0m\n"
        );
    }

    #[test]
    fn tokens_are_names_comments_and_attributes() {
        assert_eq!(token_width("pub fn load(path: &Path)", 8), 4);
        assert_eq!(token_width("    Err(_) => {}", 5), 3);
        assert_eq!(token_width("#![allow(dead_code)]", 1), 20);
        assert_eq!(token_width("let x = 1; // korsai: allow(x) — y", 12), 23);
        assert_eq!(token_width("    .ok();", 5), 1);
        assert_eq!(token_width("    tokio::spawn(async move {", 5), 12);
        assert_eq!(token_width("std::fs::read_to_string(&p)", 1), 23);
        assert_eq!(token_width("Vec::<u8>::new()", 1), 3);
        assert_eq!(token_width("короткий_путь()", 1), 13);
        assert_eq!(token_width("", 3), 1);
    }
}
