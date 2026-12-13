//! korsai.toml at the workspace root, and the rule selection that the
//! command line and the file make together.

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Path, PathBuf};

use serde::Deserialize;

use crate::config::Configuration;
use crate::diagnostic::{Error, Lint};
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
    rules: BTreeMap<String, RuleTable>,
}

#[derive(Deserialize)]
#[serde(untagged)]
enum Names {
    One(String),
    Many(Vec<String>),
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RuleTable {
    enabled: bool,
}

/// What to run and what to drop, resolved from the command line and korsai.toml.
pub struct Settings {
    /// Directory holding the workspace's root `Cargo.toml`; diagnostic paths are
    /// relative to it.
    pub workspace: PathBuf,
    selected: BTreeSet<Lint>,
    exclude_paths: Vec<String>,
}

impl Settings {
    /// Reads korsai.toml, if the workspace has one, under `configuration`.
    ///
    /// # Errors
    ///
    /// Returns a message for an unreadable or malformed korsai.toml, an unknown
    /// key, rule or profile in it, or `profile` and `only` set together.
    pub fn load(configuration: &Configuration) -> Result<Settings, Error> {
        let workspace = workspace_root(&configuration.root);
        let path = workspace.join(FILE_NAME);
        let file = match fs::read_to_string(&path) {
            Ok(text) => toml::from_str::<File>(&text)
                .map_err(|error| format!("{}: {error}", path.display()))?,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => File::default(),
            Err(error) => return Err(Error::new(format!("cannot read {}: {error}", path.display()))),
        };
        let selected = select(configuration, &file).map_err(|error| format!("{}: {error}", path.display()))?;
        Ok(Settings {
            workspace,
            selected,
            exclude_paths: file.exclude_paths,
        })
    }

    #[must_use]
    pub fn selected(&self) -> &BTreeSet<Lint> {
        &self.selected
    }

    #[must_use]
    pub fn excluded(&self, file: &str) -> bool {
        self.exclude_paths.iter().any(|pattern| matches_path(pattern, file))
    }
}

fn select(configuration: &Configuration, file: &File) -> Result<BTreeSet<Lint>, Error> {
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
        (Some(only), None) => only.iter().map(|name| parse_rule(name)).collect::<Result<_, _>>()?,
        (None, Some(Names::One(name))) => in_profiles(&parse_profile(name)?),
        (None, Some(Names::Many(names))) => {
            let mut profiles = Vec::new();
            for name in names {
                profiles.extend(parse_profile(name)?);
            }
            in_profiles(&profiles)
        }
        (None, None) if configuration.default_profiles.is_empty() => RULES.iter().map(|rule| rule.lint).collect(),
        (None, None) => in_profiles(&configuration.default_profiles),
    };
    for (name, table) in &file.rules {
        let lint = parse_rule(name).map_err(|error| Error::new(format!("[rules.{name}]: {error}")))?;
        if table.enabled {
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

/// The nearest directory at or above `root` whose `Cargo.toml` declares
/// `[workspace]`, else `root`'s own directory.
fn workspace_root(root: &Path) -> PathBuf {
    let root = root.canonicalize().unwrap_or_else(|_| root.to_path_buf());
    let start = if root.is_file() {
        root.parent().map_or_else(|| root.clone(), Path::to_path_buf)
    } else {
        root
    };
    start
        .ancestors()
        .find(|dir| {
            fs::read_to_string(dir.join("Cargo.toml"))
                .ok()
                .and_then(|text| text.parse::<toml::Table>().ok())
                .is_some_and(|manifest| manifest.contains_key("workspace"))
        })
        .unwrap_or(&start)
        .to_path_buf()
}

/// Whether `path` or one of its ancestor directories matches the glob
/// `pattern`: `*` and `?` stay within one path segment, `**` spans any number.
fn matches_path(pattern: &str, path: &str) -> bool {
    let pattern: Vec<&str> = pattern.trim_matches('/').split('/').filter(|s| !s.is_empty()).collect();
    let path: Vec<&str> = path.split('/').collect();
    (1..=path.len()).any(|end| segments(&pattern, &path[..end]))
}

fn segments(pattern: &[&str], path: &[&str]) -> bool {
    match pattern.split_first() {
        None => path.is_empty(),
        Some((&"**", rest)) => (0..=path.len()).any(|skip| segments(rest, &path[skip..])),
        Some((first, rest)) => path
            .split_first()
            .is_some_and(|(segment, others)| glob(first.as_bytes(), segment.as_bytes()) && segments(rest, others)),
    }
}

fn glob(pattern: &[u8], text: &[u8]) -> bool {
    match pattern.split_first() {
        None => text.is_empty(),
        Some((b'*', rest)) => (0..=text.len()).any(|skip| glob(rest, &text[skip..])),
        Some((&expected, rest)) => text
            .split_first()
            .is_some_and(|(&actual, others)| (expected == b'?' || expected == actual) && glob(rest, others)),
    }
}

#[cfg(test)]
mod tests {
    use super::matches_path;

    #[test]
    fn globs_match_files_and_directories() {
        assert!(matches_path("src/generated", "src/generated/a.rs"));
        assert!(matches_path("src/generated/**", "src/generated/deep/a.rs"));
        assert!(matches_path("**/gen.rs", "crates/x/src/gen.rs"));
        assert!(matches_path("crates/*/src/legacy", "crates/app/src/legacy/old.rs"));
        assert!(matches_path("src/*.rs", "src/lib.rs"));
        assert!(matches_path("src/l?b.rs", "src/lib.rs"));
        assert!(!matches_path("src/*.rs", "src/net/mod.rs/x"));
        assert!(!matches_path("src/gen", "src/generated/a.rs"));
        assert!(!matches_path("*.rs", "src/lib.rs"));
    }
}
