use std::path::{Path, PathBuf};
use std::{fs, io};

/// `fs::canonicalize` in the form rustc and Cargo print paths: on Windows without the
/// `\\?\` prefix, so that the plan, the driver and Cargo's messages name a file alike.
///
/// # Errors
///
/// Fails like `fs::canonicalize` when the path does not exist.
pub fn canonicalize(path: &Path) -> io::Result<PathBuf> {
    let path = fs::canonicalize(path)?;
    if cfg!(windows)
        && let Some(plain) = path.to_str().and_then(without_verbatim_prefix)
    {
        return Ok(PathBuf::from(plain));
    }
    Ok(path)
}

/// `\\?\C:\dir` as `C:\dir` and `\\?\UNC\server\share` as `\\server\share`; other
/// verbatim paths (device paths) have no plain form.
fn without_verbatim_prefix(path: &str) -> Option<String> {
    let rest = path.strip_prefix(r"\\?\")?;
    if let Some(share) = rest.strip_prefix(r"UNC\") {
        return Some(format!(r"\\{share}"));
    }
    let mut chars = rest.chars();
    let drive = chars.next().is_some_and(|c| c.is_ascii_alphabetic()) && chars.next() == Some(':');
    drive.then(|| rest.to_owned())
}

/// The facts file of one Cargo unit. The driver reads `out_dir` and
/// `extra_filename` (without its leading `-`, empty when absent) from rustc's
/// `--out-dir` and `-C extra-filename`; `korsai` reads them back from the
/// unit's artifact path, `<out_dir>/<name>[-<extra_filename>].<ext>`. Together
/// they are unique per unit, also for one target compiled for the host and for
/// `--target`, or with other features as a build-dependency.
#[must_use]
pub fn facts_file_name(crate_name: &str, out_dir: &Path, extra_filename: &str) -> String {
    let mut hash = StableHash::new();
    for component in out_dir.components() {
        hash = hash.field(component.as_os_str().as_encoded_bytes());
    }
    let hash = hash.field(extra_filename.as_bytes());
    format!("{crate_name}-{:016x}.json", hash.finish())
}

/// 64-bit FNV-1a. Unlike `DefaultHasher`, whose algorithm may change between Rust releases, it
/// gives the same value on every platform, build and run, so it can name files that `korsai`
/// and `korsai-driver` both compute, and values Cargo records between runs.
#[derive(Debug, Clone, Copy)]
#[must_use]
pub struct StableHash(u64);

impl StableHash {
    pub const fn new() -> StableHash {
        StableHash(0xcbf2_9ce4_8422_2325)
    }

    /// Adds `bytes` as they are.
    pub fn bytes(self, bytes: &[u8]) -> StableHash {
        let mut hash = self.0;
        for &byte in bytes {
            hash ^= u64::from(byte);
            hash = hash.wrapping_mul(0x0100_0000_01b3);
        }
        StableHash(hash)
    }

    /// Adds `bytes` after their length, so that consecutive fields cannot run into each other.
    pub fn field(self, bytes: &[u8]) -> StableHash {
        let length = u64::try_from(bytes.len()).unwrap_or(u64::MAX);
        self.bytes(&length.to_le_bytes()).bytes(bytes)
    }

    #[must_use]
    pub const fn finish(self) -> u64 {
        self.0
    }
}

impl Default for StableHash {
    fn default() -> StableHash {
        StableHash::new()
    }
}

#[cfg(test)]
mod tests {
    use super::without_verbatim_prefix;

    #[test]
    fn verbatim_prefixes_come_off_drive_and_share_paths_only() {
        assert_eq!(
            without_verbatim_prefix(r"\\?\C:\work\src\lib.rs").as_deref(),
            Some(r"C:\work\src\lib.rs")
        );
        assert_eq!(
            without_verbatim_prefix(r"\\?\UNC\server\share\src").as_deref(),
            Some(r"\\server\share\src")
        );
        assert_eq!(without_verbatim_prefix(r"\\?\Volume{1234}\src"), None);
        assert_eq!(without_verbatim_prefix(r"C:\work"), None);
        assert_eq!(without_verbatim_prefix("/home/work"), None);
    }
}
