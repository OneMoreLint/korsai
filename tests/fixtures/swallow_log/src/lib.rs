//! Errors handled only by logging them, in the style coding agents write.

use std::collections::HashMap;
use std::fs;
use std::path::Path;

use anyhow::{Context, Result};
use log::{error, info, warn};

pub mod handlers;

#[derive(Debug, Default, Clone)]
pub struct Config {
    pub name: String,
    pub retries: u32,
}

fn parse(text: &str) -> Result<Config> {
    let mut config = Config::default();
    config.name = text.trim().to_owned();
    Ok(config)
}

// ---- reported ----

/// The classic: log, then report success.
pub fn sync_state(path: &Path) -> Result<()> {
    match fs::read_to_string(path) {
        Ok(text) => info!("loaded {} bytes", text.len()),
        Err(e) => {
            warn!("failed to read state from {}: {e}", path.display());
        }
    }
    Ok(())
}

pub fn save_state(path: &Path, state: &str) -> Result<()> {
    if let Err(e) = fs::write(path, state) {
        error!("could not persist state: {e}");
    }
    Ok(())
}

pub fn load_config(path: &Path) -> Result<Config> {
    let text = match fs::read_to_string(path) {
        Ok(text) => text,
        Err(err) => {
            warn!("config missing, using defaults: {err}");
            return Ok(Config::default());
        }
    };
    parse(&text)
}

pub fn read_settings(path: &Path) -> Result<HashMap<String, String>> {
    let text = fs::read_to_string(path).unwrap_or_else(|e| {
        eprintln!("settings unreadable: {e}");
        String::new()
    });
    Ok(text
        .lines()
        .filter_map(|line| line.split_once('='))
        .map(|(k, v)| (k.to_owned(), v.to_owned()))
        .collect())
}

pub fn cached_names(path: &Path) -> Result<Vec<String>> {
    let names = fs::read_to_string(path)
        .inspect_err(|e| tracing::warn!(error = %e, "cache read failed"))
        .ok();
    Ok(names.map(|text| text.lines().map(str::to_owned).collect()).unwrap_or_default())
}

pub fn retries(path: &Path) -> Result<u32> {
    let Ok(text) = fs::read_to_string(path) else {
        log::warn!("no retries file");
        return Ok(3);
    };
    Ok(text.trim().len() as u32)
}

pub fn token(path: &Path) -> Option<String> {
    match fs::read_to_string(path) {
        Ok(token) => Some(token),
        Err(e) => {
            tracing::error!("token unreadable: {e}");
            Some(String::new())
        }
    }
}

pub fn or_else_default(path: &Path) -> Result<String> {
    fs::read_to_string(path).or_else(|e| {
        warn!("falling back: {e}");
        Ok(String::from("fallback"))
    })
}

pub fn if_let_ok_else(path: &Path) -> Result<usize> {
    let mut total = 0;
    if let Ok(text) = fs::read_to_string(path) {
        total += text.len();
    } else {
        warn!("could not read {}", path.display());
    }
    Ok(total)
}

pub async fn async_refresh(path: &Path) -> Result<()> {
    if let Err(e) = fs::remove_file(path) {
        warn!("stale lock not removed: {e}");
    }
    Ok(())
}

// ---- not reported ----

/// Logs, then propagates.
pub fn logs_and_propagates(path: &Path) -> Result<String> {
    match fs::read_to_string(path) {
        Ok(text) => Ok(text),
        Err(e) => {
            error!("read failed: {e}");
            Err(e.into())
        }
    }
}

pub fn logs_and_question_mark(path: &Path) -> Result<String> {
    let text = fs::read_to_string(path)
        .inspect_err(|e| error!("read failed: {e}"))
        .context("reading the file")?;
    Ok(text)
}

/// A `()` function cannot propagate.
pub fn fire_and_forget(path: &Path) {
    if let Err(e) = fs::remove_file(path) {
        warn!("cleanup failed: {e}");
    }
}

pub struct TempDir(pub std::path::PathBuf);

impl Drop for TempDir {
    fn drop(&mut self) {
        if let Err(e) = fs::remove_dir_all(&self.0) {
            warn!("temp dir not removed: {e}");
        }
    }
}

/// A callback with a fixed `()` signature.
pub fn each_file(paths: &[&Path]) -> Result<()> {
    paths.iter().for_each(|path| {
        if let Err(e) = fs::remove_file(path) {
            warn!("skip {}: {e}", path.display());
        }
    });
    Ok(())
}

/// Logs and moves on to the next item.
pub fn batch(paths: &[&Path]) -> Result<usize> {
    let mut done = 0;
    for path in paths {
        match fs::read_to_string(path) {
            Ok(_) => done += 1,
            Err(e) => {
                warn!("skipping {}: {e}", path.display());
                continue;
            }
        }
    }
    Ok(done)
}

/// Retry loop: logs, waits, retries.
pub fn retry(path: &Path) -> Result<String> {
    let mut attempts = 0;
    loop {
        match fs::read_to_string(path) {
            Ok(text) => return Ok(text),
            Err(e) if attempts < 3 => {
                attempts += 1;
                warn!("retrying after {e}");
            }
            Err(e) => return Err(e.into()),
        }
    }
}

