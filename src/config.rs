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

#[derive(Clone, Copy, PartialEq, Eq)]
enum Command {
    Check,
    Fix(Fixing),
    Setup,
}

/// Reads the command line arguments that follow the program name.
///
/// # Errors
///
/// Returns an error for an unknown flag, a flag without its value, a boolean flag
/// given a value, a non-setup flag under `korsai setup`, an unknown rule, profile
/// or format, a workspace path that does not exist, or a second workspace path.
pub fn parse(
    arguments: impl IntoIterator<Item = String>,
) -> Result<(Request, Configuration), Error> {
    let mut configuration = Configuration {
        root: PathBuf::from("."),
        ..Configuration::default()
    };
    let mut arguments = arguments.into_iter();
    let mut root = None;
    let mut command: Option<Command> = None;
    let mut non_setup_flag: Option<String> = None;
    while let Some(argument) = arguments.next() {
        let (flag, inline) = match argument.split_once('=') {
            Some((flag, value)) if flag.starts_with('-') => (flag, Some(value)),
            _ => (argument.as_str(), None),
        };
        match flag {
            "-h" | "--help" => {
                reject_value(flag, inline)?;
                return Ok((Request::Help, configuration));
            }
            "-V" | "--version" => {
                reject_value(flag, inline)?;
                return Ok((Request::Version, configuration));
            }
            "check" if root.is_none() && command.is_none() => command = Some(Command::Check),
            "setup" if root.is_none() && command.is_none() => {
                if let Some(bad) = &non_setup_flag {
                    return Err(Error::cli(format!(
                        "`{bad}` cannot be used with `korsai setup`"
                    )));
                }
                command = Some(Command::Setup);
            }
            "fix" if root.is_none() && command.is_none() => {
                command = Some(Command::Fix(Fixing::default()));
            }
            "--target" => {
                configuration.target = Some(take_value("--target", inline, &mut arguments)?);
            }
            _ if command == Some(Command::Setup) && flag.starts_with('-') => {
                return Err(Error::cli(format!(
                    "`{flag}` cannot be used with `korsai setup`"
                )));
            }
            "--dry-run" if let Some(Command::Fix(fix)) = &mut command => {
                reject_value(flag, inline)?;
                fix.dry_run = true;
            }
            "--allow-dirty" if let Some(Command::Fix(fix)) = &mut command => {
                reject_value(flag, inline)?;
                fix.allow_dirty = true;
            }
            _ if flag.starts_with('-') => {
                non_setup_flag.get_or_insert_with(|| flag.to_owned());
                parse_option(flag, inline, &mut arguments, &mut configuration)?;
            }
            _ if command == Some(Command::Setup) => {
                return Err(Error::cli(format!("unexpected argument `{argument}`")));
            }
            _ if root.is_none() => {
                let path = PathBuf::from(&argument);
                if !path.exists() {
                    return Err(Error::cli(format!("unknown command or path `{argument}`")));
                }
                root = Some(path);
            }
            _ => return Err(Error::cli(format!("unexpected argument `{argument}`"))),
        }
    }
    if command == Some(Command::Setup) {
        return Ok((Request::Setup, configuration));
    }
    if matches!(command, Some(Command::Fix(_))) && configuration.write_baseline.is_some() {
        return Err(Error::cli("`korsai fix` does not write a baseline"));
    }
    if let Some(root) = root {
        configuration.root = root;
    }
    let request = match command {
        Some(Command::Fix(fixing)) => Request::Fix(fixing),
        Some(Command::Check) | None => Request::Run,
        Some(Command::Setup) => Request::Setup,
    };
    Ok((request, configuration))
}

fn reject_value(flag: &str, inline: Option<&str>) -> Result<(), Error> {
    if inline.is_some() {
        return Err(Error::cli(format!("`{flag}` does not take a value")));
    }
    Ok(())
}

fn take_value(
    name: &str,
    inline: Option<&str>,
    arguments: &mut impl Iterator<Item = String>,
) -> Result<String, Error> {
    inline
        .map(str::to_owned)
        .or_else(|| arguments.next())
        .ok_or_else(|| Error::cli(format!("{name} needs a value")))
}

