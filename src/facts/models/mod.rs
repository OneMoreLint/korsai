//! Declarative, versioned crate models (`models/*.toml` built-in presets + user overrides).
//!
//! Built-in packs are embedded into the binary via `include_str!` and activated automatically
//! when a matching crate name and semver version are resolved by Cargo (`cargo metadata`).

pub mod presets;
pub mod schema;
pub mod semver;

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::Path;

use crate::diagnostic::Error;
use schema::{ActiveModels, ModelFile, ModelsConfig};
use semver::{Version, VersionReq};

pub use schema::{
    BlockingModel, ConfigModel, InlineModels, PanicsModel, PassthroughModel, SilentErrorModel,
    TasksModel, TimeInTestModel,
};

/// Normalizes a Cargo package or crate name to rustc's crate name form (`-` -> `_`).
#[must_use]
pub fn normalize_crate_name(name: &str) -> String {
    name.replace('-', "_")
}

/// Resolves all active built-in presets, user model files, and inline `[models]` rules into a
/// single deterministic [`ActiveModels`] table.
///
/// # Errors
///
/// Returns an error if a built-in preset or user model file is missing, unreadable, malformed,
/// or contains an invalid semver requirement.
pub fn resolve(
    resolved_crates: &BTreeMap<String, BTreeSet<String>>,
    config: &ModelsConfig,
    workspace_root: &Path,
) -> Result<ActiveModels, Error> {
    let parsed_crates = parse_resolved_versions(resolved_crates);
    let mut active = ActiveModels::default();

    for &(pack_name, toml_src) in presets::BUILTIN {
        if config
            .disable_models
            .contains(&normalize_crate_name(pack_name))
        {
            continue;
        }
        let source = format!("built-in model `{pack_name}`");
        let file = parse_model_file(&source, toml_src)?;
        apply_model_file(
            &source,
            &file,
            &parsed_crates,
            Some(&config.disable_models),
            &mut active,
        )?;
    }

    let mut seen_files = BTreeSet::new();
    for rel in config.files.iter().chain(&config.inline.files) {
        if !seen_files.insert(rel.as_str()) {
            continue;
        }
        let path = if Path::new(rel).is_absolute() {
            Path::new(rel).to_path_buf()
        } else {
            workspace_root.join(rel)
        };
        let text = fs::read_to_string(&path).map_err(|error| {
            Error::new(format!(
                "cannot read model file `{}`: {error}",
                path.display()
            ))
        })?;
        let source = path.display().to_string();
        let file = parse_model_file(&source, &text)?;
        apply_model_file(&source, &file, &parsed_crates, None, &mut active)?;
    }

    active.merge_inline(&config.inline);
    Ok(active)
}

fn parse_resolved_versions(
    resolved_crates: &BTreeMap<String, BTreeSet<String>>,
) -> BTreeMap<String, Vec<Version>> {
    let mut parsed: BTreeMap<String, Vec<Version>> = BTreeMap::new();
    for (name, versions) in resolved_crates {
        let key = normalize_crate_name(name);
        let entry = parsed.entry(key).or_default();
        for raw in versions {
            if let Ok(version) = Version::parse(raw) {
                entry.push(version);
            }
        }
    }
    parsed
}

/// Parses and validates one model TOML file.
///
/// # Errors
///
/// Fails on TOML syntax errors, unknown fields, conflicting `[crate]`/`[[crates]]` headers,
/// or malformed semver requirements.
pub fn parse_model_file(source: &str, text: &str) -> Result<ModelFile, Error> {
    let file: ModelFile =
        toml::from_str(text).map_err(|error| Error::new(format!("{source}: {error}")))?;
    if file.krate.is_some() && !file.crates.is_empty() {
        return Err(Error::new(format!(
            "{source}: use either `[crate]` or `[[crates]]`, not both"
        )));
    }
    if !file.crates.is_empty() && file.has_top_level_rules() {
        return Err(Error::new(format!(
            "{source}: top-level rule sections cannot be combined with `[[crates]]`; put them under `[crates.<rule>]`"
        )));
    }
    if let Some(header) = &file.krate {
        VersionReq::parse(&header.version)
            .map_err(|error| Error::new(format!("{source}: `[crate].version`: {error}")))?;
    }
    for entry in &file.crates {
        VersionReq::parse(&entry.version).map_err(|error| {
            Error::new(format!(
                "{source}: `[[crates]]` (`{}`) version: {error}",
                entry.name
            ))
        })?;
    }
    Ok(file)
}

fn apply_model_file(
    source: &str,
    file: &ModelFile,
    resolved: &BTreeMap<String, Vec<Version>>,
    disabled: Option<&BTreeSet<String>>,
    active: &mut ActiveModels,
) -> Result<(), Error> {
    if !file.crates.is_empty() {
        for entry in &file.crates {
            if entry_matches(source, &entry.name, &entry.version, resolved, disabled)? {
                active.merge_entry(entry);
            }
        }
        return Ok(());
    }
    if let Some(header) = &file.krate {
        if entry_matches(source, &header.name, &header.version, resolved, disabled)? {
            active.merge_file_top(file);
        }
        return Ok(());
    }
    // No `[crate]` or `[[crates]]`: project-local rules, always active.
    active.merge_file_top(file);
    Ok(())
}

