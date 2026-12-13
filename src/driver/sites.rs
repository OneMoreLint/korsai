use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

use rustc_middle::ty::TyCtxt;
use rustc_span::{ExpnKind, MacroKind, Span};

use korsai::wire::RawFile;

use super::files::{file_name_to_path, file_stats, relative_path, span_file_path};
use super::walk::Scope;

/// A place in the workspace: a path relative to the workspace root, a 1-based line and a
/// 1-based character column.
pub struct Site {
    pub file: String,
    pub line: u32,
    pub column: u32,
}

/// Turns spans into workspace locations, and records the workspace files that facts point into
/// beyond the crate's module files (`include!`d files, files of local macros).
pub struct Sites<'tcx> {
    tcx: TyCtxt<'tcx>,
    ws_root: PathBuf,
    manifest_dir: PathBuf,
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
            known: module_files,
            included: Vec::new(),
        }
    }

    /// Where code at `span` is written: an `include!`d workspace file keeps its own place,
    /// other macro expansions point at their call site. `None` outside the workspace. A file
    /// seen for the first time is recorded under the module and test flag of `scope`.
    pub fn position(&mut self, span: Span, scope: &Scope<'_>) -> Option<Site> {
        let source_map = self.tcx.sess.source_map();
        let keeps_own_place = !span.from_expansion()
            || (is_include(span)
                && span_file_path(source_map, span).is_some_and(|file| file.starts_with(&self.ws_root)));
        let effective = if keeps_own_place {
            span
        } else {
            span.source_callsite()
        };
        let loc = source_map.lookup_char_pos(effective.lo());
        let abs = file_name_to_path(&loc.file.name)?;
        let rel = relative_path(&self.ws_root, &abs)?;
        if self.known.insert(rel.clone()) {
            let (lines, generated) = file_stats(&abs);
            self.included.push(RawFile {
                path: rel.clone(),
                module: scope.module(),
                test: scope.test,
                lines,
                generated,
            });
        }
        Some(Site {
            file: rel,
            line: one_based(loc.line),
            column: one_based(loc.col_display + 1),
        })
    }

    /// Where a definition is written, its macro call site for an expansion; the file is
    /// `None` outside the workspace.
    pub fn definition(&self, span: Span) -> (Option<String>, u32, u32) {
        let effective = if span.from_expansion() {
            span.source_callsite()
        } else {
            span
        };
        let loc = self.tcx.sess.source_map().lookup_char_pos(effective.lo());
        let file = file_name_to_path(&loc.file.name).and_then(|abs| relative_path(&self.ws_root, &abs));
        (file, one_based(loc.line), one_based(loc.col_display + 1))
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

fn one_based(value: usize) -> u32 {
    u32::try_from(value).unwrap_or(u32::MAX).max(1)
}
