//! The settings in the `[workspace.metadata.korsai]` table of the root `Cargo.toml` (or in
//! korsai.toml, which older workspaces still have), and the rule selection that the command
//! line and they make together.

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Path, PathBuf};

use serde::Deserialize;
use serde::de::DeserializeOwned;

use crate::config::Configuration;
use crate::diagnostic::{Error, Lint};
use crate::models::normalize_crate_name;
use crate::models::schema::{InlineModels, ModelsConfig};
use crate::rules::{Profile, RULES, parse_profile, parse_rule};

pub const FILE_NAME: &str = "korsai.toml";

#[derive(Deserialize, Default)]
#[serde(deny_unknown_fields)]
struct File {
    profile: Option<Names>,
    only: Option<Vec<String>>,
    #[serde(default)]
    ignore: Vec<String>,
    #[serde(default)]
    exclude_paths: Vec<String>,
    #[serde(default)]
    generated: Vec<String>,
    /// Report findings in the workspace's `xtask` package too.
    #[serde(default)]
    include_xtask: bool,
    #[serde(default)]
    rules: BTreeMap<String, toml::Table>,
    /// Either a list of external model TOML paths (`models = ["a.toml"]`) or an inline
    /// `[models]` table with project-local rules (and optional `files = [...]`).
    models: Option<toml::Value>,
    /// Built-in crate model names to disable (`disable_models = ["hmac"]`).
    #[serde(default)]
    disable_models: Vec<String>,
}

#[derive(Deserialize)]
#[serde(untagged)]
enum Names {
    One(String),
    Many(Vec<String>),
}

impl Names {
    fn list(&self) -> &[String] {
        match self {
            Names::One(name) => std::slice::from_ref(name),
            Names::Many(names) => names,
        }
    }
}

/// Options of the rules that have any, read from their `[rules.<name>]` table.
#[derive(Debug, Default)]
pub struct RuleOptions {
    pub panic_reachable_from_pub: PanicReachableOptions,
    pub single_impl_trait: SingleImplTraitOptions,
    pub shim_reexport: ShimReexportOptions,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct PanicReachableOptions {
    /// Specific panic constructs allowed by project policy
    /// (`expect`, `poisoned`, `assert`, `unreachable`, `panic`, `indexing`).
    pub allow: Vec<AllowPanic>,
    /// Error type paths whose `Result::unwrap` / `Result::expect` sites are ignored
    /// (for example `["std::sync::PoisonError"]`).
    pub ignore_error_types: Vec<String>,
}

/// A panic construct accepted by `[rules.panic-reachable-from-pub].allow`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum AllowPanic {
    /// `.expect("...")` and `.expect_err("...")` with a non-empty reason.
    Expect,
    /// `Mutex::lock`, `RwLock::read`, and `RwLock::write` poisoning unwraps/expects.
    Poisoned,
    /// `assert!`, `assert_eq!`, and `assert_ne!`.
    Assert,
    /// `unreachable!` (does not allow `todo!`, `unimplemented!`, or `panic!`).
    Unreachable,
    /// Explicit `panic!` (does not allow `todo!` or `unimplemented!`).
    Panic,
    /// Indexing (`a[i]`, `&s[a..b]`, `map[&k]`).
    Indexing,
}

impl AllowPanic {
    #[must_use]
    pub fn matches(self, site: &crate::facts::PanicSite) -> bool {
        match self {
            AllowPanic::Expect => site.expect_with_reason,
            AllowPanic::Poisoned => site.kind == crate::facts::PanicKind::Poisoned,
            AllowPanic::Assert => site.kind == crate::facts::PanicKind::Assert,
            AllowPanic::Unreachable => {
                site.kind == crate::facts::PanicKind::Macro
                    && matches_macro_call(&site.call, "unreachable!")
            }
            AllowPanic::Panic => {
                site.kind == crate::facts::PanicKind::Macro
                    && matches_macro_call(&site.call, "panic!")
            }
            AllowPanic::Indexing => site.kind == crate::facts::PanicKind::Indexing,
        }
    }
}

