//! References to workspace definitions: what keeps items alive and ties modules together.

use std::collections::BTreeSet;

use rustc_hir::def::Res;
use rustc_hir::def_id::DefId;

use korsai::wire::{CanonicalKey, CrateFacts, RawRef};

use super::walk::{Collector, Cx, RefSite, Reference};

#[derive(Default)]
pub struct References {
    references: Vec<RawRef>,
}

impl<'tcx> Collector<'tcx> for References {
    fn reference(&mut self, cx: &mut Cx<'_, 'tcx>, reference: &Reference) {
        let def_id: DefId = match reference.res {
            Res::Def(_, def_id) | Res::SelfTyAlias { alias_to: def_id, .. } | Res::SelfCtor(def_id) => def_id,
            _ => return,
        };
        // A reference expanded from another package's macro (`common::log_event!` expanding to
        // `$crate::telemetry::emit(..)`) still keeps its target alive; it is recorded at the
        // user's call site and flagged so structural rules can ignore it.
        let foreign_macro = cx.sites.written_by_another_package(reference.span);
        let Some(item) = cx.keys.key_for_def(def_id) else {
            return;
        };
        let span = if foreign_macro {
            reference.span.source_callsite()
        } else {
            reference.span
        };
        let Some(site) = cx.sites.position(span, cx.scope) else {
            return;
        };
        self.references.push(RawRef {
            file: site.file,
            line: site.line,
            column: site.column,
            from: cx.scope.module(),
            holder: cx.scope.holder(),
            item,
            access: reference.access,
            result: reference.result,
            test: cx.scope.test,
            offloaded: cx.scope.in_offload,
            foreign_macro,
        });
    }

    fn finish(self: Box<Self>, facts: &mut CrateFacts) {
        facts.references = self.references;
    }
}

/// Workspace items that derives and other packages' item macros use: they are alive even when
/// the user's code never names them.
#[derive(Default)]
pub struct MacroUses {
    used: BTreeSet<CanonicalKey>,
}

impl<'tcx> Collector<'tcx> for MacroUses {
    fn generated(&self) -> bool {
        true
    }

    fn reference(&mut self, cx: &mut Cx<'_, 'tcx>, reference: &Reference) {
        let named = matches!(
            reference.site,
            RefSite::Type
                | RefSite::PatStruct
                | RefSite::Path
                | RefSite::Callee
                | RefSite::Struct
                | RefSite::Method
        );
        if named
            && let Res::Def(_, def_id) = reference.res
            && let Some(key) = cx.keys.key_for_def(def_id)
        {
            self.used.insert(key);
        }
    }

    fn finish(self: Box<Self>, facts: &mut CrateFacts) {
        facts.derive_used = self.used.into_iter().collect();
    }
}
