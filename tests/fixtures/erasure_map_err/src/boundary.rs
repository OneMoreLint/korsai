//! Conversions where only text survives, and `|_|` replacements.

use std::fs;
use std::path::Path;

use super::AppError;

/// A foreign error type built from a message: a serialization boundary.
pub struct WireError {
    pub message: String,
}

pub fn to_wire(path: &Path) -> Result<String, WireError> {
    fs::read_to_string(path).map_err(|e| WireError { message: e.to_string() })
}

/// Replaces the error with a fixed variant, never looking at it: left alone (on the corpus
/// these replaced low-information errors with a user-facing message, or kept secrets out).
pub fn not_found(path: &Path) -> Result<String, AppError> {
    fs::read_to_string(path).map_err(|_| AppError::NotFound)
}

/// `{e:#}` of an `anyhow::Error` renders its whole chain on purpose.
pub fn rendered_chain(value: anyhow::Result<u8>) -> Result<u8, AppError> {
    value.map_err(|e| AppError::Parse(format!("{e:#}")))
}

/// Not `Send`: `anyhow` could not hold it, only its text can travel.
#[derive(Debug)]
pub struct LocalError(pub std::rc::Rc<str>);

impl std::fmt::Display for LocalError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for LocalError {}

pub fn not_send(value: Result<u8, LocalError>) -> anyhow::Result<u8> {
    value.map_err(|e| anyhow::anyhow!("local: {e}"))
}

/// Borrows its input: not `'static`, so only text can travel.
#[derive(Debug)]
pub struct Borrowed<'a>(pub &'a str);

impl std::fmt::Display for Borrowed<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.0)
    }
}

impl std::error::Error for Borrowed<'_> {}

pub fn borrowed(value: Result<u8, Borrowed<'_>>) -> anyhow::Result<u8> {
    value.map_err(|e| anyhow::anyhow!("borrowed: {e}"))
}
