use std::io::IsTerminal;
use std::path::PathBuf;

use crate::diagnostic::{Error, Lint};
use crate::rules::{Profile, parse_profile, parse_rule};

pub const USAGE: &str = "usage: korsai [check] [<workspace>] [options]
       korsai fix [<workspace>] [options] [--dry-run] [--allow-dirty]
       korsai setup [--target <triple>]

Lints the Cargo workspace at <workspace>, the current directory by default.
Names and types are resolved by rustc in one configuration: the host target,
or --target, with the features Cargo enables.

Rule selection:
  --profile <profiles>     slop, architecture or all (default); repeat or
                           separate with commas
  --only <rules>           run exactly these rules
  --ignore <rules>         skip these rules

  slop:          silent-error, stringly-error, blocking-in-async, unwired-code,
                 single-impl-trait, time-in-test, error-source-erasure,
                 detached-fallible-task, held-across-await, fake-implementation,
                 inert-config-field, test-only-api, stringly-matched-error,
                 duplicate-body
  architecture:  tangle, module-cycle, pass-through-layer, field-leak,
                 wide-directory, long-file, log-and-swallow,
                 impl-away-from-type, accessor-beside-pub-field,
                 synonym-function, shim-reexport, pub-without-workspace-user,
                 dependency-for-one-item, bool-literal-argument,
                 tuple-return-indexed, forwarding-wrapper,
                 panic-reachable-from-pub, single-instantiation-generic,
                 untyped-json

  [workspace.metadata.korsai] in the root Cargo.toml sets the same choices;
  flags override it.

Findings:
  --baseline <file>        hide findings recorded in <file>, report new ones
  --write-baseline <file>  record the current findings in <file> and pass
  --format <format>        text (default), json or sarif
  --json                   same as --format json
  --color <when>           auto (default: on a terminal, unless NO_COLOR is
                           set), always or never; colors text output

Build:
  --target <triple>  -F, --features <features>  --all-features
  --no-default-features
  --exclude <packages>     leave these workspace packages out; repeat or
                           separate with commas

Fix:
  korsai fix               make the changes that findings of the selected rules
                           ask for where korsai can (pub-without-workspace-user,
                           accessor-beside-pub-field, unused unwired-code,
                           shim-reexport, synonym getters),
                           keep those with which the workspace still builds,
                           and count the findings left for a person
  --dry-run                only report what would change
  --allow-dirty            fix a work tree with uncommitted changes

Setup:
  korsai setup             install the pinned nightly toolchain via rustup
                           (not needed for a standalone bundle)
  --target <triple>        also install that target's standard library

Suppress a finding with a reason, above it or at the end of its line:
  // korsai-ignore[<rule>]: <reason>
  // korsai-ignore-file[<rule>]: <reason>    for the whole file";

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum Format {
    #[default]
    Text,
    Json,
    Sarif,
}

/// Whether text output carries ANSI colors.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum Color {
    /// Colors when standard output is a terminal and `NO_COLOR` is unset or empty.
    #[default]
    Auto,
    Always,
    Never,
}

impl Color {
    #[must_use]
    pub fn enabled(self) -> bool {
        match self {
            Color::Always => true,
            Color::Never => false,
            Color::Auto => {
                std::io::stdout().is_terminal()
                    && std::env::var_os("NO_COLOR").is_none_or(|value| value.is_empty())
            }
        }
    }
}

#[derive(Debug, Default)]
pub struct Configuration {
    pub root: PathBuf,
    pub target: Option<String>,
    pub features: Vec<String>,
    pub all_features: bool,
    pub no_default_features: bool,
    pub exclude: Vec<String>,
    pub format: Format,
    pub color: Color,
    /// Profiles chosen on the command line; they replace the settings' choice.
    pub profiles: Vec<Profile>,
    /// Rules chosen with `--only`; they replace every other selection.
    pub only: Vec<Lint>,
    pub ignored: Vec<Lint>,
    pub baseline: Option<PathBuf>,
    pub write_baseline: Option<PathBuf>,
}

/// The options of `korsai fix`.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct Fixing {
    /// `--dry-run`: report the fixes, then put the files back.
    pub dry_run: bool,
    /// `--allow-dirty`: fix a work tree with uncommitted changes.
    pub allow_dirty: bool,
}

#[derive(Debug, PartialEq, Eq)]
pub enum Request {
    Run,
    Fix(Fixing),
    Setup,
    Help,
    Version,
}

