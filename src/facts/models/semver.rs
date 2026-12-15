//! Zero-dependency Cargo-compatible semver parser and version-requirement matcher.
//!
//! Supports `*`, `^`, `~`, `=`, `<`, `<=`, `>`, `>=`, bare versions (treated as `^`),
//! wildcards (`1.*`, `1.2.*`), comma-separated AND comparators, and semver 2.0.0
//! pre-release ordering and opt-in matching rules.

use std::cmp::Ordering;
use std::fmt;

use crate::diagnostic::Error;

/// A parsed semver 2.0.0 version (`MAJOR.MINOR.PATCH[-PRE][+BUILD]`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Version {
    pub major: u64,
    pub minor: u64,
    pub patch: u64,
    pub pre: Vec<PreIdent>,
}

/// A dot-separated identifier inside a semver pre-release tag.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PreIdent {
    Numeric(u64),
    AlphaNumeric(String),
}

impl Ord for PreIdent {
    fn cmp(&self, other: &Self) -> Ordering {
        match (self, other) {
            (PreIdent::Numeric(a), PreIdent::Numeric(b)) => a.cmp(b),
            (PreIdent::Numeric(_), PreIdent::AlphaNumeric(_)) => Ordering::Less,
            (PreIdent::AlphaNumeric(_), PreIdent::Numeric(_)) => Ordering::Greater,
            (PreIdent::AlphaNumeric(a), PreIdent::AlphaNumeric(b)) => a.cmp(b),
        }
    }
}

impl PartialOrd for PreIdent {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

impl Ord for Version {
    fn cmp(&self, other: &Self) -> Ordering {
        self.major
            .cmp(&other.major)
            .then_with(|| self.minor.cmp(&other.minor))
            .then_with(|| self.patch.cmp(&other.patch))
            .then_with(|| compare_pre(&self.pre, &other.pre))
    }
}

impl PartialOrd for Version {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

fn compare_pre(a: &[PreIdent], b: &[PreIdent]) -> Ordering {
    match (a.is_empty(), b.is_empty()) {
        (true, true) => Ordering::Equal,
        (true, false) => Ordering::Greater,
        (false, true) => Ordering::Less,
        (false, false) => a.cmp(b),
    }
}

impl Version {
    /// Parses a full semver 2.0.0 version string such as `1.2.3`, `0.12.1-alpha.1+build`.
    ///
    /// # Errors
    ///
    /// Returns a human-readable error if the string is not a valid semver version.
    pub fn parse(input: &str) -> Result<Self, Error> {
        let trimmed = input.trim();
        let without_build = match trimmed.split_once('+') {
            Some((before, build)) => {
                if build.is_empty()
                    || build.split('.').any(|part| {
                        part.is_empty()
                            || !part.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
                    })
                {
                    return Err(Error::new(format!(
                        "invalid build metadata in version `{input}`"
                    )));
                }
                before
            }
            None => trimmed,
        };
        let (core, pre) = match without_build.split_once('-') {
            Some((core, pre_str)) => (core, parse_pre(pre_str, input).map_err(Error::new)?),
            None => (without_build, Vec::new()),
        };
        let mut parts = core.split('.');
        let (Some(maj), Some(min), Some(pat), None) =
            (parts.next(), parts.next(), parts.next(), parts.next())
        else {
            return Err(Error::new(format!("invalid version `{input}`")));
        };
        Ok(Self {
            major: parse_num(maj, input).map_err(Error::new)?,
            minor: parse_num(min, input).map_err(Error::new)?,
            patch: parse_num(pat, input).map_err(Error::new)?,
            pre,
        })
    }

    /// Whether this version carries a pre-release tag.
    #[must_use]
    pub fn is_prerelease(&self) -> bool {
        !self.pre.is_empty()
    }
}

impl fmt::Display for Version {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}.{}.{}", self.major, self.minor, self.patch)?;
        if !self.pre.is_empty() {
            f.write_str("-")?;
            for (index, ident) in self.pre.iter().enumerate() {
                if index > 0 {
                    f.write_str(".")?;
                }
                match ident {
                    PreIdent::Numeric(n) => write!(f, "{n}")?,
                    PreIdent::AlphaNumeric(s) => f.write_str(s)?,
                }
            }
        }
        Ok(())
    }
}

