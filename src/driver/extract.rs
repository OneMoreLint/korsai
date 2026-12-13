use std::path::Path;

use rustc_middle::ty::TyCtxt;

use korsai::wire::{CrateFacts, Role, TargetInfo, WorkspacePlan};

use super::blocking::BlockingCalls;
use super::body::WrapperFns;
use super::clock::Clocks;
use super::files::relative_path;
use super::items::Definitions;
use super::keys::KeyBuilder;
use super::refs::{MacroUses, References};
use super::scan::CrateScan;
use super::sites::Sites;
use super::swallowed::SwallowedErrors;
use super::walk::Walker;

pub fn extract(
    tcx: TyCtxt<'_>,
    plan: &WorkspacePlan,
    target: &TargetInfo,
    is_test_harness: bool,
) -> CrateFacts {
    let keys = KeyBuilder::new(tcx, plan, target);
    let ws_root = Path::new(&plan.workspace_root);
    let manifest_dir = plan
        .packages
        .iter()
        .find(|p| p.package == target.package)
        .map_or(plan.workspace_root.as_str(), |p| p.manifest_dir.as_str());
    let test_target = target.role != Role::Normal;

    let mut scan = CrateScan::new(tcx, &keys, ws_root, target);
    let module_files = std::mem::take(&mut scan.module_files);
    let mut facts = CrateFacts {
        package: target.package.clone(),
        target_src: relative_path(ws_root, Path::new(&target.src_path))
            .unwrap_or_else(|| target.src_path.clone()),
        role: Some(target.role),
        target_kind: target.target_kind,
        is_test_harness,
        modules: std::mem::take(&mut scan.modules),
        ..CrateFacts::default()
    };

    let sites = Sites::new(tcx, ws_root, Path::new(manifest_dir), module_files);
    let mut walker = Walker::new(tcx, &keys, &scan, test_target, sites);
    // Collectors finish in this order; `Clocks` reads the items and references.
    walker.add(Definitions::new(&scan, test_target));
    walker.add(SwallowedErrors::default());
    walker.add(BlockingCalls::default());
    walker.add(References::default());
    walker.add(WrapperFns::default());
    if target.role == Role::Normal && !is_test_harness {
        walker.add(MacroUses::default());
    }
    walker.add(Clocks::new(target.role, is_test_harness));
    walker.walk_crate();
    walker.finish(&mut facts);
    facts
}