/// Reads the command line arguments that follow the program name.
///
/// # Errors
///
/// Returns a message for an unknown flag, a flag without its value, an unknown
/// rule, profile or format, a workspace path that does not exist or a second
/// workspace path.
pub fn parse(
    arguments: impl IntoIterator<Item = String>,
) -> Result<(Request, Configuration), Error> {
    let mut configuration = Configuration {
        root: PathBuf::from("."),
        ..Configuration::default()
    };
    let mut arguments = arguments.into_iter();
    let mut root = None;
    let mut setup = false;
    let mut fix: Option<Fixing> = None;
    while let Some(argument) = arguments.next() {
        let (flag, inline) = match argument.split_once('=') {
            Some((flag, value)) if flag.starts_with('-') => (flag, Some(value)),
            _ => (argument.as_str(), None),
        };
        let mut value = |name: &str| {
            inline
                .map(str::to_owned)
                .or_else(|| arguments.next())
                .ok_or_else(|| format!("{name} needs a value"))
        };
        match flag {
            "-h" | "--help" => return Ok((Request::Help, configuration)),
            "-V" | "--version" => return Ok((Request::Version, configuration)),
            "setup" if root.is_none() && !setup && fix.is_none() => setup = true,
            "fix" if root.is_none() && !setup && fix.is_none() => fix = Some(Fixing::default()),
            "--dry-run" if let Some(fix) = &mut fix => fix.dry_run = true,
            "--allow-dirty" if let Some(fix) = &mut fix => fix.allow_dirty = true,
            "--json" => configuration.format = Format::Json,
            "--format" => configuration.format = parse_format(&value("--format")?)?,
            "--color" => configuration.color = parse_color(&value("--color")?)?,
            "--profile" => {
                for name in names(&value("--profile")?) {
                    configuration.profiles.extend(parse_profile(name)?);
                }
            }
            "--only" => {
                for name in names(&value("--only")?) {
                    configuration.only.push(parse_rule(name)?);
                }
            }
            "--baseline" => configuration.baseline = Some(PathBuf::from(value("--baseline")?)),
            "--write-baseline" => {
                configuration.write_baseline = Some(PathBuf::from(value("--write-baseline")?));
            }
            "--all-features" => configuration.all_features = true,
            "--no-default-features" => configuration.no_default_features = true,
            "--target" => configuration.target = Some(value("--target")?),
            "-F" | "--features" => configuration.features.extend(
                value("--features")?
                    .split([',', ' '])
                    .filter(|feature| !feature.is_empty())
                    .map(str::to_owned),
            ),
            "--exclude" => configuration
                .exclude
                .extend(names(&value("--exclude")?).map(str::to_owned)),
            "--ignore" => {
                for name in names(&value("--ignore")?) {
                    configuration.ignored.push(parse_rule(name)?);
                }
            }
            _ if flag.starts_with('-') => {
                return Err(Error::new(format!("unknown option `{flag}`")));
            }
            _ if setup => return Err(Error::new(format!("unexpected argument `{argument}`"))),
            _ if root.is_none() => {
                let path = PathBuf::from(&argument);
                if !path.exists() {
                    return Err(Error::new(format!("unknown command or path `{argument}`")));
                }
                root = Some(path);
            }
            _ => return Err(Error::new(format!("unexpected argument `{argument}`"))),
        }
    }
    if setup {
        return Ok((Request::Setup, configuration));
    }
    if fix.is_some() && configuration.write_baseline.is_some() {
        return Err(Error::new("`korsai fix` does not write a baseline"));
    }
    if let Some(root) = root {
        configuration.root = root;
    }
    Ok((fix.map_or(Request::Run, Request::Fix), configuration))
}

fn parse_format(name: &str) -> Result<Format, Error> {
    match name {
        "text" => Ok(Format::Text),
        "json" => Ok(Format::Json),
        "sarif" => Ok(Format::Sarif),
        other => Err(Error::new(format!(
            "unknown format `{other}` (known formats: text, json, sarif)"
        ))),
    }
}

fn parse_color(name: &str) -> Result<Color, Error> {
    match name {
        "auto" => Ok(Color::Auto),
        "always" => Ok(Color::Always),
        "never" => Ok(Color::Never),
        other => Err(Error::new(format!(
            "unknown color mode `{other}` (known modes: auto, always, never)"
        ))),
    }
}

fn names(list: &str) -> impl Iterator<Item = &str> {
    list.split(',')
        .map(str::trim)
        .filter(|name| !name.is_empty())
}
