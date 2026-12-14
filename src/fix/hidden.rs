//! Code that `#[cfg]` leaves out of this build. rustc never sees it, so the analysis cannot
//! tell what it uses; a fix that removes or narrows a name it mentions could break another
//! platform's or feature's build, which the check here cannot run.

use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::rc::Rc;

use crate::diagnostic::Error;

/// A stretch of a file under a `#[cfg(..)]` that the checked build leaves out, or a whole
/// file such a `mod` loads.
pub struct Hidden {
    pub file: PathBuf,
    pub from: usize,
    pub to: usize,
    /// The directory of the package the file belongs to.
    pub package: Option<PathBuf>,
    text: String,
    /// That package's `Cargo.toml`.
    manifest: Rc<str>,
}

impl Hidden {
    /// Whether the stretch mentions `name` as a whole identifier.
    pub fn mentions(&self, name: &str) -> bool {
        mentions(&self.text, name)
    }

    /// Whether its package's manifest names the package `name`, as a dependency would.
    pub fn may_depend_on(&self, name: &str) -> bool {
        let word = |c: char| c.is_alphanumeric() || c == '_' || c == '-';
        self.manifest.match_indices(name).any(|(at, _)| {
            let before = self.manifest.get(..at).and_then(|b| b.chars().next_back());
            let after = self
                .manifest
                .get(at + name.len()..)
                .and_then(|a| a.chars().next());
            !before.is_some_and(word) && !after.is_some_and(word)
        })
    }

    /// Whether the stretch is in the library crate of its package, which a `pub(crate)` item
    /// of that library stays visible to: under `src`, but not `src/bin` nor beside a
    /// `src/main.rs` that could own it.
    pub fn in_library(&self) -> bool {
        let Some(dir) = &self.package else {
            return false;
        };
        let src = dir.join("src");
        self.file.starts_with(&src)
            && !self.file.starts_with(src.join("bin"))
            && !src.join("main.rs").is_file()
    }
}

/// The directory of the package `file` belongs to: the nearest one with a `Cargo.toml`.
pub fn package(file: &Path) -> Option<PathBuf> {
    file.ancestors()
        .skip(1)
        .find(|dir| dir.join("Cargo.toml").is_file())
        .map(Path::to_path_buf)
}

/// The `name` of the `[package]` that the manifest in `dir` declares.
pub fn package_name(dir: &Path) -> Option<String> {
    let manifest = fs::read_to_string(dir.join("Cargo.toml")).ok()?;
    let mut in_package = false;
    for line in manifest.lines() {
        let line = line.trim();
        if line.starts_with('[') {
            in_package = line == "[package]";
        } else if in_package
            && let Some(value) = line.strip_prefix("name")
            && let Some(value) = value.trim_start().strip_prefix('=')
        {
            return Some(value.trim().trim_matches('"').to_owned());
        }
    }
    None
}

/// What rustc's `cfg` holds for the build korsai checks: the `rustc --print cfg` lines of
/// its target, and whether every feature is on.
pub struct Active {
    set: HashSet<String>,
    all_features: bool,
}

impl Active {
    pub fn of(root: &Path, target: Option<&str>, all_features: bool) -> Self {
        let mut rustc = Command::new("rustc");
        rustc.current_dir(root).args(["--print", "cfg"]);
        if let Some(target) = target {
            rustc.args(["--target", target]);
        }
        let set = rustc
            .output()
            .ok()
            .filter(|output| output.status.success())
            .map_or_else(HashSet::new, |output| {
                String::from_utf8_lossy(&output.stdout)
                    .lines()
                    .map(str::to_owned)
                    .collect()
            });
        Self { set, all_features }
    }

    /// Whether the build leaves out code under `#[cfg(predicate)]`: the predicate is not
    /// surely true either with tests or without them, which korsai both checks.
    fn leaves_out(&self, predicate: &str) -> bool {
        let tokens = tokens(predicate);
        [true, false].into_iter().all(|test| {
            let mut at = 0;
            self.holds(&tokens, &mut at, test) != Some(true)
        })
    }