fn matches_macro_call(call: &str, expected: &str) -> bool {
    call == expected
        || call
            .strip_prefix(expected)
            .is_some_and(|rest| rest.starts_with(" in "))
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct ShimReexportOptions {
    /// Packages that gather the API of their dependencies on purpose; their re-exports are
    /// not reported.
    pub facades: Vec<String>,
}

#[derive(Debug, Clone, Copy, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct SingleImplTraitOptions {
    /// A test double counts as a second implementation that justifies the trait.
    pub count_test_impls: bool,
    /// Where a `Self` type must be defined for its implementation to count.
    pub self_scope: SelfScope,
}

impl Default for SingleImplTraitOptions {
    fn default() -> Self {
        SingleImplTraitOptions {
            count_test_impls: true,
            self_scope: SelfScope::default(),
        }
    }
}

/// The types whose implementations of a trait the rule counts; an implementation for any
/// other type exempts the trait as an extension trait.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum SelfScope {
    /// Types of the crate that defines the trait.
    #[default]
    TraitCrate,
    /// Types of any workspace crate.
    Workspace,
}

/// The keys of a `[rules.<name>]` table for a rule without options.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct NoOptions {}

/// What to run and what to drop, resolved from the command line and the settings.
pub struct Settings {
    /// Directory holding the workspace's root `Cargo.toml`; diagnostic paths are
    /// relative to it.
    pub workspace: PathBuf,
    selected: BTreeSet<Lint>,
    options: RuleOptions,
    models: ModelsConfig,
    exclude_paths: Vec<String>,
    generated: Vec<String>,
}

impl Settings {
    /// Reads the settings of the workspace, if it has any, under `configuration`.
    /// `workspace` is Cargo's workspace root (`cargo metadata`); findings under `xtask`, the
    /// directory of the workspace's `xtask` package, are dropped like those under
    /// `exclude_paths` unless the settings set `include_xtask`.
    ///
    /// # Errors
    ///
    /// Returns a message for an unreadable or malformed korsai.toml or root `Cargo.toml`,
    /// settings in both, an unknown key, rule or profile in them, or `profile` and `only`
    /// set together.
    pub fn load(
        configuration: &Configuration,
        workspace: &Path,
        xtask: Option<String>,
    ) -> Result<Settings, Error> {
        let workspace = workspace.to_path_buf();
        let (file, source) = read(&workspace)?;
        let in_file = |error: Error| Error::new(format!("{source}: {error}"));
        let (switches, options) = rule_tables(&file.rules).map_err(in_file)?;
        let models = parse_models(&file).map_err(in_file)?;
        let selected = select(configuration, &file, &switches).map_err(in_file)?;
        Ok(Settings {
            workspace,
            selected,
            options,
            models,
            exclude_paths: file
                .exclude_paths
                .into_iter()
                .chain(xtask.filter(|_| !file.include_xtask))
                .collect(),
            generated: file.generated,
        })
    }

    #[must_use]
    pub fn selected(&self) -> &BTreeSet<Lint> {
        &self.selected
    }

    #[must_use]
    pub fn options(&self) -> &RuleOptions {
        &self.options
    }

    #[must_use]
    pub fn models(&self) -> &ModelsConfig {
        &self.models
    }

    #[must_use]
    pub fn excluded(&self, file: &str) -> bool {
        self.exclude_paths
            .iter()
            .any(|pattern| matches_path(pattern, file))
    }

    #[must_use]
    pub fn generated(&self, file: &str) -> bool {
        self.generated
            .iter()
            .any(|pattern| matches_path(pattern, file))
    }

    /// Code that no finding is about: excluded paths and generated files.
    #[must_use]
    pub fn out_of_scope(&self, file: &str) -> bool {
        self.excluded(file) || self.generated(file)
    }
}

