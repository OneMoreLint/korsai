use std::path::PathBuf;

use crate::diagnostic::{Error, Lint};
use crate::rules::{Profile, parse_profile, parse_rule};

pub const USAGE: &str = "usage: korsai [check] [<workspace>] [options]
       korsai setup [--target <triple>]

Lints the Cargo workspace at <workspace>, the current directory by default.
Names and types are resolved by rustc in one configuration: the host target,
or --target, with the features Cargo enables.

Rule selection:
  --profile <profiles>     slop (default), architecture or all; repeat or
                           separate with commas
  --only <rules>           run exactly these rules
  --ignore <rules>         skip these rules

  slop:          silent-error, stringly-error, blocking-in-async, unwired-code,
                 single-impl-trait, time-in-test, error-source-erasure,
                 detached-fallible-task, fake-implementation, inert-config-field
  architecture:  tangle, module-cycle, pass-through-layer, field-leak,
                 wide-directory, long-file, log-and-swallow

  korsai.toml at the workspace root sets the same choices; flags override it.

Findings:
  --baseline <file>        hide findings recorded in <file>, report new ones
  --write-baseline <file>  record the current findings in <file> and pass
  --format <format>        text (default), json or sarif
  --json                   same as --format json

Build:
  --target <triple>  -F, --features <features>  --all-features
  --no-default-features
  --exclude <packages>     leave these workspace packages out; repeat or
                           separate with commas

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

#[derive(Debug, Default)]
pub struct Configuration {
    pub root: PathBuf,
    pub target: Option<String>,
    pub features: Vec<String>,
    pub all_features: bool,
    pub no_default_features: bool,
    pub exclude: Vec<String>,
    pub format: Format,
    /// Profiles chosen on the command line; they replace korsai.toml's choice.
    pub profiles: Vec<Profile>,
    /// Rules chosen with `--only`; they replace every other selection.
    pub only: Vec<Lint>,
    pub ignored: Vec<Lint>,
    /// Profiles to run when neither the command line nor korsai.toml chooses;
    /// empty runs every rule. `parse` sets it to `slop`.
    pub default_profiles: Vec<Profile>,
    pub baseline: Option<PathBuf>,
    pub write_baseline: Option<PathBuf>,
}

#[derive(Debug, PartialEq, Eq)]
pub enum Request {
    Run,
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
        default_profiles: vec![Profile::Slop],
        ..Configuration::default()
    };
    let mut arguments = arguments.into_iter();
    let mut root = None;
    let mut setup = false;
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
            "setup" if root.is_none() && !setup => setup = true,
            "--json" => configuration.format = Format::Json,
            "--format" => {
                configuration.format = match value("--format")?.as_str() {
                    "text" => Format::Text,
                    "json" => Format::Json,
                    "sarif" => Format::Sarif,
                    other => {
                        return Err(Error::new(format!(
                            "unknown format `{other}` (known formats: text, json, sarif)"
                        )));
                    }
                }
            }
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
    if let Some(root) = root {
        configuration.root = root;
    }
    Ok((Request::Run, configuration))
}

fn names(list: &str) -> impl Iterator<Item = &str> {
    list.split(',')
        .map(str::trim)
        .filter(|name| !name.is_empty())
}