    /// The value of the predicate at `tokens[*at]`, or `None` when it cannot be told, such as
    /// a feature without `--all-features`.
    fn holds(&self, tokens: &[String], at: &mut usize, test: bool) -> Option<bool> {
        let name = tokens.get(*at)?.clone();
        *at += 1;
        match tokens.get(*at).map(String::as_str) {
            Some("(") => {
                *at += 1;
                let mut values = Vec::new();
                while tokens.get(*at).is_some_and(|token| token != ")") {
                    values.push(self.holds(tokens, at, test));
                    if tokens.get(*at).is_some_and(|token| token == ",") {
                        *at += 1;
                    }
                }
                *at += 1;
                match name.as_str() {
                    "all" if values.contains(&Some(false)) => Some(false),
                    "all" => values.iter().all(|&v| v == Some(true)).then_some(true),
                    "any" if values.contains(&Some(true)) => Some(true),
                    "any" => values.iter().all(|&v| v == Some(false)).then_some(false),
                    "not" => values.first().copied().flatten().map(|v| !v),
                    _ => None,
                }
            }
            Some("=") => {
                let value = tokens.get(*at + 1)?.clone();
                *at += 2;
                if name == "feature" {
                    return self.all_features.then_some(true);
                }
                Some(self.set.contains(&format!("{name}={value}")))
            }
            _ if name == "test" => Some(test),
            _ => Some(self.set.contains(&name)),
        }
    }
}

/// The words, string literals (with their quotes) and punctuation of a `cfg` predicate.
fn tokens(predicate: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut chars = predicate.char_indices().peekable();
    while let Some((at, c)) = chars.next() {
        if c.is_whitespace() {
            continue;
        }
        if c == '"' {
            let end = predicate
                .get(at..)
                .map_or(predicate.len(), |rest| at + string_end(rest));
            out.push(predicate.get(at..end).unwrap_or_default().to_owned());
            while chars.peek().is_some_and(|&(next, _)| next < end) {
                chars.next();
            }
        } else if c.is_alphanumeric() || c == '_' {
            let mut word = c.to_string();
            while let Some(&(_, next)) = chars.peek() {
                if !(next.is_alphanumeric() || next == '_') {
                    break;
                }
                word.push(next);
                chars.next();
            }
            out.push(word);
        } else {
            out.push(c.to_string());
        }
    }
    out
}

/// The code under `root` (outside `target` and hidden directories) that the build `active`
/// describes leaves out.
///
/// # Errors
///
/// Returns an error when a Rust file there cannot be read.
pub fn scan(root: &Path, active: &Active) -> Result<Vec<Hidden>, Error> {
    let mut files = Vec::new();
    rust_files(root, &mut files);
    files.sort();
    let mut hidden = Vec::new();
    let mut manifests: HashMap<Option<PathBuf>, Rc<str>> = HashMap::new();
    let mut owner = |file: &Path| {
        let dir = package(file);
        let manifest = manifests
            .entry(dir.clone())
            .or_insert_with(|| {
                dir.as_ref()
                    .and_then(|dir| fs::read_to_string(dir.join("Cargo.toml")).ok())
                    .unwrap_or_default()
                    .into()
            })
            .clone();
        (dir, manifest)
    };
    let read = |path: &Path| {
        fs::read_to_string(path).map_err(|e| format!("cannot read {}: {e}", path.display()))
    };
    for file in files {
        let text = read(&file)?;
        for (from, to, module) in gated(&text, active) {
            for path in module.iter().flat_map(|module| module_files(&file, module)) {
                let whole = read(&path)?;
                let (package, manifest) = owner(&path);
                hidden.push(Hidden {
                    file: path,
                    from: 0,
                    to: whole.len(),
                    package,
                    text: whole,
                    manifest,
                });
            }
            if let Some(part) = text.get(from..to) {
                let (package, manifest) = owner(&file);
                hidden.push(Hidden {
                    file: file.clone(),
                    from,
                    to,
                    package,
                    text: part.to_owned(),
                    manifest,
                });
            }
        }
    }
    Ok(hidden)
}

