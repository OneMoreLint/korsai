use std::collections::{HashMap, HashSet};

use super::program::{FileId, ItemId, LockSection, Program};
use super::tree::{NodeId, NodeKind, Tree};
use crate::wire::{CanonicalKey, CrateFacts, RawLockSection, WireLock, WireSection};

type Seen = (FileId, u32, u32, (u32, u32), Option<ItemId>, WireLock);

/// Acquisitions of locks in production code, one per place and lock. `site` finds the file
/// and the holder of a fact that production code writes.
pub fn merge(
    crates: &[CrateFacts],
    key_to_id: &HashMap<CanonicalKey, ItemId>,
    program: &mut Program,
    mut site: impl FnMut(&mut Program, NodeId, &RawLockSection) -> Option<(FileId, Option<ItemId>)>,
) {
    let mut seen: HashSet<Seen> = HashSet::new();
    for krate in crates {
        if !krate.is_production_unit() {
            continue;
        }
        let package = program
            .tree
            .child(Tree::root(), NodeKind::Package, &krate.package);
        for raw in &krate.lock_sections {
            let Some((file, holder)) = site(program, package, raw) else {
                continue;
            };
            if !seen.insert((
                file,
                raw.line,
                raw.column,
                raw.end,
                holder,
                raw.lock.clone(),
            )) {
                continue;
            }
            let (mut blocker, keys) = match &raw.verdict {
                WireSection::Clean { callees } => (None, callees),
                WireSection::Unknown {
                    reason,
                    at,
                    callees,
                } => (Some((reason.clone(), at.clone())), callees),
            };
            let callees: Vec<ItemId> = keys
                .iter()
                .filter_map(|key| key_to_id.get(key).copied())
                .collect();
            if callees.len() != keys.len() && blocker.is_none() {
                blocker = Some((
                    "a callee is not part of the analysed workspace".to_owned(),
                    format!("{}:{}", raw.file, raw.line),
                ));
            }
            program.lock_sections.push(LockSection {
                file,
                line: raw.line,
                column: raw.column,
                holder,
                lock: raw.lock.clone(),
                unwrapped_at: raw.unwrapped_at,
                scope: raw.scope,
                blocker,
                callees,
            });
        }
    }
}
