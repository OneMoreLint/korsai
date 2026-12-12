mod config;
mod diagnostic;
mod facts;
mod graph;
mod lints;
mod load;
mod output;

pub use config::{Configuration, Request, USAGE, parse};
pub use diagnostic::{Diagnostic, Lint, Location};

/// Loads the workspace at `configuration.root` and runs every lint that is not ignored.
///
/// # Errors
///
/// Returns a message when Cargo or rust-analyzer cannot load the workspace.
pub fn run(configuration: &Configuration) -> Result<Vec<Diagnostic>, String> {
    let loaded = load::load(configuration)?;
    let program = facts::analyze(&loaded);
    let mut diagnostics = lints::check(&program);
    diagnostics.retain(|diagnostic| !configuration.ignored.contains(&diagnostic.lint));
    Ok(diagnostics)
}

#[must_use]
pub fn render(configuration: &Configuration, diagnostics: &[Diagnostic]) -> String {
    if configuration.json {
        output::json(diagnostics)
    } else {
        output::text(diagnostics)
    }
}
