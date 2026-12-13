//! `inert-config-field`: a field that a derived `Deserialize` or clap parser fills in from user
//! input, and that nothing but derived impls reads.

use std::collections::BTreeSet;

use super::{Diagnostic, Lint, Location};
use crate::facts::Program;
use crate::wire::{CanonicalKey, ConfigSource};

pub fn check(program: &Program) -> Vec<Diagnostic> {
    let loaded = reached(program, false);
    let written = reached(program, true);
    let mut diagnostics = Vec::new();
    for config in &program.config_fields {
        let raw = &config.raw;
        if !loaded.contains(&raw.owner)
            || written.contains(&raw.owner)
            || raw.skipped
            || raw.flatten
            || raw.justified
            || config.public_api
        {
            continue;
        }
        let reads = program.field_reads.get(&raw.field);
        if reads.is_some_and(|reads| reads.production.is_some()) {
            continue;
        }
        let Some(file) = raw.file.clone() else {
            continue;
        };
        let source = match raw.source {
            ConfigSource::Deserialize => "`Deserialize`",
            ConfigSource::Clap => "clap",
        };
        let field = format!(
            "{}::{}",
            raw.owner_name,
            raw.field.name.rsplit("::").next().unwrap_or_default()
        );
        let mut notes = vec![format!(
            "production code {} `{}`, but nothing outside derived impls (`{}`, `Debug`, `Clone`, ...) reads `{field}`",
            match raw.source {
                ConfigSource::Deserialize => "deserializes",
                ConfigSource::Clap => "parses",
            },
            raw.owner_name,
            match raw.source {
                ConfigSource::Deserialize => "Deserialize",
                ConfigSource::Clap => "Parser",
            },
        )];
        if let Some((file, line, column)) = reads.and_then(|reads| reads.test.as_ref()) {
            notes.push(format!("read only by tests, at {file}:{line}:{column}"));
        }
        diagnostics.push(Diagnostic {
            lint: Lint::InertConfigField,
            key: display(&raw.field),
            message: format!(
                "config field `{field}` is accepted through {source} but read only by derived impls"
            ),
            location: Some(Location {
                file,
                line: raw.line,
            }),
            notes,
        });
    }
    diagnostics
}

/// Config types that production code deserializes (or, with `output`, serializes), directly or
/// as a nested field of one that it does.
fn reached(program: &Program, output: bool) -> BTreeSet<&CanonicalKey> {
    let mut reached: BTreeSet<&CanonicalKey> = program
        .config_uses
        .iter()
        .filter(|config_use| config_use.output == output)
        .map(|config_use| &config_use.owner)
        .collect();
    loop {
        let before = reached.len();
        for config in &program.config_fields {
            if reached.contains(&config.raw.owner) && !config.raw.skipped {
                reached.extend(config.raw.nested.iter());
            }
        }
        if reached.len() == before {
            return reached;
        }
    }
}

fn display(key: &CanonicalKey) -> String {
    std::iter::once(key.package.as_str())
        .chain(key.module.iter().map(String::as_str))
        .chain(std::iter::once(key.name.as_str()))
        .collect::<Vec<_>>()
        .join("::")
}
