use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};

use super::program::{GenericParam, InstanceArg, InstanceSet, ItemId, ItemKind, Program, TyArg};
use crate::wire::WireArgKind;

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