fn rust_files(dir: &Path, out: &mut Vec<PathBuf>) {
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        let name = entry.file_name();
        let name = name.to_string_lossy();
        if name.starts_with('.') || name == "target" {
            continue;
        }
        if path.is_dir() {
            rust_files(&path, out);
        } else if name.ends_with(".rs") {
            out.push(path);
        }
    }
}

/// The byte ranges of the gated items in `text`, each with the name of the module it
/// declares when it is `mod name;`.
fn gated(text: &str, active: &Active) -> Vec<(usize, usize, Option<String>)> {
    let mut out = Vec::new();
    let mut at = 0;
    while let Some(found) = text.get(at..).and_then(|rest| rest.find('#')) {
        let start = at + found;
        at = start + 1;
        let rest = text.get(start..).unwrap_or_default();
        let inner = rest.starts_with("#![cfg(");
        if !inner && !rest.starts_with("#[cfg(") {
            continue;
        }
        let open = start + if inner { 7 } else { 6 };
        let Some(close) = matching(text, open - 1) else {
            continue;
        };
        if !active.leaves_out(text.get(open..close).unwrap_or_default()) {
            continue;
        }
        if inner {
            // The whole file is gated.
            out.push((0, text.len(), None));
            break;
        }
        let Some(attribute_end) = text.get(close..).and_then(|r| r.find(']')) else {
            continue;
        };
        let item = close + attribute_end + 1;
        let end = item_end(text, item);
        let module = declared_module(text.get(item..end).unwrap_or_default());
        out.push((start, end, module));
        at = end.max(at);
    }
    out
}

/// The `)`, `]` or `}` that closes the bracket at `open`.
fn matching(text: &str, open: usize) -> Option<usize> {
    let mut depth = 0_i32;
    let mut code = Code::new(text, open);
    while let Some((at, c)) = code.next() {
        match c {
            '(' | '[' | '{' => depth += 1,
            ')' | ']' | '}' => {
                depth -= 1;
                if depth == 0 {
                    return Some(at);
                }
            }
            _ => {}
        }
    }
    None
}

/// Where the item, statement, field or arm that starts at `from` ends: after its first
/// top-level `{ .. }`, or at its `;` or `,`, or where its enclosing block closes.
fn item_end(text: &str, from: usize) -> usize {
    let mut depth = 0_i32;
    let mut code = Code::new(text, from);
    while let Some((at, c)) = code.next() {
        match c {
            '(' | '[' | '{' => depth += 1,
            ')' | ']' | '}' => {
                depth -= 1;
                if depth < 0 || (depth == 0 && c == '}') {
                    return if depth < 0 { at } else { at + 1 };
                }
            }
            ';' | ',' if depth == 0 => return at + 1,
            _ => {}
        }
    }
    text.len()
}

/// `name` for an item `[pub] mod name;` whose body is in another file.
fn declared_module(item: &str) -> Option<String> {
    let words = identifiers(item);
    let at = words.iter().position(|word| word == "mod")?;
    let name = words.get(at + 1)?;
    item.trim_end().ends_with(';').then(|| name.clone())
}

/// The files of the module `name` that `file` declares, with its submodules.
fn module_files(file: &Path, name: &str) -> Vec<PathBuf> {
    let Some(dir) = file.parent() else {
        return Vec::new();
    };
    let stem = file
        .file_stem()
        .and_then(|stem| stem.to_str())
        .unwrap_or("");
    let dir = if matches!(stem, "mod" | "lib" | "main") {
        dir.to_path_buf()
    } else {
        dir.join(stem)
    };
    let mut files = vec![dir.join(format!("{name}.rs"))];
    rust_files(&dir.join(name), &mut files);
    files.retain(|path| path.is_file());
    files
}

