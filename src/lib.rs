mod config;
mod diagnostic;
mod facts;
mod graph;
mod lints;
mod output;
pub mod wire;

pub use config::{Configuration, Request, USAGE, parse};
pub use diagnostic::{Diagnostic, Error, Lint, Location};

/// Analyzes the workspace at `configuration.root` via `rustc_driver` and runs every lint
/// that is not ignored.
///
/// # Errors
///
/// Returns an error when Cargo or `korsai-driver` cannot analyze the workspace.
pub fn run(configuration: &Configuration) -> Result<Vec<Diagnostic>, Error> {
    let program = facts::analyze(configuration)?;
    let mut diagnostics = lints::check(&program);
    diagnostics.retain(|diagnostic| !configuration.ignored.contains(&diagnostic.lint));
    Ok(diagnostics)
}

/// Ensures the pinned nightly `rustc-dev` toolchain is installed via `rustup`
/// when running outside a standalone bundle, plus the standard library for
/// `configuration.target` when one is given.
///
/// # Errors
///
/// Returns an error if `rustup` is unavailable or fails to install the toolchain,
/// or the target's standard library cannot be installed.
pub fn setup(configuration: &Configuration) -> Result<(), Error> {
    facts::setup(configuration.target.as_deref())
}

#[must_use]
pub fn render(configuration: &Configuration, diagnostics: &[Diagnostic]) -> String {
    if configuration.json {
        output::json(diagnostics)
    } else {
        output::text(diagnostics)
    }
}