fn parse_option(
    flag: &str,
    inline: Option<&str>,
    arguments: &mut impl Iterator<Item = String>,
    configuration: &mut Configuration,
) -> Result<(), Error> {
    match flag {
        "--json" => {
            reject_value(flag, inline)?;
            configuration.format = Format::Json;
        }
        "--format" => {
            configuration.format = parse_format(&take_value("--format", inline, arguments)?)?;
        }
        "--color" => {
            configuration.color = parse_color(&take_value("--color", inline, arguments)?)?;
        }
        "--profile" => {
            for name in names(&take_value("--profile", inline, arguments)?) {
                configuration
                    .profiles
                    .extend_from_slice(parse_profile(name)?);
            }
        }
        "--only" => {
            for name in names(&take_value("--only", inline, arguments)?) {
                configuration.only.push(parse_rule(name)?);
            }
        }
        "--baseline" => {
            configuration.baseline =
                Some(PathBuf::from(take_value("--baseline", inline, arguments)?));
        }
        "--write-baseline" => {
            configuration.write_baseline = Some(PathBuf::from(take_value(
                "--write-baseline",
                inline,
                arguments,
            )?));
        }
        "--all-features" => {
            reject_value(flag, inline)?;
            configuration.all_features = true;
        }
        "--no-default-features" => {
            reject_value(flag, inline)?;
            configuration.no_default_features = true;
        }
        "-F" | "--features" => {
            configuration.features.extend(
                take_value("--features", inline, arguments)?
                    .split([',', ' '])
                    .filter(|feature| !feature.is_empty())
                    .map(str::to_owned),
            );
        }
        "--exclude" => {
            configuration
                .exclude
                .extend(names(&take_value("--exclude", inline, arguments)?).map(str::to_owned));
        }
        "--ignore" => {
            for name in names(&take_value("--ignore", inline, arguments)?) {
                configuration.ignored.push(parse_rule(name)?);
            }
        }
        _ => return Err(Error::cli(format!("unknown option `{flag}`"))),
    }
    Ok(())
}

fn parse_format(name: &str) -> Result<Format, Error> {
    match name {
        "text" => Ok(Format::Text),
        "json" => Ok(Format::Json),
        "sarif" => Ok(Format::Sarif),
        other => Err(Error::cli(format!(
            "unknown format `{other}` (known formats: text, json, sarif)"
        ))),
    }
}

fn parse_color(name: &str) -> Result<Color, Error> {
    match name {
        "auto" => Ok(Color::Auto),
        "always" => Ok(Color::Always),
        "never" => Ok(Color::Never),
        other => Err(Error::cli(format!(
            "unknown color mode `{other}` (known modes: auto, always, never)"
        ))),
    }
}

fn names(list: &str) -> impl Iterator<Item = &str> {
    list.split(',')
        .map(str::trim)
        .filter(|name| !name.is_empty())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn args(list: &[&str]) -> Vec<String> {
        list.iter().map(|&s| s.to_owned()).collect()
    }

    #[test]
    fn check_subcommand_is_parsed_and_check_fix_is_rejected() {
        let (request, config) = parse(args(&["check", "."])).unwrap();
        assert_eq!(request, Request::Run);
        assert_eq!(config.root, PathBuf::from("."));

        let err = parse(args(&["check", "fix"])).unwrap_err();
        assert!(
            err.to_string().contains("unknown command or path `fix`"),
            "{err}"
        );
    }

    #[test]
    fn boolean_flags_reject_inline_values() {
        for bad in [
            vec!["fix", "--dry-run=false"],
            vec!["fix", "--allow-dirty=true"],
            vec!["--all-features=false"],
            vec!["--no-default-features=false"],
            vec!["--json=no"],
            vec!["--help=1"],
            vec!["--version=1"],
        ] {
            let err = parse(args(&bad)).unwrap_err();
            assert!(
                err.to_string().contains("does not take a value"),
                "{bad:?}: {err}"
            );
        }
    }

    #[test]
    fn setup_rejects_non_setup_flags() {
        for bad in [
            vec!["setup", "--json"],
            vec!["setup", "--profile", "slop"],
            vec!["setup", "--all-features"],
            vec!["--json", "setup"],
        ] {
            let err = parse(args(&bad)).unwrap_err();
            assert!(
                err.to_string()
                    .contains("cannot be used with `korsai setup`"),
                "{bad:?}: {err}"
            );
        }

        let (request, config) =
            parse(args(&["setup", "--target", "wasm32-unknown-unknown"])).unwrap();
        assert_eq!(request, Request::Setup);
        assert_eq!(config.target.as_deref(), Some("wasm32-unknown-unknown"));
    }
}
