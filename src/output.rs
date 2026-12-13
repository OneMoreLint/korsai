use std::fmt::Write;

use serde_json::{Value, json};

use crate::Report;
use crate::baseline::fingerprint;
use crate::diagnostic::Diagnostic;
use crate::rules::{RULES, Rule, SEVERITY};

/// Version of the JSON output's shape; bumped when a field changes meaning or goes away.
const JSON_VERSION: u32 = 1;

/// Findings grouped by file and sorted by line and column; findings without a location come
/// last.
pub fn text(report: &Report) -> String {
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
        let _ = writeln!(out, "{}[{}]: {}", SEVERITY, rule.name, diagnostic.message);
        if let Some(location) = &diagnostic.location {
            let _ = writeln!(
                out,
                "  --> {}:{}:{}",
                location.file, location.line, location.column
            );
        }
        for evidence in &diagnostic.evidence {
            let _ = writeln!(out, "  = evidence: {evidence}");
        }
        let _ = writeln!(out, "  = fix: {}", diagnostic.fix);
        let _ = writeln!(out, "  = legit if: {}", diagnostic.legit_if);
        if diagnostic.location.is_some() {
            let _ = writeln!(out, "  = allow: {}", allow(rule));
        }
        let _ = writeln!(out, "  = docs: {}", rule.docs());
        out.push('\n');
    }
    for note in &report.notes {
        let _ = writeln!(out, "note: {note}");
    }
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
    match report.diagnostics.len() {
        0 => {
            let _ = writeln!(out, "korsai: ok{hidden}");
        }
        1 => {
            let _ = writeln!(out, "korsai: 1 error{hidden}");
        }
        count => {
            let _ = writeln!(out, "korsai: {count} errors{hidden}");
        }
    }
    out
}

fn allow(rule: &Rule) -> String {
    format!("// korsai: allow({}) — <reason>", rule.name)
}

/// Findings in rule order, then by key, as the rules report them.
pub fn json(report: &Report) -> String {
    let entries: Vec<Value> = report
        .diagnostics
        .iter()
        .map(|diagnostic| {
            let rule = diagnostic.lint.rule();
            json!({
                "rule": rule.name,
                "lint": rule.name,
                "severity": SEVERITY,
                "profile": rule.profile.name(),
                "key": diagnostic.key,
                "fingerprint": fingerprint(diagnostic),
                "message": diagnostic.message,
                "location": diagnostic.location.as_ref().map(|location| json!({
                    "file": location.file,
                    "line": location.line,
                    "column": location.column,
                })),
                "evidence": diagnostic.evidence,
                "fix": diagnostic.fix,
                "legit_if": diagnostic.legit_if,
                "suppress": allow(rule),
                "docs": rule.docs(),
            })
        })
        .collect();
    let value = json!({
        "version": JSON_VERSION,
        "count": report.diagnostics.len(),
        "suppressed": report.suppressed,
        "baselined": report.baselined,
        "notes": report.notes,
        "diagnostics": entries,
    });
    format!("{value:#}\n")
}

/// SARIF 2.1.0 for GitHub code scanning. Findings without a location point at
/// the workspace `Cargo.toml`, since code scanning needs a location.
pub fn sarif(report: &Report) -> String {
    let rules: Vec<Value> = RULES
        .iter()
        .map(|rule| {
            json!({
                "id": rule.name,
                "name": rule.name,
                "shortDescription": { "text": rule.summary },
                "fullDescription": { "text": rule.summary },
                "help": { "text": format!("{}. Suppress with `{}`.", capitalized(rule.help), allow(rule)) },
                "helpUri": rule.docs(),
                "defaultConfiguration": { "level": SEVERITY },
                "properties": { "tags": [rule.profile.name()] },
            })
        })
        .collect();
    let results: Vec<Value> = report
        .diagnostics
        .iter()
        .map(|diagnostic| {
            let rule = diagnostic.lint.rule();
            let (file, line, column) = diagnostic
                .location
                .as_ref()
                .map_or(("Cargo.toml", 1, 1), |location| {
                    (location.file.as_str(), location.line, location.column)
                });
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
                "level": SEVERITY,
                "message": { "text": text },
                "locations": [{
                    "physicalLocation": {
                        "artifactLocation": { "uri": file, "uriBaseId": "%SRCROOT%" },
                        "region": { "startLine": line, "startColumn": column },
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
                    "version": env!("CARGO_PKG_VERSION"),
                    "informationUri": "https://github.com/OneMoreLint/korsai",
                    "rules": rules,
                },
            },
            "results": results,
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