/// The settings of the workspace and where they come from: the `[workspace.metadata.korsai]`
/// (or `[package.metadata.korsai]`) table of the root `Cargo.toml`, or korsai.toml, read for
/// the workspaces that adopted korsai before the table. Neither is the default settings; both
/// is an error.
fn read(workspace: &Path) -> Result<(File, String), Error> {
    let path = workspace.join(FILE_NAME);
    let own = text(&path)?
        .map(|text| {
            toml::from_str::<File>(&text).map_err(|error| format!("{}: {error}", path.display()))
        })
        .transpose()?;
    let manifest = workspace.join("Cargo.toml");
    let table = match text(&manifest)? {
        Some(text) => toml::from_str::<toml::Table>(&text)
            .map_err(|error| format!("{}: {error}", manifest.display()))?,
        None => toml::Table::new(),
    };
    let section = ["workspace", "package"].into_iter().find_map(|owner| {
        let value = table.get(owner)?.get("metadata")?.get("korsai")?;
        Some((
            format!("{} [{owner}.metadata.korsai]", manifest.display()),
            value.clone(),
        ))
    });
    match (own, section) {
        (Some(_), Some((source, _))) => Err(Error::new(format!(
            "korsai settings are in both {} and {source}: keep one",
            path.display()
        ))),
        (Some(file), None) => Ok((file, path.display().to_string())),
        (None, Some((source, value))) => {
            let file = value
                .try_into::<File>()
                .map_err(|error| format!("{source}: {error}"))?;
            Ok((file, source))
        }
        (None, None) => Ok((File::default(), path.display().to_string())),
    }
}

/// The text of the file at `path`, or `None` when there is none.
fn text(path: &Path) -> Result<Option<String>, Error> {
    match fs::read_to_string(path) {
        Ok(text) => Ok(Some(text)),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(Error::new(format!(
            "cannot read {}: {error}",
            path.display()
        ))),
    }
}

/// Reads each `[rules.<name>]` table: its `enabled` switch, and the options of that rule.
fn rule_tables(
    tables: &BTreeMap<String, toml::Table>,
) -> Result<(Vec<(Lint, bool)>, RuleOptions), Error> {
    let mut switches = Vec::new();
    let mut options = RuleOptions::default();
    for (name, table) in tables {
        let in_table = |error: String| Error::new(format!("[rules.{name}]: {error}"));
        let lint = parse_rule(name).map_err(|error| in_table(error.to_string()))?;
        let mut table = table.clone();
        if let Some(enabled) = table.remove("enabled") {
            let enabled = enabled
                .try_into::<bool>()
                .map_err(|error| in_table(format!("`enabled`: {}", error.message())))?;
            switches.push((lint, enabled));
        }
        match lint {
            Lint::PanicReachableFromPub => {
                options.panic_reachable_from_pub = typed(table).map_err(in_table)?;
            }
            Lint::SingleImplTrait => options.single_impl_trait = typed(table).map_err(in_table)?,
            Lint::ShimReexport => options.shim_reexport = typed(table).map_err(in_table)?,
            _ => typed::<NoOptions>(table).map(|_| ()).map_err(in_table)?,
        }
    }
    Ok((switches, options))
}

fn typed<T: DeserializeOwned>(table: toml::Table) -> Result<T, String> {
    table
        .try_into()
        .map_err(|error: toml::de::Error| error.message().to_owned())
}

