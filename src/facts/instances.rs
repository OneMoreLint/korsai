use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};

use super::program::{
    GenericParam, InstanceArg, InstanceSet, ItemId, ItemKind, Program, TestInstance, TyArg,
};
use super::tree::{NodeKind, Tree};
use crate::wire::{CanonicalKey, CrateFacts, Role, WireArgKind, WireTyArg};

/// Gives each parameter the concrete types it takes, directly and through the parameters of
/// other generic items that pass theirs on.
pub(super) fn instance_sets(program: &Program) -> HashMap<GenericParam, InstanceSet> {
    let markers = markers(program);
    let mut sets: HashMap<GenericParam, InstanceSet> = HashMap::new();
    let mut edges: BTreeMap<GenericParam, BTreeSet<GenericParam>> = BTreeMap::new();
    for instantiation in &program.instantiations {
        let set = sets.entry(instantiation.param).or_default();
        match &instantiation.arg {
            TyArg::Type {
                text,
                hash,
                key,
                kind,
            } => {
                let filler = match kind {
                    WireArgKind::Named => key.is_some_and(|key| markers.contains(&key)),
                    WireArgKind::PhantomData => true,
                    WireArgKind::Unit | WireArgKind::Never => {
                        owned_by(program, instantiation.param, ItemKind::Type)
                    }
                };
                let arg = InstanceArg {
                    text: text.clone(),
                    key: *key,
                    site: Some((instantiation.file, instantiation.line, instantiation.column)),
                    via: None,
                };
                let list = if filler {
                    &mut set.fillers
                } else {
                    &mut set.counted
                };
                keep(list, *hash, arg);
            }
            TyArg::Opaque => set.open = true,
            TyArg::Param(source) if *source == instantiation.param => {}
            TyArg::Param(source) => {
                if program.filled_by_dispatch(source.owner) || program.used_outside(source.owner) {
                    set.open = true;
                } else {
                    edges
                        .entry(*source)
                        .or_default()
                        .insert(instantiation.param);
                }
            }
        }
    }
    let mut work: BTreeSet<GenericParam> = edges.keys().copied().collect();
    while let Some(source) = work.pop_first() {
        let Some(from) = sets.get(&source).cloned() else {
            continue;
        };
        for &target in edges.get(&source).into_iter().flatten() {
            let set = sets.entry(target).or_default();
            let mut grew = !set.open && from.open;
            set.open |= from.open;
            for (into, list) in [
                (&mut set.counted, &from.counted),
                (&mut set.fillers, &from.fillers),
            ] {
                for (&hash, arg) in list {
                    let arg = InstanceArg {
                        text: arg.text.clone(),
                        key: arg.key,
                        site: None,
                        via: Some(source),
                    };
                    grew |= keep(into, hash, arg);
                }
            }
            if grew {
                work.insert(target);
            }
        }
    }
    sets
}

fn owned_by(program: &Program, param: GenericParam, kind: ItemKind) -> bool {
    program
        .item(param.owner)
        .is_some_and(|item| item.kind == kind)
}

fn keep(list: &mut BTreeMap<u64, InstanceArg>, hash: u64, arg: InstanceArg) -> bool {
    if list.len() >= InstanceSet::KEPT || list.contains_key(&hash) {
        return false;
    }
    list.insert(hash, arg);
    true
}

/// Workspace types without fields or variants that are the argument of one parameter only:
/// they exist to fill it. The parameters of an `impl` block repeat those of its type and do
/// not count.
fn markers(program: &Program) -> HashSet<ItemId> {
    let with_members: HashSet<ItemId> = program
        .items
        .iter()
        .filter(|item| matches!(item.kind, ItemKind::Field | ItemKind::Variant))
        .filter_map(|item| item.parent)
        .collect();
    let mut uses: HashMap<ItemId, HashSet<GenericParam>> = HashMap::new();
    for instantiation in &program.instantiations {
        if let TyArg::Type { key: Some(key), .. } = instantiation.arg
            && !owned_by(program, instantiation.param, ItemKind::Impl)
        {
            uses.entry(key).or_default().insert(instantiation.param);
        }
    }
    uses.into_iter()
        .filter(|(key, params)| {
            params.len() == 1
                && !with_members.contains(key)
                && program
                    .item(*key)
                    .is_some_and(|item| item.kind == ItemKind::Type)
        })
        .map(|(key, _)| key)
        .collect()
}

/// The concrete types test code gives type parameters, directly or through other generic
/// items that forward their parameters, for both the test-use exemption and finding evidence.
pub(super) fn merge_test_instances(
    crates: &[CrateFacts],
    key_to_id: &HashMap<CanonicalKey, ItemId>,
    program: &mut Program,
) {
    const MAX_TEST_INSTANCES: usize = 32;

    let mut edges: BTreeMap<GenericParam, BTreeSet<GenericParam>> = BTreeMap::new();
    for instantiation in &program.instantiations {
        if let TyArg::Param(source) = instantiation.arg
            && source != instantiation.param
        {
            edges.entry(source).or_default().insert(instantiation.param);
        }
    }

    for krate in crates {
        let package = program
            .tree
            .child(Tree::root(), NodeKind::Package, &krate.package);
        let all_test = krate.role != Some(Role::Normal)
            || krate.is_test_harness
            || program.dev_only_packages.contains(&package);
        for raw in krate
            .instantiations
            .iter()
            .filter(|raw| all_test || raw.test)
        {
            let Some(owner) = key_to_id.get(&raw.param.owner).copied() else {
                continue;
            };
            let param = GenericParam {
                owner,
                index: raw.param.index,
            };
            match &raw.arg {
                WireTyArg::Type {
                    text,
                    hash,
                    key,
                    kind,
                } => {
                    let place = TestInstance {
                        text: text.clone(),
                        key: key.as_ref().and_then(|key| key_to_id.get(key).copied()),
                        kind: *kind,
                        path: raw.file.clone(),
                        line: raw.line,
                    };
                    let known = program
                        .test_instances
                        .entry(param)
                        .or_default()
                        .entry(*hash)
                        .or_insert_with(|| place.clone());
                    if (&place.path, place.line) < (&known.path, known.line) {
                        *known = place;
                    }
                }
                WireTyArg::Param(source) => {
                    if let Some(&source_owner) = key_to_id.get(&source.owner) {
                        let source = GenericParam {
                            owner: source_owner,
                            index: source.index,
                        };
                        if source != param {
                            edges.entry(source).or_default().insert(param);
                        }
                    }
                }
                WireTyArg::Opaque => {}
            }
        }
    }

    let mut work: BTreeSet<GenericParam> = program
        .test_instances
        .keys()
        .copied()
        .filter(|param| edges.contains_key(param))
        .collect();
    while let Some(source) = work.pop_first() {
        let Some(from) = program.test_instances.get(&source).cloned() else {
            continue;
        };
        for &target in edges.get(&source).into_iter().flatten() {
            let entry = program.test_instances.entry(target).or_default();
            let mut grew = false;
            for (&hash, place) in &from {
                if let Some(known) = entry.get_mut(&hash) {
                    if (&place.path, place.line) < (&known.path, known.line) {
                        *known = place.clone();
                        grew = true;
                    }
                } else if entry.len() < MAX_TEST_INSTANCES {
                    entry.insert(hash, place.clone());
                    grew = true;
                }
            }
            if grew && edges.contains_key(&target) {
                work.insert(target);
            }
        }
    }
}
