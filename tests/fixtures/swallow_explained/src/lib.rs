//! Discards that drop nothing, or that a comment above explains.

use std::fmt;
use std::fs;

use log::warn;

/// An error that cannot happen: the enum has no variants.
#[derive(Debug)]
pub enum Never {}

impl fmt::Display for Never {
    fn fmt(&self, _: &mut fmt::Formatter<'_>) -> fmt::Result {
        match *self {}
    }
}

impl std::error::Error for Never {}

pub struct Sink;

impl Sink {
    pub fn send(&mut self, value: u32) -> Result<u32, Never> {
        Ok(value)
    }
}

// ---- an error type without values: not reported ----

pub fn send_dropped(sink: &mut Sink) {
    let _ = sink.send(1);
}

pub fn send_logged(sink: &mut Sink) -> anyhow::Result<()> {
    if let Err(e) = sink.send(2) {
        warn!("send failed: {e}");
    }
    Ok(())
}

pub fn send_as_text(sink: &mut Sink) -> anyhow::Result<u32> {
    sink.send(3).map_err(|e| anyhow::anyhow!("send: {e}"))
}

// ---- the same with a real error: reported ----

pub fn write_dropped(path: &str) {
    let _ = fs::write(path, "x");
}

pub fn write_logged(path: &str) -> anyhow::Result<()> {
    if let Err(e) = fs::write(path, "x") {
        warn!("write failed: {e}");
    }
    Ok(())
}

pub fn read_as_text(path: &str) -> anyhow::Result<String> {
    fs::read_to_string(path).map_err(|e| anyhow::anyhow!("read: {e}"))
}

// ---- comments above the discard ----

pub fn explained_over_two_lines(path: &str) {
    // We don't really care if this fails, since that's only the case if someone else has
    // already removed it.
    let _ = fs::remove_file(path);
}

pub fn explained_with_an_adverb(path: &str) {
    // We do not really care whether the file was there.
    let _ = fs::remove_file(path);
}

pub fn explained_before_the_last_line(path: &str) {
    // Someone else may have written the file first, and that is harmless: the content
    // is the same.
    // See the module docs for the layout.
    let _ = fs::write(path, "x");
}

pub fn explained_above_a_blank_line(path: &str) {
    // Removing is best effort.

    let _ = fs::remove_file(path);
}

pub fn explained_above_other_code(path: &str) {
    // Removing is best effort.
    let target = path.trim();
    let _ = fs::remove_file(target);
}

pub fn explained_by_a_peer_that_is_gone(stream: &mut impl std::io::Write) {
    // A failed write means the host is gone; the reader thread reports that.
    let _ = stream.write_all(b"x");
}

pub fn described_without_a_reason(stream: &mut impl std::io::Write) {
    // Write the frame.
    let _ = stream.write_all(b"x");
}