fn parse_models(file: &File) -> Result<ModelsConfig, Error> {
    let mut config = ModelsConfig {
        disable_models: file
            .disable_models
            .iter()
            .map(|name| normalize_crate_name(name))
            .collect(),
        ..ModelsConfig::default()
    };
    let Some(value) = &file.models else {
        return Ok(config);
    };
    match value {
        toml::Value::Array(_) => {
            config.files = value
                .clone()
                .try_into::<Vec<String>>()
                .map_err(|error| Error::new(format!("`models`: {}", error.message())))?;
        }
        toml::Value::Table(_) => {
            config.inline = value
                .clone()
                .try_into::<InlineModels>()
                .map_err(|error| Error::new(format!("[models]: {}", error.message())))?;
        }
        _ => {
            return Err(Error::new(
                "`models` must be a list of file paths or a `[models]` table",
            ));
        }
    }
    Ok(config)
}

fn select(
    configuration: &Configuration,
    file: &File,
    switches: &[(Lint, bool)],
) -> Result<BTreeSet<Lint>, Error> {
    if !configuration.only.is_empty() {
        return Ok(configuration
            .only
            .iter()
            .filter(|lint| !configuration.ignored.contains(lint))
            .copied()
            .collect());
    }
    let mut selected = match (&file.only, &file.profile) {
        _ if !configuration.profiles.is_empty() => in_profiles(&configuration.profiles),
        (Some(_), Some(_)) => return Err(Error::new("set `profile` or `only`, not both")),
        (Some(only), None) => only
            .iter()
            .map(|name| parse_rule(name))
            .collect::<Result<_, _>>()?,
        (None, Some(names)) => {
            let mut profiles = Vec::new();
            for name in names.list() {
                profiles.extend(parse_profile(name)?);
            }
            in_profiles(&profiles)
        }
        (None, None) => RULES.iter().map(|rule| rule.lint).collect(),
    };
    for &(lint, enabled) in switches {
        if enabled {
            selected.insert(lint);
        } else {
            selected.remove(&lint);
        }
    }
    for name in &file.ignore {
        selected.remove(&parse_rule(name)?);
    }
    for lint in &configuration.ignored {
        selected.remove(lint);
    }
    Ok(selected)
}

fn in_profiles(profiles: &[Profile]) -> BTreeSet<Lint> {
    RULES
        .iter()
        .filter(|rule| profiles.contains(&rule.profile))
        .map(|rule| rule.lint)
        .collect()
}

/// Whether `path` or one of its ancestor directories matches the glob
/// `pattern`: `*` and `?` stay within one path segment, `**` spans any number.
fn matches_path(pattern: &str, path: &str) -> bool {
    let pattern: Vec<&str> = pattern
        .trim_matches('/')
        .split('/')
        .filter(|s| !s.is_empty())
        .collect();
    let path: Vec<&str> = path.split('/').collect();
    (1..=path.len()).any(|end| {
        path.get(..end)
            .is_some_and(|ancestor| segments(&pattern, ancestor))
    })
}

fn segments(pattern: &[&str], path: &[&str]) -> bool {
    match pattern.split_first() {
        None => path.is_empty(),
        Some((&"**", rest)) => {
            (0..=path.len()).any(|skip| path.get(skip..).is_some_and(|tail| segments(rest, tail)))
        }
        Some((first, rest)) => path.split_first().is_some_and(|(segment, others)| {
            glob(first.as_bytes(), segment.as_bytes()) && segments(rest, others)
        }),
    }
}

fn glob(pattern: &[u8], text: &[u8]) -> bool {
    match pattern.split_first() {
        None => text.is_empty(),
        Some((b'*', rest)) => {
            (0..=text.len()).any(|skip| text.get(skip..).is_some_and(|tail| glob(rest, tail)))
        }
        Some((&expected, rest)) => text.split_first().is_some_and(|(&actual, others)| {
            (expected == b'?' || expected == actual) && glob(rest, others)
        }),
    }
}

#[cfg(test)]
mod tests {
    use super::{File, matches_path, parse_models};