/// Whether `text` holds `name` as a whole identifier.
pub fn mentions(text: &str, name: &str) -> bool {
    let word = |c: char| c.is_alphanumeric() || c == '_';
    text.match_indices(name).any(|(at, _)| {
        let before = text.get(..at).and_then(|b| b.chars().next_back());
        let after = text.get(at + name.len()..).and_then(|a| a.chars().next());
        !before.is_some_and(word) && !after.is_some_and(word)
    })
}

/// `text` without string and character literals and comments, each replaced by a space.
pub fn code_only(text: &str) -> String {
    let mut clean = String::with_capacity(text.len());
    let mut code = Code::new(text, 0);
    let mut expected = 0;
    while let Some((at, c)) = code.next() {
        if at != expected {
            clean.push(' ');
        }
        clean.push(c);
        expected = at + c.len_utf8();
    }
    clean
}

/// The identifiers of `text` in order, without string literals and comments.
pub fn identifiers(text: &str) -> Vec<String> {
    code_only(text)
        .split(|c: char| !(c.is_alphanumeric() || c == '_'))
        .filter(|word| word.chars().next().is_some_and(|c| !c.is_ascii_digit()))
        .map(str::to_owned)
        .collect()
}

/// The names that the definitions in `text` introduce: the word after `fn`, `struct`,
/// `enum`, `trait`, `type`, `const`, `static`, `mod`, `union` or `macro_rules!`, past
/// qualifiers such as `const fn`. Not the `u8` of a pointer type `fn(u8)`.
pub fn defined(text: &str) -> Vec<String> {
    const INTRODUCE: [&str; 10] = [
        "fn",
        "struct",
        "enum",
        "trait",
        "type",
        "const",
        "static",
        "mod",
        "union",
        "macro_rules!",
    ];
    const QUALIFIERS: [&str; 5] = ["fn", "unsafe", "async", "extern", "const"];
    let clean = code_only(text);
    let word = |c: char| c.is_alphanumeric() || c == '_';
    let mut out = Vec::new();
    for keyword in INTRODUCE {
        for (at, _) in clean.match_indices(keyword) {
            let before = clean.get(..at).and_then(|b| b.chars().next_back());
            let rest = clean.get(at + keyword.len()..).unwrap_or_default();
            let gap = rest.len() - rest.trim_start().len();
            // Not a raw pointer `*const T`.
            let pointer = clean
                .get(..at)
                .unwrap_or_default()
                .trim_end()
                .ends_with('*');
            if before.is_some_and(word) || gap == 0 || pointer {
                continue;
            }
            let name: String = rest.trim_start().chars().take_while(|&c| word(c)).collect();
            if !name.is_empty() && !QUALIFIERS.contains(&name.as_str()) && name != "mut" {
                out.push((at, name));
            }
        }
    }
    out.sort();
    out.into_iter().map(|(_, name)| name).collect()
}

/// The characters of Rust source from a byte offset, without string and character
/// literals and comments.
struct Code<'a> {
    text: &'a str,
    at: usize,
}

impl<'a> Code<'a> {
    fn new(text: &'a str, at: usize) -> Self {
        Self { text, at }
    }

    fn next(&mut self) -> Option<(usize, char)> {
        loop {
            let rest = self.text.get(self.at..)?;
            let c = rest.chars().next()?;
            let start = self.at;
            if rest.starts_with("//") {
                self.at += rest.find('\n').unwrap_or(rest.len());
                continue;
            }
            if rest.starts_with("/*") {
                self.at += rest.get(2..)?.find("*/").map_or(rest.len(), |end| end + 4);
                continue;
            }
            if c == '"' {
                self.at += string_end(rest);
                continue;
            }
            if c == '\''
                && let Some(len) = char_literal(rest)
            {
                self.at += len;
                continue;
            }
            self.at += c.len_utf8();
            return Some((start, c));
        }
    }
}

