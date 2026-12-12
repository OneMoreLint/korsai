use std::fmt::Write;

use serde_json::json;

use crate::diagnostic::Diagnostic;

pub fn text(diagnostics: &[Diagnostic]) -> String {
    let mut out = String::new();
    for diagnostic in diagnostics {
        let _ = writeln!(out, "error[{}]: {}", diagnostic.lint.name(), diagnostic.message);
        if let Some(location) = &diagnostic.location {
            let _ = writeln!(out, "  --> {}:{}:1", location.file, location.line);
        }
        for note in &diagnostic.notes {
            let _ = writeln!(out, "  = note: {note}");
        }
        out.push('\n');
    }
    if diagnostics.is_empty() {
        out.push_str("onemorelint: ok\n");
    } else {
        let _ = writeln!(out, "onemorelint: {} errors", diagnostics.len());
    }
    out
}

pub fn json(diagnostics: &[Diagnostic]) -> String {
    let entries: Vec<serde_json::Value> = diagnostics
        .iter()
        .map(|diagnostic| {
            json!({
                "lint": diagnostic.lint.name(),
                "key": diagnostic.key,
                "message": diagnostic.message,
                "location": diagnostic.location.as_ref().map(|location| json!({
                    "file": location.file,
                    "line": location.line,
                })),
                "notes": diagnostic.notes,
            })
        })
        .collect();
    let value = json!({ "count": diagnostics.len(), "diagnostics": entries });
    format!("{value:#}\n")
}
