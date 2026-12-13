//! Rule-specific HIR passes. Each runs over the crate on its own after the shared walk
//! (`crate::walk`) and fills its own `CrateFacts` fields.

pub(crate) mod bodies;
mod config_fields;
mod passthrough;
mod stubs;
mod swallow;
mod tasks;

use std::path::Path;

use rustc_middle::ty::TyCtxt;

use korsai::wire::CrateFacts;

use crate::keys::KeyBuilder;

pub fn run<'tcx>(
    tcx: TyCtxt<'tcx>,
    keys: &KeyBuilder<'_, 'tcx>,
    ws_root: &Path,
    production: bool,
    facts: &mut CrateFacts,
) {
    if production {
        swallow::extract(tcx, keys, ws_root, facts);
        facts.detached_tasks = tasks::collect(tcx, keys, ws_root);
        facts.stub_fns = stubs::collect(tcx, keys, ws_root);
        passthrough::extract(tcx, keys, ws_root, facts);
        facts.body_hashes = bodies::collect(tcx, keys);
    }
    config_fields::extract(tcx, keys, ws_root, production, facts);
}