/// A Cargo-style semver requirement (comma-separated AND list of comparators).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VersionReq {
    comparators: Vec<Comparator>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Op {
    Exact,
    Greater,
    GreaterEq,
    Less,
    LessEq,
    Tilde,
    Caret,
    Wildcard,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct Comparator {
    op: Op,
    major: u64,
    minor: Option<u64>,
    patch: Option<u64>,
    pre: Vec<PreIdent>,
}

impl VersionReq {
    /// Parses a version requirement such as `"*"`, `">=0.11, <0.13"`, `"^1.0"`, `"~0.12.0"`.
    ///
    /// # Errors
    ///
    /// Returns a human-readable error if any comparator is empty or malformed.
    pub fn parse(input: &str) -> Result<Self, Error> {
        let trimmed = input.trim();
        if trimmed.is_empty() {
            return Err(Error::new("empty version requirement"));
        }
        if matches!(trimmed, "*" | "x" | "X") {
            return Ok(Self {
                comparators: Vec::new(),
            });
        }
        let mut comparators = Vec::new();
        for raw in trimmed.split(',') {
            let part = raw.trim();
            if part.is_empty() {
                return Err(Error::new(format!(
                    "empty comparator in version requirement `{input}`"
                )));
            }
            if matches!(part, "*" | "x" | "X") {
                continue;
            }
            comparators.push(Comparator::parse(part, input).map_err(Error::new)?);
        }
        Ok(Self { comparators })
    }

    /// Returns whether `version` satisfies every comparator in this requirement.
    ///
    /// Follows Cargo's `semver` pre-release rule: an empty requirement (`*`) matches any
    /// version; otherwise a pre-release version matches only when at least one comparator
    /// specifies a pre-release on the exact same `(major, minor, patch)` triple and all
    /// comparators hold.
    #[must_use]
    pub fn matches(&self, version: &Version) -> bool {
        if self.comparators.is_empty() {
            return true;
        }
        if !self.comparators.iter().all(|cmp| cmp.matches(version)) {
            return false;
        }
        if !version.is_prerelease() {
            return true;
        }
        self.comparators.iter().any(|cmp| {
            !cmp.pre.is_empty()
                && cmp.major == version.major
                && cmp.minor == Some(version.minor)
                && cmp.patch == Some(version.patch)
        })
    }
}

impl Comparator {
    fn parse(part: &str, full: &str) -> Result<Self, String> {
        let (explicit_op, rest) = if let Some(rest) = part.strip_prefix(">=") {
            (Some(Op::GreaterEq), rest)
        } else if let Some(rest) = part.strip_prefix("<=") {
            (Some(Op::LessEq), rest)
        } else if let Some(rest) = part.strip_prefix('>') {
            (Some(Op::Greater), rest)
        } else if let Some(rest) = part.strip_prefix('<') {
            (Some(Op::Less), rest)
        } else if let Some(rest) = part.strip_prefix('=') {
            (Some(Op::Exact), rest)
        } else if let Some(rest) = part.strip_prefix('^') {
            (Some(Op::Caret), rest)
        } else if let Some(rest) = part.strip_prefix('~') {
            (Some(Op::Tilde), rest)
        } else {
            (None, part)
        };
        let rest = rest.trim();
        let without_build = rest.split_once('+').map_or(rest, |(before, _)| before);
        let (core, pre) = match without_build.split_once('-') {
            Some((core, pre_str)) => (core, parse_pre(pre_str, full)?),
            None => (without_build, Vec::new()),
        };
        let segments: Vec<&str> = core.split('.').collect();
        if segments.is_empty() || segments.len() > 3 {
            return Err(format!("invalid comparator `{part}` in `{full}`"));
        }
        let is_star = |s: &str| matches!(s, "*" | "x" | "X");
        let major = parse_num(segments[0], full)?;
        let (minor, patch, wildcard) = match segments.as_slice() {
            [_] => (None, None, false),
            [_, minor_str] if is_star(minor_str) => (None, None, true),
            [_, minor_str] => (Some(parse_num(minor_str, full)?), None, false),
            [_, minor_str, patch_str] if is_star(minor_str) => {
                if !is_star(patch_str) {
                    return Err(format!("invalid wildcard `{part}` in `{full}`"));
                }
                (None, None, true)
            }
            [_, minor_str, patch_str] if is_star(patch_str) => {
                (Some(parse_num(minor_str, full)?), None, true)
            }
            [_, minor_str, patch_str] => (
                Some(parse_num(minor_str, full)?),
                Some(parse_num(patch_str, full)?),
                false,
            ),
            _ => return Err(format!("invalid comparator `{part}` in `{full}`")),
        };
        if !pre.is_empty() && patch.is_none() {
            return Err(format!(
                "pre-release tag requires major.minor.patch in `{part}`"
            ));
        }
        let op = match (explicit_op, wildcard) {
            (Some(_), true) => {
                return Err(format!(
                    "wildcard cannot be combined with operator in `{part}`"
                ));
            }
            (None, true) => Op::Wildcard,
            (Some(op), false) => op,
            (None, false) => Op::Caret,
        };
        Ok(Self {
            op,
            major,
            minor,
            patch,
            pre,
        })
    }

    fn matches(&self, v: &Version) -> bool {
        match self.op {
            Op::Exact | Op::Wildcard => self.matches_exact(v),
            Op::Greater => self.matches_greater(v),
            Op::GreaterEq => self.matches_exact(v) || self.matches_greater(v),
            Op::Less => self.matches_less(v),
            Op::LessEq => self.matches_exact(v) || self.matches_less(v),
            Op::Tilde => self.matches_tilde(v),
            Op::Caret => self.matches_caret(v),
        }
    }

    fn matches_exact(&self, v: &Version) -> bool {
        if v.major != self.major {
            return false;
        }
        if let Some(minor) = self.minor
            && v.minor != minor
        {
            return false;
        }
        if let Some(patch) = self.patch
            && v.patch != patch
        {
            return false;
        }
        v.pre == self.pre
    }

    fn matches_greater(&self, v: &Version) -> bool {
        if v.major != self.major {
            return v.major > self.major;
        }
        match self.minor {
            None => false,
            Some(minor) => {
                if v.minor != minor {
                    return v.minor > minor;
                }
                match self.patch {
                    None => false,
                    Some(patch) => {
                        if v.patch != patch {
                            return v.patch > patch;
                        }
                        compare_pre(&v.pre, &self.pre) == Ordering::Greater
                    }
                }
            }
        }
    }

    fn matches_less(&self, v: &Version) -> bool {
        if v.major != self.major {
            return v.major < self.major;
        }
        match self.minor {
            None => false,
            Some(minor) => {
                if v.minor != minor {
                    return v.minor < minor;
                }
                match self.patch {
                    None => false,
                    Some(patch) => {
                        if v.patch != patch {
                            return v.patch < patch;
                        }
                        compare_pre(&v.pre, &self.pre) == Ordering::Less
                    }
                }
            }
        }
    }

    fn matches_tilde(&self, v: &Version) -> bool {
        if v.major != self.major {
            return false;
        }
        if let Some(minor) = self.minor {
            if v.minor != minor {
                return false;
            }
            if let Some(patch) = self.patch {
                if v.patch != patch {
                    return v.patch > patch;
                }
                return compare_pre(&v.pre, &self.pre) != Ordering::Less;
            }
        }
        true
    }

    fn matches_caret(&self, v: &Version) -> bool {
        if v.major != self.major {
            return false;
        }
        let Some(minor) = self.minor else {
            return true;
        };
        let Some(patch) = self.patch else {
            return if self.major > 0 {
                v.minor >= minor
            } else {
                v.minor == minor
            };
        };
        if self.major > 0 {
            if v.minor != minor {
                return v.minor > minor;
            }
            if v.patch != patch {
                return v.patch > patch;
            }
        } else if minor > 0 {
            if v.minor != minor {
                return false;
            }
            if v.patch != patch {
                return v.patch > patch;
            }
        } else if v.minor != 0 || v.patch != patch {
            return false;
        }
        compare_pre(&v.pre, &self.pre) != Ordering::Less
    }
}

fn parse_num(raw: &str, full: &str) -> Result<u64, String> {
    if raw.is_empty()
        || (raw.len() > 1 && raw.starts_with('0'))
        || !raw.bytes().all(|b| b.is_ascii_digit())
    {
        return Err(format!("invalid numeric component `{raw}` in `{full}`"));
    }
    raw.parse::<u64>()
        .map_err(|_| format!("numeric overflow in `{raw}` of `{full}`"))
}

fn parse_pre(raw: &str, full: &str) -> Result<Vec<PreIdent>, String> {
    if raw.is_empty() {
        return Err(format!("empty pre-release tag in `{full}`"));
    }
    let mut idents = Vec::new();
    for part in raw.split('.') {
        if part.is_empty() || !part.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-') {
            return Err(format!(
                "invalid pre-release identifier `{part}` in `{full}`"
            ));
        }
        if part.bytes().all(|b| b.is_ascii_digit()) {
            if part.len() > 1 && part.starts_with('0') {
                return Err(format!(
                    "leading zero in numeric pre-release identifier `{part}` in `{full}`"
                ));
            }
            let n = part
                .parse::<u64>()
                .map_err(|_| format!("pre-release numeric overflow in `{part}` of `{full}`"))?;
            idents.push(PreIdent::Numeric(n));
        } else {
            idents.push(PreIdent::AlphaNumeric(part.to_owned()));
        }
    }
    Ok(idents)
}

