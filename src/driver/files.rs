use std::cell::RefCell;
use std::collections::HashMap;
use std::path::{Path, PathBuf};

use rustc_middle::ty::TyCtxt;
use rustc_span::source_map::SourceMap;
use rustc_span::{BytePos, FileName, SourceFile, Span};

struct CachedFile {
    abs: Option<PathBuf>,
    rel: Option<String>,
}

/// Per-crate cache of canonicalized file paths and workspace-relative paths, keyed by
/// `SourceFile::start_pos`, so `fs::canonicalize` runs at most once per `SourceFile` across
/// all passes.
pub struct FilePathCache {
    ws_root: PathBuf,
    files: RefCell<HashMap<BytePos, CachedFile>>,
}

impl FilePathCache {
    pub fn new(ws_root: &Path) -> Self {
        Self {
            ws_root: ws_root.to_path_buf(),
            files: RefCell::new(HashMap::new()),
        }
    }

    fn with_cached<R>(&self, file: &SourceFile, f: impl FnOnce(&CachedFile) -> R) -> R {
        let mut map = self.files.borrow_mut();
        let entry = map.entry(file.start_pos).or_insert_with(|| {
            let abs = file_name_to_path(&file.name);
            let rel = abs.as_deref().and_then(|p| relative_path(&self.ws_root, p));
            CachedFile { abs, rel }
        });
        f(entry)
    }

    pub fn abs_path(&self, file: &SourceFile) -> Option<PathBuf> {
        self.with_cached(file, |entry| entry.abs.clone())
    }

    pub fn rel_path(&self, file: &SourceFile) -> Option<String> {
        self.with_cached(file, |entry| entry.rel.clone())
    }

    pub fn is_in_ws_root(&self, file: &SourceFile) -> bool {
        self.with_cached(file, |entry| entry.rel.is_some())
    }

    pub fn is_in_dir(&self, file: &SourceFile, dir: &Path) -> bool {
        self.with_cached(file, |entry| {
            entry.abs.as_deref().is_some_and(|p| p.starts_with(dir))
        })
    }

    pub fn relative(&self, path: &Path) -> Option<String> {
        relative_path(&self.ws_root, path)
    }

    /// The real file `span` starts in (canonical path and workspace-relative path), if it has one.
    pub fn span_file_paths(
        &self,
        source_map: &SourceMap,
        span: Span,
    ) -> (Option<PathBuf>, Option<String>) {
        let file = source_map.lookup_source_file(span.lo());
        self.with_cached(&file, |entry| (entry.abs.clone(), entry.rel.clone()))
    }

    /// File (relative to `ws_root`, `None` outside it), line and 1-based column of `span`, at the
    /// macro call site for code a macro expanded.
    pub fn span_location(&self, tcx: TyCtxt<'_>, span: Span) -> (Option<String>, u32, u32) {
        let loc = tcx
            .sess
            .source_map()
            .lookup_char_pos(span.source_callsite().lo());
        let file = self.rel_path(&loc.file);
        (file, one_based(loc.line), one_based(loc.col_display + 1))
    }
}

fn file_name_to_path(name: &FileName) -> Option<PathBuf> {
    let FileName::Real(real) = name else {
        return None;
    };
    let path = real.local_path()?;
    // Fine if it fails: a file rustc read but cannot be resolved keeps rustc's name.
    Some(korsai::wire::canonicalize(path).unwrap_or_else(|_| path.to_path_buf()))
}

pub fn relative_path(root: &Path, path: &Path) -> Option<String> {
    let rel = path.strip_prefix(root).ok()?;
    Some(rel.to_string_lossy().replace('\\', "/"))
}

pub fn span_line_count(source_map: &SourceMap, span: Span) -> usize {
    if let Ok(snippet) = source_map.span_to_snippet(span) {
        return count_prod_lines(&snippet);
    }
    let lo = source_map.lookup_char_pos(span.lo());
    let hi = source_map.lookup_char_pos(span.hi());
    hi.line.saturating_sub(lo.line) + 1
}

pub fn count_prod_lines(text: &str) -> usize {
    let mut lines = 0usize;
    let mut in_block_doc = false;
    for line in text.lines() {
        let trimmed = line.trim_start();
        if in_block_doc {
            if trimmed.contains("*/") {
                in_block_doc = false;
            }
            continue;
        }
        if trimmed.starts_with("///") || trimmed.starts_with("//!") {
            continue;
        }
        if trimmed.starts_with("/**") || trimmed.starts_with("/*!") {
            if !trimmed[3..].contains("*/") {
                in_block_doc = true;
            }
            continue;
        }
        lines += 1;
    }
    lines
}

pub fn file_stats(path: &Path) -> (usize, bool) {
    let Ok(bytes) = std::fs::read(path) else {
        return (0, false);
    };
    let text = String::from_utf8_lossy(&bytes);
    let lines = count_prod_lines(&text);
    let generated = text.lines().take(10).any(|line| {
        let trimmed = line.trim();
        let is_comment = trimmed.starts_with("//") || trimmed.starts_with("/*");
        if !is_comment {
            return false;
        }
        let lower = trimmed.to_ascii_lowercase();
        lower.contains("@generated")
            || lower.contains("do not edit")
            || lower.contains("do not modify")
            || lower.contains("automatically generated")
            || lower.contains("auto-generated")
            || lower.contains("generated by ")
            || lower.contains("generated with ")
            || lower.contains("code generated ")
            || lower.contains("this is a generated file")
    });
    (lines, generated)
}

/// The code of `span` (its macro call site for an expansion) on one line: comments go,
/// whitespace runs become one space, a line that starts a method call (`.unwrap()`) joins the
/// one before it, and text longer than `max` characters is cut with `…`. `None` without
/// source.
pub fn one_line(tcx: TyCtxt<'_>, span: Span, max: usize) -> Option<String> {
    let text = tcx
        .sess
        .source_map()
        .span_to_snippet(span.source_callsite())
        .ok()?;
    let code = crate::errors::split_comments(&text).code;
    let mut flat = String::with_capacity(code.len());
    for line in code.lines() {
        let words: Vec<&str> = line.split_whitespace().collect();
        if words.is_empty() {
            continue;
        }
        if !flat.is_empty() && !words[0].starts_with(['.', '?']) {
            flat.push(' ');
        }
        flat.push_str(&words.join(" "));
    }
    if let Some((cut, _)) = flat.char_indices().nth(max) {
        flat.truncate(cut);
        flat.truncate(flat.trim_end().len());
        flat.push('…');
    }
    Some(flat)
}

/// Where `span` ends, at its macro call site for an expansion: its last line and the
/// 1-based column after its last character.
pub fn span_end(tcx: TyCtxt<'_>, span: Span) -> (u32, u32) {
    let loc = tcx
        .sess
        .source_map()
        .lookup_char_pos(span.source_callsite().hi());
    (one_based(loc.line), one_based(loc.col_display + 1))
}

/// A 1-based source position as `u32`, saturating and never 0.
pub fn one_based(value: usize) -> u32 {
    u32::try_from(value).unwrap_or(u32::MAX).max(1)
}
