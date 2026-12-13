//! A request handler and a spawned worker loop.

use std::path::Path;

use anyhow::Result;

pub struct Response {
    pub status: u16,
}

/// A handler that answers 200 although the work failed.
pub fn handle_upload(path: &Path, body: &[u8]) -> Result<Response> {
    if let Err(err) = std::fs::write(path, body) {
        tracing::error!(%err, "upload failed");
        return Ok(Response { status: 200 });
    }
    Ok(Response { status: 201 })
}

/// A worker's top loop: logs and keeps serving.
pub fn worker(jobs: std::sync::mpsc::Receiver<std::path::PathBuf>) {
    for job in jobs {
        if let Err(e) = std::fs::remove_file(&job) {
            tracing::warn!("job {} failed: {e}", job.display());
        }
    }
}

/// An event-loop iteration that returns `Result` but runs inside a loop.
pub fn pump(paths: &[&Path]) -> Result<()> {
    for path in paths {
        if let Err(e) = std::fs::remove_file(path) {
            tracing::warn!("{e}");
        }
    }
    Ok(())
}
