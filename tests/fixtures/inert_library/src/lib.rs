//! Settings shared by the services.

use serde::Deserialize;

/// Settings read from `settings.json`.
#[derive(Debug, Clone, Deserialize)]
pub struct Settings {
    pub name: String,
    /// Read by the services that use this library, not here.
    pub max_connections: u32,
}

/// Reads settings from JSON.
///
/// # Errors
///
/// Returns the parse error when `text` is not valid settings.
pub fn parse(text: &str) -> Result<Settings, serde_json::Error> {
    serde_json::from_str(text)
}

/// The settings' display name.
#[must_use]
pub fn name(settings: &Settings) -> &str {
    &settings.name
}
