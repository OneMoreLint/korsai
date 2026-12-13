//! Errors rebuilt from their text in `Err` branches, through methods that give back an
//! error, and through foreign constructors.

use std::fmt;
use std::fs;
use std::io;
use std::path::Path;

use anyhow::{anyhow, bail};

#[derive(Debug)]
pub enum AppError {
    Io(io::Error),
    Parse(String),
}

impl fmt::Display for AppError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            AppError::Io(e) => write!(f, "io: {e}"),
            AppError::Parse(m) => write!(f, "parse: {m}"),
        }
    }
}

impl std::error::Error for AppError {}

/// An error that wraps another and gives it back.
#[derive(Debug)]
pub struct AtPath {
    path: String,
    inner: io::Error,
}

impl AtPath {
    pub fn path(&self) -> &str {
        &self.path
    }

    pub fn into_inner(self) -> io::Error {
        self.inner
    }
}

impl fmt::Display for AtPath {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}: {}", self.path, self.inner)
    }
}

impl std::error::Error for AtPath {}

fn read_at(path: &Path) -> Result<String, AtPath> {
    fs::read_to_string(path).map_err(|inner| AtPath { path: path.display().to_string(), inner })
}

// ---- reported ----

pub fn arm_anyhow(path: &Path) -> anyhow::Result<String> {
    match fs::read_to_string(path) {
        Ok(text) => Ok(text),
        Err(e) => Err(anyhow!("read: {e}")),
    }
}

pub fn arm_return(path: &Path) -> Result<usize, AppError> {
    let text = match fs::read_to_string(path) {
        Ok(text) => text,
        Err(e) => return Err(AppError::Parse(e.to_string())),
    };
    Ok(text.len())
}

pub fn arm_bail(path: &Path) -> anyhow::Result<String> {
    match fs::read_to_string(path) {
        Ok(text) => Ok(text),
        Err(e) => bail!("read {}: {e}", path.display()),
    }
}

/// Printing the error beside the conversion does not keep it.
pub fn arm_prints(path: &Path) -> Result<String, AppError> {
    match fs::read_to_string(path) {
        Ok(text) => Ok(text),
        Err(e) => {
            eprintln!("read: {e}");
            Err(AppError::Parse(e.to_string()))
        }
    }
}

pub fn if_let_err(path: &Path) -> anyhow::Result<()> {
    if let Err(e) = fs::remove_file(path) {
        return Err(anyhow!("remove {}: {e}", path.display()));
    }
    Ok(())
}

/// `into_inner()` gives back an error, which is then formatted.
pub fn method_result(path: &Path) -> anyhow::Result<String> {
    read_at(path).map_err(|e| {
        let at = e.path().to_owned();
        anyhow!("at {at}: {}", e.into_inner())
    })
}

/// `Kind::custom(e)` would have kept it.
pub fn foreign_custom(path: &Path) -> Result<String, foreign::Failure> {
    fs::read_to_string(path).map_err(|e| foreign::Kind::custom_str(&format!("read {}: {e}", path.display())))
}

/// `Wrapped::new(e)` would have kept it.
pub fn foreign_into(path: &Path) -> Result<String, foreign::Wrapped> {
    fs::read_to_string(path).map_err(|e| foreign::Wrapped::message(e.to_string()))
}

// ---- not reported ----

pub fn arm_keeps(path: &Path) -> Result<String, AppError> {
    match fs::read_to_string(path) {
        Ok(text) => Ok(text),
        Err(e) => Err(AppError::Io(e)),
    }
}

/// No `Err(..)` is built from the text.
pub fn arm_prints_only(path: &Path) -> anyhow::Result<String> {
    match fs::read_to_string(path) {
        Ok(text) => Ok(text),
        Err(e) => {
            eprintln!("read: {e}");
            Ok(String::new())
        }
    }
}

pub fn arm_records(path: &Path, failures: &mut Vec<String>) -> anyhow::Result<usize> {
    match fs::read_to_string(path) {
        Ok(text) => Ok(text.len()),
        Err(e) => {
            failures.push(e.to_string());
            Ok(0)
        }
    }
}

/// A `String` target has no room for a source.
pub fn arm_text_target(path: &Path) -> Result<String, String> {
    match fs::read_to_string(path) {
        Ok(text) => Ok(text),
        Err(e) => Err(e.to_string()),
    }
}

pub fn arm_explained(path: &Path) -> anyhow::Result<String> {
    match fs::read_to_string(path) {
        Ok(text) => Ok(text),
        Err(e) => {
            // Shown to the user as is; the io::Error is intentionally dropped.
            Err(anyhow!("read: {e}"))
        }
    }
}

/// `{e:#}` of an `anyhow::Error` renders its whole chain.
pub fn arm_renders_chain(value: anyhow::Result<u8>) -> anyhow::Result<u8> {
    match value {
        Ok(v) => Ok(v),
        Err(e) => bail!("value: {e:#}"),
    }
}

/// Only data read off the error is used.
pub fn method_inspects(path: &Path) -> Result<String, AppError> {
    read_at(path).map_err(|e| AppError::Parse(e.path().to_owned()))
}

fn redact(text: &str) -> String {
    text.replace("secret", "***")
}

/// The text is worked on (secrets removed) before it becomes the error.
pub fn redacted(path: &Path) -> anyhow::Result<String> {
    fs::read_to_string(path).map_err(|e| anyhow!("read: {}", redact(&e.to_string())))
}

/// `Text` has no constructor taking an error: only text can travel.
pub fn foreign_text_only(path: &Path) -> Result<String, foreign::Text> {
    fs::read_to_string(path).map_err(|e| foreign::Text::from_message(&format!("read: {e}")))
}