#[cfg(test)]
mod tests {
    use super::{Version, VersionReq};

    fn matches(req: &str, version: &str) -> bool {
        let req = VersionReq::parse(req).unwrap();
        let version = Version::parse(version).unwrap();
        req.matches(&version)
    }

    #[test]
    fn wildcard_and_ranges() {
        assert!(matches("*", "0.1.0"));
        assert!(matches("*", "1.2.3-alpha.1"));
        assert!(matches(">=0.11, <0.13", "0.11.0"));
        assert!(matches(">=0.11, <0.13", "0.12.1"));
        assert!(!matches(">=0.11, <0.13", "0.10.9"));
        assert!(!matches(">=0.11, <0.13", "0.13.0"));
        assert!(!matches(">=0.11, <0.13", "0.13.0-rc.1"));
        assert!(matches("1.*", "1.99.0"));
        assert!(!matches("1.*", "2.0.0"));
        assert!(matches("1.2.*", "1.2.9"));
        assert!(!matches("1.2.*", "1.3.0"));
    }

    #[test]
    fn caret_tilde_and_exact() {
        assert!(matches("^1.2.3", "1.2.3"));
        assert!(matches("^1.2.3", "1.9.0"));
        assert!(!matches("^1.2.3", "2.0.0"));
        assert!(matches("1.2.3", "1.5.0"));
        assert!(matches("^0.2.3", "0.2.9"));
        assert!(!matches("^0.2.3", "0.3.0"));
        assert!(matches("^0.0.3", "0.0.3"));
        assert!(!matches("^0.0.3", "0.0.4"));
        assert!(matches("^0.0", "0.0.9"));
        assert!(!matches("^0.0", "0.1.0"));

        assert!(matches("~1.2.3", "1.2.9"));
        assert!(!matches("~1.2.3", "1.3.0"));
        assert!(matches("~1.2", "1.2.5"));
        assert!(!matches("~1.2", "1.3.0"));
        assert!(matches("~1", "1.9.0"));
        assert!(!matches("~1", "2.0.0"));

        assert!(matches("=1.2.3", "1.2.3"));
        assert!(!matches("=1.2.3", "1.2.4"));
        assert!(matches("=1.2", "1.2.7"));
        assert!(!matches("=1.2", "1.3.0"));
    }