pub fn retry_with_sleep(path: &Path) -> Result<String> {
    loop {
        match fs::read_to_string(path) {
            Ok(text) => return Ok(text),
            Err(e) => {
                warn!("retrying after {e}");
                std::thread::sleep(std::time::Duration::from_millis(10));
            }
        }
    }
}

/// Logs, then exits.
pub fn logs_then_exits(path: &Path) -> Result<String> {
    match fs::read_to_string(path) {
        Ok(text) => Ok(text),
        Err(e) => {
            eprintln!("fatal: {e}");
            std::process::exit(1);
        }
    }
}

/// Logs and returns `None`: the caller sees the failure.
pub fn logs_and_returns_none(path: &Path) -> Option<String> {
    match fs::read_to_string(path) {
        Ok(text) => Some(text),
        Err(e) => {
            warn!("read failed: {e}");
            None
        }
    }
}

/// Records the failure besides logging it.
pub fn logs_and_counts(path: &Path, failures: &mut u32) -> Result<()> {
    if let Err(e) = fs::remove_file(path) {
        warn!("remove failed: {e}");
        *failures += 1;
    }
    Ok(())
}

/// The intent is written down.
pub fn optional_cache(path: &Path) -> Result<()> {
    if let Err(e) = fs::remove_file(path) {
        // The cache is optional: a missing file is fine if it was never written.
        warn!("cache not removed: {e}");
    }
    Ok(())
}

pub fn best_effort(path: &Path) -> Result<()> {
    if let Err(e) = fs::remove_file(path) {
        // best effort
        warn!("cache not removed: {e}");
    }
    Ok(())
}

/// A channel send error only means the receiver is gone.
pub fn notify(tx: &std::sync::mpsc::Sender<u32>) -> Result<()> {
    if let Err(e) = tx.send(1) {
        warn!("receiver gone: {e}");
    }
    Ok(())
}

/// Not a logging macro: a local macro with the same name.
macro_rules! report {
    ($($arg:tt)*) => {
        let _ = format!($($arg)*);
    };
}

pub fn local_macro(path: &Path) -> Result<()> {
    if let Err(e) = fs::remove_file(path) {
        report!("remove failed: {e}");
    }
    Ok(())
}

/// A logged `.unwrap_or_else(|_| ..)`: this rule's, not the one for silent discards.
pub fn silent_error_territory(path: &Path) -> Result<String> {
    let text = fs::read_to_string(path).unwrap_or_else(|_| {
        warn!("unreadable");
        String::new()
    });
    Ok(text)
}

pub fn ok_statement(path: &Path) -> Result<()> {
    fs::remove_file(path).inspect_err(|e| warn!("remove failed: {e}")).ok();
    Ok(())
}

/// `main`-style: log before returning a failure exit code.
pub fn exit_code(path: &Path) -> std::process::ExitCode {
    if let Err(e) = fs::remove_file(path) {
        eprintln!("error: {e}");
        return std::process::ExitCode::FAILURE;
    }
    std::process::ExitCode::SUCCESS
}

/// Debug-level logging says the outcome is expected.
pub fn debug_level(path: &Path) -> Result<()> {
    if let Err(e) = fs::remove_file(path) {
        log::debug!("nothing to remove: {e}");
    }
    Ok(())
}

/// A `Result<_, &str>` reason used for control flow, not an error type.
fn reason(flag: bool) -> std::result::Result<u32, &'static str> {
    if flag { Ok(1) } else { Err("not now") }
}

pub fn control_flow_reason(flag: bool) -> Result<Option<u32>> {
    let value = match reason(flag) {
        Ok(v) => v,
        Err(why) => {
            warn!("skipped: {why}");
            return Ok(None);
        }
    };
    Ok(Some(value))
}

/// An `Option` function whose value is the fallback: `None` already is the failure.
pub fn optional_text(path: &Path) -> Option<String> {
    fs::read_to_string(path).map(Some).unwrap_or_else(|e| {
        warn!("unreadable: {e}");
        None
    })
}

/// The success path returns; the error falls through to the fallback below.
pub fn with_fallback(primary: &Path, secondary: &Path) -> Result<String> {
    match fs::read_to_string(primary) {
        Ok(text) => return Ok(text),
        Err(e) => warn!("primary unreadable, trying the secondary: {e}"),
    }
    Ok(fs::read_to_string(secondary)?)
}

/// A value for one iteration of an event loop.
pub fn event_loop(paths: &[&Path]) -> Result<usize> {
    let mut sizes = 0;
    for path in paths {
        let size = fs::read_to_string(path).map(|t| t.len()).unwrap_or_else(|e| {
            warn!("skip {}: {e}", path.display());
            0
        });
        sizes += size;
    }
    Ok(sizes)
}

/// The failure goes on as data.
pub fn failure_as_data(path: &Path) -> Result<(Option<String>, std::result::Result<(), String>)> {
    match fs::read_to_string(path) {
        Ok(text) => Ok((Some(text), Ok(()))),
        Err(e) => {
            warn!("read failed: {e}");
            return Ok((None, Err(e.to_string())));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn in_test(path: &Path) -> Result<()> {
        if let Err(e) = fs::remove_file(path) {
            warn!("{e}");
        }
        Ok(())
    }

    #[test]
    fn runs() {
        assert!(in_test(Path::new("/nonexistent")).is_ok());
    }
}
