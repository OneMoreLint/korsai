//! Rule-specific HIR passes. Each runs over the crate on its own after the shared walk
//! (`crate::walk`) and fills its own `CrateFacts` fields.

mod config_fields;
mod passthrough;
mod stubs;
mod swallow;
mod tasks;

use std::path::Path;

use rustc_middle::ty::TyCtxt;

use korsai::wire::{CrateFacts, Role, TargetInfo, WorkspacePlan};

use crate::keys::KeyBuilder;

pub fn run<'tcx>(
    tcx: TyCtxt<'tcx>,
    keys: &KeyBuilder<'_, 'tcx>,
    ws_root: &Path,
    plan: &WorkspacePlan,
    target: &TargetInfo,
    is_test_harness: bool,
    facts: &mut CrateFacts,
) {
    swallow::extract(tcx, keys, ws_root, facts);
    if target.role == Role::Normal && !is_test_harness {
        facts.detached_tasks = tasks::collect(tcx, keys, ws_root);
        facts.stub_fns = stubs::collect(tcx, keys, ws_root);
    }
    config_fields::extract(tcx, plan, target, is_test_harness, facts);
    passthrough::extract(tcx, plan, target, is_test_harness, facts);
}
