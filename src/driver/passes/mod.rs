//! Rule-specific HIR passes. Each runs over the crate on its own after the shared walk
//! (`crate::walk`) and fills its own `CrateFacts` fields.

mod awaits;
pub(crate) mod bodies;
mod config_fields;
mod passthrough;
mod stubs;
mod swallow;
mod tasks;

use rustc_middle::ty::TyCtxt;

use korsai::models::schema::ActiveModels;
use korsai::wire::{CrateFacts, TargetKind};

use crate::files::FilePathCache;
use crate::keys::KeyBuilder;

pub fn run<'tcx>(
    tcx: TyCtxt<'tcx>,
    keys: &KeyBuilder<'_, 'tcx>,
    models: &ActiveModels,
    paths: &FilePathCache,
    production: bool,
    target_kind: TargetKind,
    facts: &mut CrateFacts,
) {
    if production {
        swallow::extract(tcx, keys, models, paths, facts);
        if target_kind != TargetKind::Example {
            facts.detached_tasks = tasks::collect(tcx, keys, models, paths);
            facts.held_across_await = awaits::collect(tcx, keys, models, paths);
            facts.stub_fns = stubs::collect(tcx, keys, models, paths);
        }
        passthrough::extract(tcx, keys, models, paths, facts);
        facts.body_hashes = bodies::collect(tcx, keys);
    }
    config_fields::extract(tcx, keys, models, paths, production, facts);
}
