//! `held-across-await` facts: non-suspendable guards (`tracing::span::Entered` /
//! `EnteredSpan`, sync lock guards, `RefCell` borrows, and modeled guard types) kept alive
//! across `.await` suspension points in production async code, extracted from rustc's MIR
//! `CoroutineLayout`.

use std::collections::{BTreeMap, BTreeSet, HashSet};
use std::path::Path;

use rustc_hir::def_id::DefId;
use rustc_hir::{CoroutineDesugaring, CoroutineKind};
use rustc_middle::ty::{self, Ty, TyCtxt};

use korsai::models::schema::ActiveModels;
use korsai::wire::{RawAwaitSite, RawHeldAcrossAwait};

use crate::files::{span_end, span_location};
use crate::keys::KeyBuilder;
use crate::paths;

/// Built-in `std` and `core` guard types that must not stay alive across `.await`.
const STD_GUARDS: [&str; 8] = [
    "std::sync::MutexGuard",
    "std::sync::MappedMutexGuard",
    "std::sync::RwLockReadGuard",
    "std::sync::RwLockWriteGuard",
    "std::sync::MappedRwLockReadGuard",
    "std::sync::MappedRwLockWriteGuard",
    "core::cell::Ref",
    "core::cell::RefMut",
];

/// Owning standard collection wrappers whose type argument holds owned elements.
const OWNING_COLLECTIONS: [&str; 6] = [
    "alloc::vec::Vec",
    "alloc::collections::VecDeque",
    "alloc::collections::LinkedList",
    "alloc::collections::BTreeMap",
    "std::collections::HashMap",
    "smallvec::SmallVec",
];

/// Number of non-suspend variants in rustc's `CoroutineLayout`:
/// `0 = Unresumed`, `1 = Returned`, `2 = Panicked`. Variant indices `>= 3` are suspend points.
const RESERVED_COROUTINE_VARIANTS: usize = 3;

const MAX_TYPE_DEPTH: usize = 8;

pub fn collect(
    tcx: TyCtxt<'_>,
    keys: &KeyBuilder<'_, '_>,
    models: &ActiveModels,
    ws_root: &Path,
) -> Vec<RawHeldAcrossAwait> {
    if tcx.dcx().has_errors().is_some() {
        return Vec::new();
    }
    let mut grouped: BTreeMap<GroupKey, GroupValue> = BTreeMap::new();

    for &local_def_id in tcx.mir_keys(()) {
        if !matches!(
            tcx.coroutine_kind(local_def_id),
            Some(CoroutineKind::Desugared(
                CoroutineDesugaring::Async | CoroutineDesugaring::AsyncGen,
                _
            ))
        ) {
            continue;
        }
        let def_id = local_def_id.to_def_id();
        if !tcx.is_mir_available(def_id) {
            continue;
        }
        let body = tcx.optimized_mir(def_id);
        let Some(layout) = body.coroutine_layout_raw() else {
            continue;
        };

        // Pre-classify each saved local in this coroutine once.
        let mut forbidden: BTreeMap<usize, String> = BTreeMap::new();
        for (saved_local, saved_ty) in layout.field_tys.iter_enumerated() {
            let mut visited = HashSet::new();
            if let Some(hit) = find_guard(tcx, saved_ty.ty, models, 0, &mut visited) {
                forbidden.insert(saved_local.as_usize(), hit);
            }
        }
        if forbidden.is_empty() {
            continue;
        }

        let module = keys.module_path(def_id);
        let holder = keys.holder(def_id);

        // Inspect only real suspend variants (indices >= RESERVED_COROUTINE_VARIANTS).
        for (variant_idx, fields) in layout
            .variant_fields
            .iter_enumerated()
            .skip(RESERVED_COROUTINE_VARIANTS)
        {
            let await_span = layout.variant_source_info[variant_idx].span;
            let await_loc = match span_location(tcx, ws_root, await_span) {
                (Some(file), line, column) => Some(RawAwaitSite { file, line, column }),
                _ => None,
            };

            for &saved_local in fields {
                let Some(guard_type) = forbidden.get(&saved_local.as_usize()) else {
                    continue;
                };
                let guard_span = layout.field_tys[saved_local].source_info.span;
                let (loc_span, file, line, column) = match span_location(tcx, ws_root, guard_span) {
                    (Some(file), line, column) => (guard_span, file, line, column),
                    _ => match &await_loc {
                        Some(site) => (await_span, site.file.clone(), site.line, site.column),
                        None => continue,
                    },
                };
                let key = GroupKey {
                    file,
                    line,
                    column,
                    guard_type: guard_type.clone(),
                };
                let entry = grouped.entry(key).or_insert_with(|| GroupValue {
                    end: span_end(tcx, loc_span),
                    module: module.clone(),
                    holder: holder.clone(),
                    await_sites: BTreeSet::new(),
                });
                if let Some(site) = &await_loc {
                    entry.await_sites.insert(site.clone());
                }
            }
        }
    }

    grouped
        .into_iter()
        .map(|(key, value)| RawHeldAcrossAwait {
            file: key.file,
            line: key.line,
            column: key.column,
            end: value.end,
            module: value.module,
            holder: value.holder,
            guard_type: key.guard_type,
            await_sites: value.await_sites.into_iter().collect(),
        })
        .collect()
}

#[derive(PartialEq, Eq, PartialOrd, Ord)]
struct GroupKey {
    file: String,
    line: u32,
    column: u32,
    guard_type: String,
}

struct GroupValue {
    end: (u32, u32),
    module: Vec<String>,
    holder: Option<korsai::wire::CanonicalKey>,
    await_sites: BTreeSet<RawAwaitSite>,
}

/// Checks whether `ty` is (or owns by value) a non-suspendable guard type.
fn find_guard<'tcx>(
    tcx: TyCtxt<'tcx>,
    ty: Ty<'tcx>,
    models: &ActiveModels,
    depth: usize,
    visited: &mut HashSet<DefId>,
) -> Option<String> {
    if depth > MAX_TYPE_DEPTH {
        return None;
    }
    match ty.kind() {
        ty::Adt(adt, args) => {
            let did = adt.did();
            if let Some(&path) = paths::lookup(tcx, did, &STD_GUARDS, |&entry| entry) {
                return Some(path.to_owned());
            }
            if let Some(matched) = paths::lookup_set(tcx, did, &models.held_across_await.types) {
                return Some(paths::display_matched_call(tcx, did, matched));
            }
            if adt.is_phantom_data() {
                return None;
            }
            if adt.is_box() || paths::lookup(tcx, did, &OWNING_COLLECTIONS, |&p| p).is_some() {
                return args
                    .types()
                    .find_map(|inner| find_guard(tcx, inner, models, depth + 1, visited));
            }
            if (adt.is_struct() || adt.is_enum()) && visited.insert(did) {
                let found = adt.all_fields().find_map(|field| {
                    let field_ty = field.ty(tcx, args).skip_normalization();
                    find_guard(tcx, field_ty, models, depth + 1, visited)
                });
                visited.remove(&did);
                return found;
            }
            None
        }
        ty::Tuple(elems) => elems
            .iter()
            .find_map(|elem| find_guard(tcx, elem, models, depth + 1, visited)),
        ty::Array(elem, _) => find_guard(tcx, elem, models, depth + 1, visited),
        ty::Closure(_, args) => args
            .as_closure()
            .upvar_tys()
            .iter()
            .find_map(|upvar| find_guard(tcx, upvar, models, depth + 1, visited)),
        _ => None,
    }
}
