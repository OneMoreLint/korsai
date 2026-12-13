//! Baselines: a file of finding fingerprints that later runs hide, so a team
//! can adopt korsai on existing code and fail only on new findings.

use std::collections::BTreeSet;
use std::fs;
use std::path::Path;

use serde::{Deserialize, Serialize};

use crate::diagnostic::{Diagnostic, Error};

const VERSION: u32 = 1;

/// A stable identity for a finding: a hash of its rule and key, which name the
/// code involved and carry no line numbers.
#[must_use]
pub fn fingerprint(diagnostic: &Diagnostic) -> String {
    // FNV-1a, 64 bits: stable across platforms, Rust versions and runs.
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    let rule = diagnostic.lint.name();
    for byte in rule.bytes().chain([0]).chain(diagnostic.key.bytes()) {
        hash ^= u64::from(byte);
        hash = hash.wrapping_mul(0x0100_0000_01b3);
    }
    format!("{hash:016x}")
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct File {
    version: u32,
    findings: BTreeSet<Entry>,
}

#[derive(Serialize, Deserialize, PartialEq, Eq, PartialOrd, Ord)]
#[serde(deny_unknown_fields)]
struct Entry {
    rule: String,
    key: String,
    fingerprint: String,
}

/// Records the fingerprints of `diagnostics` in `path`, sorted by rule and key.
///
/// # Errors
///
/// Returns a message when the file cannot be written.
pub fn write(path: &Path, diagnostics: &[Diagnostic]) -> Result<(), Error> {
    let file = File {
        version: VERSION,
        findings: diagnostics
            .iter()
            .map(|diagnostic| Entry {
                rule: diagnostic.lint.name().to_owned(),
                key: diagnostic.key.clone(),
                fingerprint: fingerprint(diagnostic),
            })
            .collect(),
    };
    let mut text = serde_json::to_string_pretty(&file).map_err(|error| format!("cannot encode baseline: {error}"))?;
    text.push('\n');
    fs::write(path, text).map_err(|error| Error::new(format!("cannot write baseline {}: {error}", path.display())))
}

/// Reads the fingerprints recorded in `path`.
///
/// # Errors
///
/// Returns a message when the file cannot be read or is not a korsai baseline.
pub fn read(path: &Path) -> Result<BTreeSet<String>, Error> {
    let text = fs::read_to_string(path)
        .map_err(|error| format!("cannot read baseline {}: {error}", path.display()))?;
    let file: File = serde_json::from_str(&text)
        .map_err(|error| format!("{} is not a korsai baseline: {error}", path.display()))?;
    if file.version != VERSION {
        return Err(Error::new(format!(
            "{} has baseline version {}, this korsai reads version {VERSION}",
            path.display(),
            file.version
        )));
    }
    Ok(file.findings.into_iter().map(|entry| entry.fingerprint).collect())
}