/// The length of the string literal that `rest` starts with.
fn string_end(rest: &str) -> usize {
    let mut escaped = false;
    for (at, c) in rest.char_indices().skip(1) {
        match c {
            '\\' if !escaped => escaped = true,
            '"' if !escaped => return at + 1,
            _ => escaped = false,
        }
    }
    rest.len()
}

/// The length of the character literal that `rest` starts with, or `None` for a lifetime.
fn char_literal(rest: &str) -> Option<usize> {
    let mut chars = rest.char_indices().skip(1);
    let (_, first) = chars.next()?;
    if first == '\\' {
        return rest
            .get(2..)?
            .find('\'')
            .map(|end| end + 3)
            .filter(|&len| len <= 12);
    }
    let (at, close) = chars.next()?;
    (close == '\'').then_some(at + 1)
}

#[cfg(test)]
mod tests {
    use std::collections::HashSet;

    use super::{Active, defined, gated, identifiers, mentions};

    fn mac() -> Active {
        Active {
            set: ["unix", "target_os=\"macos\"", "debug_assertions"]
                .into_iter()
                .map(str::to_owned)
                .collect::<HashSet<_>>(),
            all_features: false,
        }
    }

    #[test]
    fn predicates_are_told_against_the_build() {
        let active = mac();
        for (predicate, out) in [
            ("unix", false),
            ("windows", true),
            ("target_os = \"macos\"", false),
            ("any(target_os = \"linux\", target_os = \"android\")", true),
            ("all(unix, not(target_os = \"macos\"))", true),
            ("test", false),
            ("not(test)", false),
            ("all(test, windows)", true),
            ("feature = \"gui\"", true),
            ("not(feature = \"gui\")", true),
            ("any(unix, feature = \"gui\")", false),
        ] {
            assert_eq!(active.leaves_out(predicate), out, "{predicate}");
        }
    }

    #[test]
    fn left_out_code_is_found_and_built_code_is_not() {
        let text = "fn a() {}\n#[cfg(target_os = \"linux\")]\nfn b() { c(\"}\") }\n#[cfg(test)]\nmod tests {}\n#[cfg(unix)]\nfn u() {}\n#[cfg(windows)]\nmod win;\n";
        let found: Vec<&str> = gated(text, &mac())
            .iter()
            .map(|&(from, to, _)| text.get(from..to).unwrap_or_default())
            .collect();
        assert_eq!(
            found,
            [
                "#[cfg(target_os = \"linux\")]\nfn b() { c(\"}\") }",
                "#[cfg(windows)]\nmod win;"
            ]
        );
        assert_eq!(
            gated(text, &mac()).get(1).and_then(|g| g.2.clone()),
            Some("win".to_owned())
        );
    }

    #[test]
    fn a_gated_statement_ends_at_its_semicolon() {
        let text = "fn a() {\n    #[cfg(windows)]\n    set(PROBE);\n    other();\n}\n";
        let found: Vec<&str> = gated(text, &mac())
            .iter()
            .map(|&(from, to, _)| text.get(from..to).unwrap_or_default())
            .collect();
        assert_eq!(found, ["#[cfg(windows)]\n    set(PROBE);"]);
    }

    #[test]
    fn names_are_whole_identifiers_outside_literals() {
        assert!(mentions("set(PROBE_AFTER)", "PROBE_AFTER"));
        assert!(!mentions("set(PROBE_AFTER_X)", "PROBE_AFTER"));
        assert_eq!(identifiers("a(\"b c\", 'd', 'e) // f"), ["a", "e"]);
        assert_eq!(
            defined(
                "pub const fn a(f: fn(u8), p: *const i8) {}\nconst B: u8 = 1;\nextern \"C\" fn c() {}\nstruct D;"
            ),
            ["a", "B", "c", "D"]
        );
    }
}
