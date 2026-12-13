use std::path::PathBuf;

use crate::diagnostic::{Error, Lint};

pub const USAGE: &str = "usage: korsai [check] [<workspace>] [--target <triple>] [-F, --features <features>]
       [--all-features] [--no-default-features] [--exclude <package>]
       [--ignore <lint>] [--json]
       korsai setup [--target <triple>]

Runs the architecture and anti-slop lints (module-cycle, tangle, field-leak,
shallow-module, wide-directory, long-file, time-in-test, silent-error,
blocking-in-async, stringly-error, single-impl-trait, unwired-code) on the
Cargo workspace at <workspace>, the current directory by default. Names and
types are resolved by rustc in one configuration: the host target, or --target,
with the features Cargo enables.";

#[derive(Debug, Default)]
pub struct Configuration {
    pub root: PathBuf,
    pub target: Option<String>,
    pub features: Vec<String>,
    pub all_features: bool,
    pub no_default_features: bool,
    pub exclude: Vec<String>,
    pub json: bool,
    pub ignored: Vec<Lint>,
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
/// lint name or a second workspace path.
pub fn parse(arguments: impl IntoIterator<Item = String>) -> Result<(Request, Configuration), Error> {
    let mut configuration = Configuration {
        root: PathBuf::from("."),
        ..Configuration::default()
    };
    let mut arguments = arguments.into_iter();
    let mut root = None;
    let mut setup = false;
    while let Some(argument) = arguments.next() {
        let (flag, inline) = match argument.split_once('=') {
            Some((flag, value)) if flag.starts_with('-') => (flag.to_owned(), Some(value.to_owned())),
            _ => (argument.clone(), None),
        };
        let mut value = |name: &str| {
            inline
                .clone()
                .or_else(|| arguments.next())
                .ok_or_else(|| format!("{name} needs a value"))
        };
        match flag.as_str() {
            "-h" | "--help" => return Ok((Request::Help, configuration)),
            "-V" | "--version" => return Ok((Request::Version, configuration)),
            "setup" if root.is_none() && !setup => setup = true,
            "--json" => configuration.json = true,
            "--all-features" => configuration.all_features = true,
            "--no-default-features" => configuration.no_default_features = true,
            "--target" => configuration.target = Some(value("--target")?),
            "-F" | "--features" => configuration.features.extend(
                value("--features")?
                    .split([',', ' '])
                    .filter(|feature| !feature.is_empty())
                    .map(str::to_owned),
            ),
            "--exclude" => configuration.exclude.extend(
                value("--exclude")?
                    .split(',')
                    .filter(|package| !package.is_empty())
                    .map(str::to_owned),
            ),
            "--ignore" => {
                for name in value("--ignore")?.split(',').filter(|name| !name.is_empty()) {
                    let lint = Lint::parse(name).ok_or_else(|| format!("unknown lint `{name}`"))?;
                    configuration.ignored.push(lint);
                }
            }
            _ if flag.starts_with('-') => return Err(Error::new(format!("unknown option `{flag}`"))),
            _ if root.is_none() => root = Some(PathBuf::from(argument)),
            _ => return Err(Error::new(format!("unexpected argument `{argument}`"))),
        }
    }
    if setup {
        if let Some(root) = root {
            return Err(Error::new(format!("unexpected argument `{}`", root.display())));
        }
        return Ok((Request::Setup, configuration));
    }
    if let Some(root) = root {
        configuration.root = root;
    }
    Ok((Request::Run, configuration))
}
