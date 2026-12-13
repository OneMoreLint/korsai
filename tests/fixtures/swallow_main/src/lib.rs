//! Logged errors judged by what the swallowed call is to its function.

use std::fmt;
use std::fs;
use std::path::Path;

use anyhow::Result;
use log::{error, warn};

// ---- reported ----

/// A `match` nested in a `match` arm: its tail is what the function returns.
pub fn nested_arm(path: &Path, cached: bool) -> Result<usize> {
    match cached {
        true => Ok(0),
        false => match fs::read_to_string(path) {
            Ok(text) => Ok(text.len()),
            Err(e) => {
                warn!("unreadable: {e}");
                Ok(0)
            }
        },
    }
}

/// Writes the state next to the log.
///
/// # Errors
///
/// When the directory cannot be created.
pub fn errors_section(dir: &Path) -> Result<()> {
    fs::create_dir_all(dir)?;
    if let Err(e) = fs::write(dir.join("state"), "state") {
        error!("state not written: {e}");
    }
    Ok(())
}

pub struct Feeds {
    pub synced_at: u64,
}

impl Feeds {
    /// The last fallible step before `Ok(())`; the bookkeeping after it says it is done.
    pub fn sync(&mut self, dir: &Path, at: u64) -> Result<()> {
        fs::create_dir_all(dir)?;
        if let Err(e) = fs::write(dir.join("feeds"), "feeds") {
            warn!("feeds not written: {e}");
        }
        self.synced_at = at;
        Ok(())
    }
}

pub fn logged_default(path: &Path) -> Result<usize> {
    let text = fs::read_to_string(path).map_err(|e| warn!("unreadable: {e}")).unwrap_or_default();
    Ok(text.len())
}

pub fn logged_fallback(path: &Path) -> Result<usize> {
    let text = fs::read_to_string(path).unwrap_or_else(|_| {
        warn!("unreadable");
        String::new()
    });
    Ok(text.len())
}

pub fn logged_ok_statement(path: &Path) -> Result<()> {
    fs::remove_file(path).inspect_err(|e| warn!("not removed: {e}")).ok();
    Ok(())
}

/// `?` on the result of `or_else` itself is no further work.
pub fn or_else_then_question(path: &Path) -> Result<usize> {
    let text = fs::read_to_string(path).or_else(|e| {
        warn!("unreadable: {e}");
        Ok::<String, std::io::Error>(String::from("fallback"))
    })?;
    Ok(text.len())
}

// ---- not reported ----

#[derive(Debug)]
pub enum Failure {
    Missing,
}

impl fmt::Display for Failure {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("missing")
    }
}

impl std::error::Error for Failure {}

/// The nested arm raises a failure of its own.
pub fn nested_arm_reraises(path: &Path, cached: bool) -> std::result::Result<usize, Failure> {
    match cached {
        true => Ok(0),
        false => match fs::read_to_string(path) {
            Ok(text) => Ok(text.len()),
            Err(e) => {
                warn!("unreadable: {e}");
                Err(Failure::Missing)
            }
        },
    }
}

/// `Option` has no room for the error.
pub fn option_fallback(path: &Path) -> Option<String> {
    match fs::read_to_string(path) {
        Ok(text) => Some(text),
        Err(e) => {
            warn!("unreadable: {e}");
            Some(String::new())
        }
    }
}

pub fn comment_in_branch(path: &Path) -> Result<()> {
    if let Err(e) = fs::write(path, "state") {
        // The next start writes it again.
        warn!("state not written: {e}");
    }
    Ok(())
}

pub fn comment_above_statement(path: &Path) -> Result<Option<String>> {
    // An unreadable cache is rebuilt by the caller.
    let cached = fs::read_to_string(path).map_err(|e| warn!("cache: {e}")).ok();
    Ok(cached)
}

/// The last saved state; a failed write keeps the one before.
pub fn documented(path: &Path) -> Result<()> {
    if let Err(e) = fs::write(path, "state") {
        warn!("state not written: {e}");
    }
    Ok(())
}

/// One step among others: more fallible work follows.
pub fn step_among_others(stale: &Path, input: &Path) -> Result<usize> {
    if let Err(e) = fs::remove_file(stale) {
        warn!("stale file kept: {e}");
    }
    let text = fs::read_to_string(input)?;
    Ok(text.len())
}

/// A step taken only when asked for.
pub fn optional_extra(path: &Path, extra: bool) -> Result<usize> {
    if extra {
        if let Err(e) = fs::write(path, "extra") {
            warn!("extra not written: {e}");
        }
    }
    Ok(1)
}

/// Read beside the main input, which is propagated after both were made.
pub fn read_beside(main: &Path, extra: &Path) -> Result<usize> {
    let (main, extra) = (fs::read_to_string(main), fs::read_to_string(extra));
    let mut text = main?;
    match extra {
        Ok(more) => text.push_str(&more),
        Err(e) => warn!("extra unreadable: {e}"),
    }
    Ok(text.len())
}

/// Logged at debug level: an expected outcome, for both rules.
pub fn debug_default(path: &Path) -> Result<usize> {
    let text = fs::read_to_string(path).map_err(|e| log::debug!("unreadable: {e}")).unwrap_or_default();
    Ok(text.len())
}

// ---- `silent-error`'s ----

pub fn silent_discard(path: &Path) -> Result<()> {
    let _ = fs::remove_file(path);
    Ok(())
}

pub fn silent_default(path: &Path) -> Result<usize> {
    let text = fs::read_to_string(path).unwrap_or_else(|_| String::new());
    Ok(text.len())
}