    #[test]
    fn globs_match_files_and_directories() {
        assert!(matches_path("src/generated", "src/generated/a.rs"));
        assert!(matches_path("src/generated/**", "src/generated/deep/a.rs"));
        assert!(matches_path("**/gen.rs", "crates/x/src/gen.rs"));
        assert!(matches_path(
            "crates/*/src/legacy",
            "crates/app/src/legacy/old.rs"
        ));
        assert!(matches_path("src/*.rs", "src/lib.rs"));
        assert!(matches_path("src/l?b.rs", "src/lib.rs"));
        assert!(!matches_path("src/*.rs", "src/net/mod.rs/x"));
        assert!(!matches_path("src/gen", "src/generated/a.rs"));
        assert!(!matches_path("*.rs", "src/lib.rs"));
    }

    #[test]
    fn models_list_and_disable_models_parse_and_normalize() {
        let file: File = toml::from_str(
            r#"
models = ["models/a.toml", "models/b.toml"]
disable_models = ["hmac", "serde-json"]
"#,
        )
        .unwrap();
        let models = parse_models(&file).unwrap();
        assert_eq!(models.files, vec!["models/a.toml", "models/b.toml"]);
        assert!(models.disable_models.contains("hmac"));
        assert!(models.disable_models.contains("serde_json"));
    }

    #[test]
    fn inline_models_table_parses_all_sections_and_files() {
        let file: File = toml::from_str(
            r#"
[models]
files = ["extra.toml"]

[models.time_in_test]
sleep = ["custom::sleep"]
now = ["custom::now"]

[models.panics]
infallible = ["custom::ok"]

[models.silent_error]
normal_err = ["custom::close"]

[models.blocking]
calls = ["custom::sync_io"]
"#,
        )
        .unwrap();
        let models = parse_models(&file).unwrap();
        assert_eq!(models.inline.files, vec!["extra.toml"]);
        assert!(models.inline.time_in_test.sleep.contains("custom::sleep"));
        assert!(models.inline.time_in_test.now.contains("custom::now"));
        assert!(models.inline.panics.infallible.contains("custom::ok"));
        assert!(
            models
                .inline
                .silent_error
                .normal_err
                .contains("custom::close")
        );
        assert!(models.inline.blocking.calls.contains("custom::sync_io"));
    }

    #[test]
    fn unknown_field_or_bad_type_in_models_is_rejected() {
        let bad_field: File = toml::from_str("[models.panics]\nbogus = [\"a::b\"]\n").unwrap();
        let err = parse_models(&bad_field).unwrap_err();
        assert!(err.to_string().contains("unknown field"), "{err}");

        let bad_type: File = toml::from_str("models = 123\n").unwrap();
        let err = parse_models(&bad_type).unwrap_err();
        assert!(err.to_string().contains("list of file paths"), "{err}");
    }

    #[test]
    fn panic_reachable_rule_options_parse_and_reject_unknown_values() {
        let file: File = toml::from_str(
            r#"
[rules.panic-reachable-from-pub]
allow = ["expect", "poisoned", "assert", "unreachable", "panic", "indexing"]
ignore_error_types = ["std::sync::PoisonError"]
"#,
        )
        .unwrap();
        let (_, options) = super::rule_tables(&file.rules).unwrap();
        assert_eq!(
            options.panic_reachable_from_pub.allow,
            vec![
                super::AllowPanic::Expect,
                super::AllowPanic::Poisoned,
                super::AllowPanic::Assert,
                super::AllowPanic::Unreachable,
                super::AllowPanic::Panic,
                super::AllowPanic::Indexing,
            ]
        );
        assert_eq!(
            options.panic_reachable_from_pub.ignore_error_types,
            vec!["std::sync::PoisonError"]
        );

        for invalid in ["unwrap", "macro", "call", "todo", "not-a-kind"] {
            let bad: File = toml::from_str(&format!(
                "[rules.panic-reachable-from-pub]\nallow = [\"{invalid}\"]\n"
            ))
            .unwrap();
            assert!(
                super::rule_tables(&bad.rules).is_err(),
                "`{invalid}` should be rejected"
            );
        }
    }
}
