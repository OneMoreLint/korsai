use std::collections::{BTreeSet, HashMap};
use std::path::{Path, PathBuf};

use rustc_middle::ty::TyCtxt;
use rustc_span::{BytePos, ExpnKind, MacroKind, SourceFile, Span};

use korsai::wire::RawFile;

use crate::files::{
    file_name_to_path, file_stats, one_based, relative_path, span_file_path, span_location,
};

/// A place in the workspace: a path relative to the workspace root, a 1-based line and a
/// 1-based character column.
pub struct Site {
    pub file: String,
    pub line: u32,
    pub column: u32,
    /// The last line and the column after the last character.
    pub end: (u32, u32),
}

/// Turns spans into workspace locations, and records the workspace files that facts point into
/// beyond the crate's module files (`include!`d files, files of local macros).
pub struct Sites<'tcx> {
    tcx: TyCtxt<'tcx>,
    ws_root: PathBuf,
    manifest_dir: PathBuf,
    files: HashMap<BytePos, Option<PathBuf>>,
    known: BTreeSet<String>,
    /// Files outside the module files, in the order the walk first reached them.
    included: Vec<RawFile>,
}

impl<'tcx> Sites<'tcx> {
    pub fn new(
        tcx: TyCtxt<'tcx>,
        ws_root: &Path,
        manifest_dir: &Path,
        module_files: BTreeSet<String>,
    ) -> Sites<'tcx> {
        Sites {
            tcx,
            ws_root: ws_root.to_path_buf(),
            manifest_dir: manifest_dir.to_path_buf(),
            files: HashMap::new(),
            known: module_files,
            included: Vec::new(),
        }
    }

    fn cached_file_path(&mut self, file: &SourceFile) -> Option<PathBuf> {
        self.files
            .entry(file.start_pos)
            .or_insert_with(|| file_name_to_path(&file.name))
            .clone()
    }

    /// Where code at `span` is written: an `include!`d workspace file keeps its own place,
    /// other macro expansions point at their call site. `None` outside the workspace. A file
    /// seen for the first time is recorded under `module`, as test code or not.
    pub fn position(&mut self, span: Span, module: &[String], test: bool) -> Option<Site> {
        let source_map = self.tcx.sess.source_map();
        let keeps_own_place = !span.from_expansion()
            || (is_include(span) && {
                let file = source_map.lookup_source_file(span.lo());
                self.cached_file_path(&file)
                    .is_some_and(|path| path.starts_with(&self.ws_root))
            });
        let effective = if keeps_own_place {
            span
        } else {
            span.source_callsite()
        };
        let loc = source_map.lookup_char_pos(effective.lo());
        let end = source_map.lookup_char_pos(effective.hi());
        let abs = self.cached_file_path(&loc.file)?;
        let rel = relative_path(&self.ws_root, &abs)?;
        if !self.known.contains(&rel) {
            let (lines, generated) = file_stats(&abs);
            self.known.insert(rel.clone());
            self.included.push(RawFile {
                path: rel.clone(),
                module: module.to_vec(),
                test,
                lines,
                generated,
            });
        }
        Some(Site {
            file: rel,
            line: one_based(loc.line),
            column: one_based(loc.col_display + 1),
            end: (one_based(end.line), one_based(end.col_display + 1)),
        })
    }

    /// Where the text of `span` is, also inside the body of a macro, without recording the
    /// file. `None` outside the workspace.
    pub fn text_position(&mut self, span: Span) -> Option<Site> {
        let source_map = self.tcx.sess.source_map();
        let loc = source_map.lookup_char_pos(span.lo());
        let end = source_map.lookup_char_pos(span.hi());
        let abs = self.cached_file_path(&loc.file)?;
        Some(Site {
            file: relative_path(&self.ws_root, &abs)?,
            line: one_based(loc.line),
            column: one_based(loc.col_display + 1),
            end: (one_based(end.line), one_based(end.col_display + 1)),
        })
    }

    /// Where a definition is written, its macro call site for an expansion; the file is
    /// `None` outside the workspace.
    pub fn definition(&self, span: Span) -> (Option<String>, u32, u32) {
        span_location(self.tcx, &self.ws_root, span)
    }

    /// Code another package wrote: an expansion (other than `include!`) whose own span lies
    /// outside this package, e.g. the body of a dependency's `macro_rules!`.
    pub fn written_by_another_package(&self, span: Span) -> bool {
        if !span.from_expansion() || is_include(span) {
            return false;
        }
        let Some(file) = span_file_path(self.tcx.sess.source_map(), span) else {
            return true;
        };
        !file.starts_with(&self.manifest_dir)
    }

    pub fn into_included(self) -> Vec<RawFile> {
        self.included
    }
}

fn is_include(span: Span) -> bool {
    matches!(
        span.ctxt().outer_expn_data().kind,
        ExpnKind::Macro(MacroKind::Bang, name) if name.as_str() == "include"
    )
}
