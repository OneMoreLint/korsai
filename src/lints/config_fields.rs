//! `inert-config-field`: a field that a derived `Deserialize` or clap parser fills in from user
//! input, and that nothing but derived impls reads.

use std::collections::BTreeSet;

use super::{Diagnostic, Lint, Location};
use crate::facts::Program;
use crate::wire::{CanonicalKey, ConfigSource};

pub fn check(program: &Program) -> Vec<Diagnostic> {
    let loaded = reached(program, &configs(program));
    let written = reached(program, &outputs(program));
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
                column: raw.column,
            }),
            notes,
        });
    }
    diagnostics
}

/// Configuration types that production code loads: clap parsers, types deserialized through
/// a configuration crate, and deserialized types named like configuration. A `Deserialize`
/// type read through `serde_json` or an HTTP client is usually a protocol message, whose unread
/// fields document the format rather than offer a setting.
fn configs(program: &Program) -> BTreeSet<&CanonicalKey> {
    let clap: BTreeSet<&CanonicalKey> = program
        .config_fields
        .iter()
        .filter(|config| config.raw.source == ConfigSource::Clap)
        .map(|config| &config.raw.owner)
        .collect();
    program
        .config_uses
        .iter()
        .filter(|config_use| {
            !config_use.output
                && (config_use.config_crate
                    || clap.contains(&config_use.owner)
                    || named_like_config(&config_use.owner.name))
        })
        .map(|config_use| &config_use.owner)
        .collect()
}

/// Types that production code serializes and never deserializes, such as a status report. A
/// type it also deserializes makes a round trip (settings loaded from a store and saved back,
/// a loaded config printed back): writing a field out again does not make it take effect.
fn outputs(program: &Program) -> BTreeSet<&CanonicalKey> {
    let deserialized = reached(
        program,
        &program
            .config_uses
            .iter()
            .filter(|config_use| !config_use.output)
            .map(|config_use| &config_use.owner)
            .collect(),
    );
    program
        .config_uses
        .iter()
        .filter(|config_use| config_use.output && !deserialized.contains(&config_use.owner))
        .map(|config_use| &config_use.owner)
        .collect()
}

fn named_like_config(name: &str) -> bool {
    const SUFFIXES: [&str; 13] = [
        "Args", "Arguments", "Cli", "Conf", "Config", "Configuration", "Options", "Opts", "Params",
        "Parameters", "Preferences", "Prefs", "Settings",
    ];
    SUFFIXES.iter().any(|suffix| name.ends_with(suffix))
}

/// `start` and every config type nested in the fields of one reached.
fn reached<'a>(program: &'a Program, start: &BTreeSet<&'a CanonicalKey>) -> BTreeSet<&'a CanonicalKey> {
    let mut reached = start.clone();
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