fn entry_matches(
    source: &str,
    crate_name: &str,
    version_req: &str,
    resolved: &BTreeMap<String, Vec<Version>>,
    disabled: Option<&BTreeSet<String>>,
) -> Result<bool, Error> {
    let norm = normalize_crate_name(crate_name);
    if disabled.is_some_and(|set| set.contains(&norm)) {
        return Ok(false);
    }
    let Some(versions) = resolved.get(&norm) else {
        return Ok(false);
    };
    let req = VersionReq::parse(version_req).map_err(|error| {
        Error::new(format!(
            "{source}: invalid version `{version_req}`: {error}"
        ))
    })?;
    Ok(versions.iter().any(|version| req.matches(version)))
}

#[cfg(test)]
mod tests {
    use super::*;
    use schema::CratePackEntry;

    fn entry_is_non_empty(entry: &CratePackEntry) -> bool {
        !entry.time_in_test.is_empty()
            || !entry.panics.is_empty()
            || !entry.silent_error.is_empty()
            || !entry.blocking.is_empty()
            || !entry.tasks.is_empty()
            || !entry.config.is_empty()
            || !entry.passthrough.is_empty()
    }

    fn resolved(pairs: &[(&str, &str)]) -> BTreeMap<String, BTreeSet<String>> {
        let mut map: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
        for &(name, version) in pairs {
            map.entry(name.to_owned())
                .or_default()
                .insert(version.to_owned());
        }
        map
    }

    #[test]
    fn all_builtin_presets_parse_and_are_non_empty() {
        assert_ne!(presets::BUILTIN, []);
        for &(pack_name, raw) in presets::BUILTIN {
            let file = parse_model_file(pack_name, raw).unwrap_or_else(|err| {
                panic!("built-in preset `{pack_name}` failed to parse: {err}")
            });
            if file.crates.is_empty() {
                assert!(
                    file.krate.is_some(),
                    "built-in preset `{pack_name}` must declare `[crate]` or `[[crates]]`"
                );
                assert!(
                    file.has_top_level_rules(),
                    "built-in preset `{pack_name}` has no rules"
                );
            } else {
                for entry in &file.crates {
                    assert!(
                        entry_is_non_empty(entry),
                        "built-in preset `{pack_name}` entry `{}` has no rules",
                        entry.name
                    );
                }
            }
        }
    }

    #[test]
    fn hmac_activates_only_in_supported_semver_range() {
        let config = ModelsConfig::default();
        let dir = Path::new(".");

        let matched = resolve(&resolved(&[("hmac", "0.12.1")]), &config, dir).unwrap();
        assert!(
            matched
                .panics
                .infallible
                .contains("hmac::Hmac::new_from_slice")
        );

        let too_new = resolve(&resolved(&[("hmac", "0.13.0")]), &config, dir).unwrap();
        assert!(too_new.panics.infallible.is_empty());

        let too_old = resolve(&resolved(&[("hmac", "0.10.1")]), &config, dir).unwrap();
        assert!(too_old.panics.infallible.is_empty());
    }

    #[test]
    fn disable_models_suppresses_builtin_preset() {
        let config = ModelsConfig {
            disable_models: BTreeSet::from(["hmac".to_owned(), "tokio_util".to_owned()]),
            ..ModelsConfig::default()
        };
        let crates = resolved(&[
            ("hmac", "0.12.1"),
            ("tokio", "1.40.0"),
            ("tokio-util", "0.7.12"),
        ]);
        let active = resolve(&crates, &config, Path::new(".")).unwrap();
        assert!(active.panics.infallible.is_empty());
        assert!(active.time_in_test.sleep.contains("tokio::time::sleep"));
        assert!(
            !active
                .silent_error
                .timeout_waits
                .contains("tokio_util::sync::CancellationToken::cancelled")
        );
    }

    #[test]
    fn unknown_field_in_model_file_is_rejected() {
        let bad = r#"
[crate]
name = "foo"

[panics]
made_up_field = ["foo::bar"]
"#;
        let err = parse_model_file("bad.toml", bad).unwrap_err();
        assert!(
            err.to_string().contains("unknown field"),
            "unexpected error: {err}"
        );
    }

    #[test]
    fn rejects_conflicting_crate_and_crates_headers() {
        let bad = r#"
[crate]
name = "foo"

[[crates]]
name = "bar"
"#;
        let err = parse_model_file("bad.toml", bad).unwrap_err();
        assert!(err.to_string().contains("not both"), "{err}");
    }

    #[test]
    fn rejects_top_level_rules_with_crates_array() {
        let bad = r#"
[[crates]]
name = "bar"

[panics]
infallible = ["bar::ok"]
"#;
        let err = parse_model_file("bad.toml", bad).unwrap_err();
        assert!(err.to_string().contains("top-level rule sections"), "{err}");
    }

    #[test]
    fn missing_external_model_file_returns_clear_error() {
        let config = ModelsConfig {
            files: vec!["does-not-exist-model.toml".to_owned()],
            ..ModelsConfig::default()
        };
        let err = resolve(&BTreeMap::new(), &config, Path::new(".")).unwrap_err();
        assert!(err.to_string().contains("cannot read model file"), "{err}");
    }
}
