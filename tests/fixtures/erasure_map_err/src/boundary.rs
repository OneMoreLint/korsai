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

/// Replaces the error with a fixed variant, never looking at it.
pub fn not_found(path: &Path) -> Result<String, AppError> {
    fs::read_to_string(path).map_err(|_| AppError::NotFound)
}