    #[test]
    fn inequalities_and_prereleases() {
        assert!(matches(">0.11, <=0.12", "0.12.5"));
        assert!(!matches(">0.11, <=0.12", "0.11.9"));
        assert!(!matches(">0.11, <=0.12", "0.13.0"));

        assert!(matches(">=0.12.0-alpha.1, <0.13", "0.12.0-alpha.2"));
        assert!(matches(">=0.12.0-alpha.1, <0.13", "0.12.0-beta.1"));
        assert!(!matches(">=0.12.0-alpha.1, <0.13", "0.12.0-alpha.0"));
        assert!(matches(">=0.12.0-alpha.1, <0.13", "0.12.0"));
        assert!(!matches(">=0.12.0-alpha.1, <0.13", "0.12.1-alpha.1"));

        // Build metadata is ignored in comparisons.
        assert!(matches("=1.0.0", "1.0.0+20130313144700"));
    }

    #[test]
    fn rejects_malformed_inputs() {
        assert!(Version::parse("1.2").is_err());
        assert!(Version::parse("01.2.3").is_err());
        assert!(Version::parse("1.2.3-").is_err());
        assert!(VersionReq::parse("").is_err());
        assert!(VersionReq::parse(">=1.2, ").is_err());
        assert!(VersionReq::parse(">=1.*").is_err());
        assert!(VersionReq::parse(">=1.2-alpha").is_err());
    }
}
