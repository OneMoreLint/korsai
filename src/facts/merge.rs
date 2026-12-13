use std::collections::{HashMap, HashSet};

use super::program::{
    BlockingCall, ClockUse, CrateAllow, FieldFacts, File, FileId, Gate, Item, ItemId, ItemKind,
    Program, Reference, Shape, SwallowedError, TraitImpl, TraitInfo, Wrapper,
};
use super::program::{ConfigField, FieldReads};
use super::program::{DetachedTask, LogSwallow, SourceErasure, StubFn};
use super::tree::{NodeId, NodeKind, Tree};
use crate::wire::TargetKind;
use crate::wire::{
    CanonicalKey, CrateFacts, RawAccessor, RawForwarder, RawItem, Role, WireAccess, WireFieldFacts,
    WireItemKind, WireShape, intern_clock_call,
};
use crate::wire::{RawLayerFn, WireLayer};
use std::collections::BTreeMap;

type RefDedupKey = (
    FileId,
    u32,
    NodeId,
    Option<ItemId>,
    ItemId,
    WireAccess,
    Option<WireAccess>,
    bool,
);

pub fn merge(
    mut crates: Vec<CrateFacts>,
    publishable: &HashSet<String>,
    registry: &HashSet<String>,
    dev_only: &HashSet<String>,
) -> Program {
    crates.sort_by(|a, b| {
        (a.target_kind, a.is_test_harness, &a.package, &a.target_src).cmp(&(
            b.target_kind,
            b.is_test_harness,
            &b.package,
            &b.target_src,
        ))
    });
    fold_targets(&mut crates);

    let mut program = Program::default();
    let file_ids = merge_modules_and_files(&crates, &mut program);
    for pkg in publishable {
        let node = program.tree.child(Tree::root(), NodeKind::Package, pkg);
        program.publishable_packages.insert(node);
    }
    for pkg in dev_only {
        let node = program.tree.child(Tree::root(), NodeKind::Package, pkg);
        program.dev_only_packages.insert(node);
    }
    let key_to_id = merge_items(&crates, &file_ids, &mut program);
    let (accesses, raw_forwarders, raw_accessors) =
        merge_references_and_clocks(&crates, &file_ids, &key_to_id, &mut program);
    merge_anti_slop_facts(&crates, &file_ids, &key_to_id, &mut program);
    merge_config_and_layers(&crates, publishable, registry, &mut program);

    program.wrappers = resolve_wrappers(&key_to_id, &raw_forwarders, &raw_accessors);
    relax(&mut program, &accesses);
    program
        .clock_uses
        .sort_by(|a, b| (a.file, a.line, a.call).cmp(&(b.file, b.line, b.call)));
    program
}

/// Where an item is defined: file and line.
type Defined = (Option<String>, u32);

/// The `bin:<name>`-style segment a non-library target's facts start with, read off its root
/// module (the driver records the crate root first).
fn target_segment(krate: &CrateFacts) -> Option<&str> {
    match krate.modules.first().map(|root| root.path.as_slice()) {
        Some([segment]) if segment.contains(':') => Some(segment),
        _ => None,
    }
}

/// Folds non-library targets into their package's plain namespace where that is safe.
///
/// The driver keys a non-library target's own items under a leading segment (`bin:tool`), so
/// a binary's `mod util` never merges with the library's `mod util`. Most targets do not need
/// it: a lone binary, an integration test, or a target sharing a file with the library through
/// `#[path]`/`include!` defines nothing that disagrees with the package. A target is folded
/// (segment dropped from all its keys and paths) when every item it defines is either unknown to
/// the package so far or already defined at the same file and line, i.e. is the same definition. Targets
/// are visited in crate order (library first), and all passes of one target (normal and
/// `--test`) are decided together so they keep agreeing on keys.
fn fold_targets(crates: &mut [CrateFacts]) {
    // Several definitions can share a key (split `impl Foo` blocks), so a key maps to every place
    // it is defined at.
    let mut namespace: HashMap<(String, CanonicalKey), HashSet<Defined>> = HashMap::new();
    let mut targets: Vec<(String, String)> = Vec::new();
    for krate in crates.iter() {
        match target_segment(krate) {
            None => {
                for item in &krate.items {
                    namespace
                        .entry((krate.package.clone(), item.key.clone()))
                        .or_default()
                        .insert((item.file.clone(), item.line));
                }
            }
            Some(segment) => {
                let target = (krate.package.clone(), segment.to_owned());
                if !targets.contains(&target) {
                    targets.push(target);
                }
            }
        }
    }
    let mut folded: HashSet<(String, String)> = HashSet::new();
    for (package, segment) in targets {
        let items: Vec<(CanonicalKey, Defined)> = crates
            .iter()
            .filter(|k| k.package == package && target_segment(k) == Some(segment.as_str()))
            .flat_map(|k| &k.items)
            .map(|item| {
                let mut key = item.key.clone();
                unsegment_key(&mut key, &package, &segment);
                (key, (item.file.clone(), item.line))
            })
            .collect();
        let agrees = items.iter().all(|(key, at)| {
            namespace
                .get(&(package.clone(), key.clone()))
                .is_none_or(|known| known.contains(at))
        });
        if agrees {
            for (key, at) in items {
                namespace
                    .entry((package.clone(), key))
                    .or_default()
                    .insert(at);
            }
            folded.insert((package, segment));
        }
    }
    for krate in crates.iter_mut() {
        let Some(segment) = target_segment(krate).map(str::to_owned) else {
            continue;
        };
        if folded.contains(&(krate.package.clone(), segment.clone())) {
            unsegment_crate(krate, &segment);
        }
    }
}

fn unsegment_path(path: &mut Vec<String>, segment: &str) {
    if path.first().is_some_and(|first| first == segment) {
        path.remove(0);
    }
}

fn unsegment_key(key: &mut CanonicalKey, package: &str, segment: &str) {
    if key.package == package {
        unsegment_path(&mut key.module, segment);
    }
}

fn unsegment_crate(krate: &mut CrateFacts, segment: &str) {
    let package = krate.package.clone();
    let key = |key: &mut CanonicalKey| unsegment_key(key, &package, segment);
    let keys = |list: &mut Vec<CanonicalKey>| list.iter_mut().for_each(key);
    let path = |path: &mut Vec<String>| unsegment_path(path, segment);
    for module in &mut krate.modules {
        path(&mut module.path);
    }
    for file in &mut krate.files {
        path(&mut file.module);
    }
    for item in &mut krate.items {
        key(&mut item.key);
        path(&mut item.owner);
        item.parent.iter_mut().for_each(key);
    }
    for raw in &mut krate.references {
        path(&mut raw.from);
        raw.holder.iter_mut().for_each(key);
        key(&mut raw.item);
    }
    for raw in &mut krate.forwarders {
        key(&mut raw.item);
        key(&mut raw.target);
        keys(&mut raw.fields);
    }
    for raw in &mut krate.accessors {
        key(&mut raw.item);
        keys(&mut raw.lent);
        keys(&mut raw.copied);
        keys(&mut raw.stored);
    }
    for raw in &mut krate.clocks {
        path(&mut raw.module);
        raw.holder.iter_mut().for_each(key);
    }
    for raw in &mut krate.swallowed_errors {
        path(&mut raw.module);
        raw.holder.iter_mut().for_each(key);
    }
    for raw in &mut krate.blocking_calls {
        path(&mut raw.module);
        raw.holder.iter_mut().for_each(key);
    }
    for raw in &mut krate.traits {
        key(&mut raw.key);
    }
    for raw in &mut krate.trait_impls {
        key(&mut raw.impl_key);
        key(&mut raw.trait_key);
    }
    keys(&mut krate.derive_used);
    for raw in &mut krate.log_swallows {
        path(&mut raw.module);
        raw.holder.iter_mut().for_each(key);
    }
    for raw in &mut krate.source_erasures {
        path(&mut raw.module);
        raw.holder.iter_mut().for_each(key);
    }
    for raw in &mut krate.detached_tasks {
        path(&mut raw.module);
        raw.holder.iter_mut().for_each(key);
    }
    for raw in &mut krate.stub_fns {
        path(&mut raw.module);
        key(&mut raw.item);
    }
    for raw in &mut krate.config_fields {
        key(&mut raw.field);
        key(&mut raw.owner);
        keys(&mut raw.nested);
    }
    for raw in &mut krate.field_reads {
        key(&mut raw.field);
    }
    for raw in &mut krate.config_uses {
        key(&mut raw.owner);
    }
    for raw in &mut krate.layer_fns {
        key(&mut raw.item);
        unsegment_layer(&mut raw.layer, &package, segment);
        if let Some((target, layer)) = &mut raw.target {
            key(target);
            unsegment_layer(layer, &package, segment);
        }
    }
    for raw in &mut krate.layer_types {
        key(&mut raw.key);
    }
}

fn unsegment_layer(layer: &mut WireLayer, package: &str, segment: &str) {
    match layer {
        WireLayer::Type(key) | WireLayer::Trait(key) => unsegment_key(key, package, segment),
        WireLayer::Module {
            package: owner,
            path,
        } => {
            if owner == package {
                unsegment_path(path, segment);
            }
        }
    }
}

fn merge_modules_and_files(
    crates: &[CrateFacts],
    program: &mut Program,
) -> HashMap<String, FileId> {
    let mut module_flags: HashMap<NodeId, (bool, bool)> = HashMap::new();
    let mut file_ids: HashMap<String, FileId> = HashMap::new();
    let mut file_flags: HashMap<FileId, (bool, bool)> = HashMap::new();
    let mut inline_mods: HashMap<NodeId, (String, usize)> = HashMap::new();

    for krate in crates {
        let role = krate.role.unwrap_or(Role::Normal);
        let package = program
            .tree
            .child(Tree::root(), NodeKind::Package, &krate.package);
        for module in &krate.modules {
            let node = ensure_module(&mut program.tree, package, &module.path);
            let test = role != Role::Normal || krate.is_test_harness || module.test_only;
            mark_flag(module_flags.entry(node).or_default(), test);
            if let Some((ref file_path, span_lines)) = module.inline_in_file {
                inline_mods
                    .entry(node)
                    .or_insert_with(|| (file_path.clone(), span_lines));
            }
            if let Some(path) = &module.file {
                let file_id = register_file(
                    program,
                    &mut file_ids,
                    path,
                    node,
                    module.lines,
                    module.generated,
                );
                mark_flag(file_flags.entry(file_id).or_default(), test);
            }
        }
        for file in &krate.files {
            let node = ensure_module(&mut program.tree, package, &file.module);
            let test = role != Role::Normal || krate.is_test_harness || file.test;
            let file_id = register_file(
                program,
                &mut file_ids,
                &file.path,
                node,
                file.lines,
                file.generated,
            );
            mark_flag(file_flags.entry(file_id).or_default(), test);
        }
    }

    let ids: Vec<NodeId> = program.tree.ids().collect();
    for node in ids {
        let (normal, test) = module_flags.get(&node).copied().unwrap_or_default();
        if program.tree.node(node).kind == NodeKind::Module {
            program.tree.set_test(node, test && !normal);
        }
    }
    for (index, file) in program.files.iter_mut().enumerate() {
        let id = FileId::new(index);
        let (normal, test) = file_flags.get(&id).copied().unwrap_or_default();
        file.test = (test && !normal) || program.tree.is_test(file.module);
    }

    // Subtract top-level inline `#[cfg(test)]` module lines from each file's `prod_lines`.
    for (node, (file_path, span_lines)) in inline_mods {
        let is_top_level_test_mod = program.tree.node(node).test
            && program
                .tree
                .parent(node)
                .is_none_or(|parent| !program.tree.is_test(parent));
        if is_top_level_test_mod
            && let Some(&file_id) = file_ids.get(&file_path)
            && let Some(file) = program.files.get_mut(file_id.index())
        {
            file.prod_lines = file.prod_lines.saturating_sub(span_lines);
        }
    }
    file_ids
}

fn mark_flag(flags: &mut (bool, bool), test: bool) {
    if test {
        flags.1 = true;
    } else {
        flags.0 = true;
    }
}

fn merge_items(
    crates: &[CrateFacts],
    file_ids: &HashMap<String, FileId>,
    program: &mut Program,
) -> HashMap<CanonicalKey, ItemId> {
    let mut prod_items: HashSet<CanonicalKey> = HashSet::new();
    let mut normal_role_items: HashSet<CanonicalKey> = HashSet::new();
    let mut own_test_map: HashMap<CanonicalKey, bool> = HashMap::new();
    let mut key_to_id: HashMap<CanonicalKey, ItemId> = HashMap::new();
    let mut raw_parents: Vec<Option<CanonicalKey>> = Vec::new();
    let mut raw_keys: Vec<CanonicalKey> = Vec::new();

    for krate in crates {
        let role = krate.role.unwrap_or(Role::Normal);
        let package = program
            .tree
            .child(Tree::root(), NodeKind::Package, &krate.package);
        for item in &krate.items {
            if role == Role::Normal {
                normal_role_items.insert(item.key.clone());
                if !krate.is_test_harness && !item.own_test {
                    prod_items.insert(item.key.clone());
                }
            }
            if item.own_test {
                own_test_map.insert(item.key.clone(), true);
            }
            if let Some(&existing) = key_to_id.get(&item.key) {
                if let Some(entry) = program.items.get_mut(existing.index()) {
                    entry.exported |= item.exported;
                    entry.allow_dead_code |= item.allow_dead_code;
                    entry.dead_code_justified |= item.dead_code_justified;
                    entry.is_entry_or_ffi |= item.is_entry_or_ffi;
                    entry.is_async |= item.is_async;
                    entry.async_like |= item.async_like;
                    entry.stringly_error |= item.stringly_error;
                    entry.from_macro |= item.from_macro;
                    entry.is_cli_dto |= item.is_cli_dto;
                    if entry.crate_allow.is_none() {
                        entry.crate_allow = crate_allow(item);
                    }
                    if let (Some(dst), Some(src)) = (entry.field.as_mut(), item.field) {
                        dst.may_escape |= src.may_escape;
                    }
                }
                continue;
            }
            let owner = ensure_module(&mut program.tree, package, &item.owner);
            let file = item
                .file
                .as_deref()
                .and_then(|path| file_ids.get(path).copied());
            let id = ItemId::new(program.items.len());
            program.items.push(Item {
                name: item.name.clone(),
                owner,
                kind: convert_item_kind(item.kind),
                parent: None,
                file,
                line: item.line,
                column: item.column,
                trait_impl: item.trait_impl,
                takes_self: item.takes_self,
                exported: item.exported,
                allow_dead_code: item.allow_dead_code,
                dead_code_justified: item.dead_code_justified,
                is_entry_or_ffi: item.is_entry_or_ffi,
                is_async: item.is_async,
                async_like: item.async_like,
                stringly_error: item.stringly_error,
                from_macro: item.from_macro,
                is_cli_dto: item.is_cli_dto,
                gate: Gate::Production,
                field: item.field.map(convert_field_facts),
                crate_allow: crate_allow(item),
            });
            key_to_id.insert(item.key.clone(), id);
            raw_parents.push(item.parent.clone());
            raw_keys.push(item.key.clone());
        }
    }

    for (index, parent_key) in raw_parents.into_iter().enumerate() {
        if let Some(parent_id) = parent_key.and_then(|key| key_to_id.get(&key).copied())
            && let Some(item) = program.items.get_mut(index)
        {
            item.parent = Some(parent_id);
        }
    }

    settle_item_gates(
        program,
        &raw_keys,
        &prod_items,
        &normal_role_items,
        &own_test_map,
    );
    key_to_id
}

fn crate_allow(item: &RawItem) -> Option<CrateAllow> {
    item.crate_allow.as_ref().map(|raw| CrateAllow {
        file: raw.file.clone(),
        line: raw.line,
        column: raw.column,
        lint: raw.lint.clone(),
    })
}

fn settle_item_gates(
    program: &mut Program,
    raw_keys: &[CanonicalKey],
    prod_items: &HashSet<CanonicalKey>,
    normal_role_items: &HashSet<CanonicalKey>,
    own_test_map: &HashMap<CanonicalKey, bool>,
) {
    let item_count = program.items.len();
    let mut initial_test = vec![false; item_count];
    let mut scope_test_flags = vec![false; item_count];
    for index in 0..item_count {
        let key = &raw_keys[index];
        let owner = program.items[index].owner;
        let scope_test = program.tree.is_test(owner) || !normal_role_items.contains(key);
        let own_test = own_test_map.get(key).copied().unwrap_or(false) || !prod_items.contains(key);
        scope_test_flags[index] = scope_test;
        initial_test[index] = own_test || scope_test;
    }
    for index in 0..item_count {
        let mut parent_test = false;
        let mut cursor = program.items[index].parent;
        for _ in 0..16 {
            let Some(parent) = cursor else {
                break;
            };
            if initial_test.get(parent.index()).copied().unwrap_or(false) {
                parent_test = true;
                break;
            }
            cursor = program.items.get(parent.index()).and_then(|p| p.parent);
        }
        let scope_test = scope_test_flags[index];
        let test = initial_test[index] || parent_test;
        program.items[index].gate = if scope_test {
            Gate::TestScope
        } else if test {
            Gate::TestItem
        } else {
            Gate::Production
        };
    }
}

fn merge_references_and_clocks<'a>(
    crates: &'a [CrateFacts],
    file_ids: &HashMap<String, FileId>,
    key_to_id: &HashMap<CanonicalKey, ItemId>,
    program: &mut Program,
) -> (Vec<WireAccess>, Vec<&'a RawForwarder>, Vec<&'a RawAccessor>) {
    let mut seen_prod_refs: HashSet<RefDedupKey> = HashSet::new();
    let mut seen_all_refs: HashSet<(RefDedupKey, bool)> = HashSet::new();
    let mut references: Vec<(Reference, WireAccess)> = Vec::new();
    let mut raw_forwarders: Vec<&'a RawForwarder> = Vec::new();
    let mut raw_accessors: Vec<&'a RawAccessor> = Vec::new();
    let mut seen_clocks: HashSet<(FileId, u32, Option<ItemId>, &'static str)> = HashSet::new();

    let targets_with_prod: HashSet<(&str, &str)> = crates
        .iter()
        .filter(|k| k.role.unwrap_or(Role::Normal) == Role::Normal && !k.is_test_harness)
        .map(|k| (k.package.as_str(), k.target_src.as_str()))
        .collect();

    for krate in crates {
        let role = krate.role.unwrap_or(Role::Normal);
        let has_prod_pass =
            targets_with_prod.contains(&(krate.package.as_str(), krate.target_src.as_str()));
        let package = program
            .tree
            .child(Tree::root(), NodeKind::Package, &krate.package);
        for raw in &krate.references {
            let Some(&item_id) = key_to_id.get(&raw.item) else {
                continue;
            };
            let Some(&file_id) = file_ids.get(&raw.file) else {
                continue;
            };
            let from = ensure_module(&mut program.tree, package, &raw.from);
            let holder = raw
                .holder
                .as_ref()
                .and_then(|key| key_to_id.get(key).copied());
            let dedup_key: RefDedupKey = (
                file_id,
                raw.line,
                from,
                holder,
                item_id,
                raw.access,
                raw.result,
                raw.foreign_macro,
            );
            let Some(test) = classify_ref_test(
                program,
                role,
                krate.is_test_harness,
                has_prod_pass,
                raw.test,
                from,
                holder,
                &dedup_key,
                &seen_prod_refs,
            ) else {
                continue;
            };
            if !test {
                seen_prod_refs.insert(dedup_key);
            }
            if !seen_all_refs.insert((dedup_key, test)) {
                continue;
            }
            let copies = field_copies(program, item_id, raw.access);
            let reference = Reference {
                file: file_id,
                line: raw.line,
                column: raw.column,
                from,
                holder,
                item: item_id,
                copies,
                test,
                offloaded: raw.offloaded,
                foreign_macro: raw.foreign_macro,
            };
            references.push((reference, raw.result.unwrap_or(raw.access)));
        }
        raw_forwarders.extend(krate.forwarders.iter());
        raw_accessors.extend(krate.accessors.iter());
        merge_crate_clocks(
            krate,
            role,
            package,
            file_ids,
            key_to_id,
            &mut seen_clocks,
            program,
        );
    }

    references.sort_by_key(|(reference, _)| (reference.file, reference.line));
    let (refs, accesses): (Vec<Reference>, Vec<WireAccess>) = references.into_iter().unzip();
    program.references = refs;
    (accesses, raw_forwarders, raw_accessors)
}

fn merge_crate_clocks(
    krate: &CrateFacts,
    role: Role,
    package: NodeId,
    file_ids: &HashMap<String, FileId>,
    key_to_id: &HashMap<CanonicalKey, ItemId>,
    seen_clocks: &mut HashSet<(FileId, u32, Option<ItemId>, &'static str)>,
    program: &mut Program,
) {
    for clock in &krate.clocks {
        let Some(&file_id) = file_ids.get(&clock.file) else {
            continue;
        };
        let Some(call) = intern_clock_call(&clock.call) else {
            continue;
        };
        let module = ensure_module(&mut program.tree, package, &clock.module);
        let holder = clock
            .holder
            .as_ref()
            .and_then(|key| key_to_id.get(key).copied());
        let is_test_clock = clock.in_test
            || role == Role::Test
            || program.tree.is_test(module)
            || holder.is_some_and(|h| program.item(h).is_test());
        if !is_test_clock {
            continue;
        }
        if seen_clocks.insert((file_id, clock.line, holder, call)) {
            program.clock_uses.push(ClockUse {
                file: file_id,
                line: clock.line,
                column: clock.column,
                holder,
                call,
            });
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn classify_ref_test(
    program: &Program,
    role: Role,
    is_test_harness: bool,
    has_prod_pass: bool,
    raw_test: bool,
    from: NodeId,
    holder: Option<ItemId>,
    dedup_key: &RefDedupKey,
    seen_prod_refs: &HashSet<RefDedupKey>,
) -> Option<bool> {
    if role != Role::Normal {
        return Some(true);
    }
    let holder_is_test = holder.is_some_and(|h| program.item(h).is_test());
    if is_test_harness {
        if seen_prod_refs.contains(dedup_key) {
            return None;
        }
        if has_prod_pass {
            // This target ran a production pass and this reference only exists under `--test`.
            return Some(true);
        }
        let holder_prod = holder.is_some_and(|h| !program.item(h).is_test());
        if !raw_test && !program.tree.is_test(from) && holder_prod {
            Some(false)
        } else {
            Some(raw_test || program.tree.is_test(from) || holder_is_test)
        }
    } else {
        Some(raw_test || program.tree.is_test(from) || holder_is_test)
    }
}

fn merge_anti_slop_facts(
    crates: &[CrateFacts],
    file_ids: &HashMap<String, FileId>,
    key_to_id: &HashMap<CanonicalKey, ItemId>,
    program: &mut Program,
) {
    merge_errors_and_blocking(crates, file_ids, key_to_id, program);
    merge_traits(crates, file_ids, key_to_id, program);
    merge_swallows(crates, file_ids, key_to_id, program);
    merge_tasks_and_stubs(crates, file_ids, key_to_id, program);
}

fn merge_errors_and_blocking(
    crates: &[CrateFacts],
    file_ids: &HashMap<String, FileId>,
    key_to_id: &HashMap<CanonicalKey, ItemId>,
    program: &mut Program,
) {
    let mut seen_errors: HashSet<(FileId, u32, Option<ItemId>, String)> = HashSet::new();
    let mut seen_blocking: HashSet<(FileId, u32, Option<ItemId>, String, bool)> = HashSet::new();

    for krate in crates {
        let role = krate.role.unwrap_or(Role::Normal);
        if role != Role::Normal || krate.is_test_harness {
            continue;
        }
        let package = program
            .tree
            .child(Tree::root(), NodeKind::Package, &krate.package);
        for raw in &krate.swallowed_errors {
            let Some((file_id, holder)) = production_site(
                program,
                package,
                file_ids,
                key_to_id,
                &raw.file,
                &raw.module,
                raw.holder.as_ref(),
            ) else {
                continue;
            };
            if raw.in_test {
                continue;
            }
            if seen_errors.insert((file_id, raw.line, holder, raw.kind.clone())) {
                program.swallowed_errors.push(SwallowedError {
                    file: file_id,
                    line: raw.line,
                    column: raw.column,
                    holder,
                    kind: raw.kind.clone(),
                });
            }
        }
        for raw in &krate.blocking_calls {
            let Some((file_id, holder)) = production_site(
                program,
                package,
                file_ids,
                key_to_id,
                &raw.file,
                &raw.module,
                raw.holder.as_ref(),
            ) else {
                continue;
            };
            if raw.in_test {
                continue;
            }
            if seen_blocking.insert((file_id, raw.line, holder, raw.call.clone(), raw.in_async)) {
                program.blocking_calls.push(BlockingCall {
                    file: file_id,
                    line: raw.line,
                    column: raw.column,
                    holder,
                    call: raw.call.clone(),
                    in_async: raw.in_async,
                });
            }
        }
    }
}

fn merge_traits(
    crates: &[CrateFacts],
    file_ids: &HashMap<String, FileId>,
    key_to_id: &HashMap<CanonicalKey, ItemId>,
    program: &mut Program,
) {
    let mut seen_traits: HashMap<ItemId, usize> = HashMap::new();
    let mut seen_prod_impls: HashSet<CanonicalKey> = HashSet::new();
    let mut seen_test_impls: HashSet<CanonicalKey> = HashSet::new();

    for krate in crates {
        let role = krate.role.unwrap_or(Role::Normal);
        if role == Role::Normal && !krate.is_test_harness {
            for key in &krate.derive_used {
                if let Some(&id) = key_to_id.get(key) {
                    program.derive_used.insert(id);
                }
            }
        }
        for raw in &krate.traits {
            let Some(&item) = key_to_id.get(&raw.key) else {
                continue;
            };
            if let Some(&idx) = seen_traits.get(&item) {
                if let Some(info) = program.traits.get_mut(idx) {
                    info.exported |= raw.exported;
                    info.has_members |= raw.has_members;
                    info.is_supertrait |= raw.is_supertrait;
                }
                continue;
            }
            let file = raw
                .file
                .as_deref()
                .and_then(|path| file_ids.get(path).copied());
            seen_traits.insert(item, program.traits.len());
            program.traits.push(TraitInfo {
                item,
                file,
                line: raw.line,
                column: raw.column,
                exported: raw.exported,
                has_members: raw.has_members,
                is_supertrait: raw.is_supertrait,
            });
        }

        for raw in &krate.trait_impls {
            let Some(&trait_item) = key_to_id.get(&raw.trait_key) else {
                continue;
            };
            let is_prod_pass = role == Role::Normal && !krate.is_test_harness && !raw.test;
            if is_prod_pass {
                if !seen_prod_impls.insert(raw.impl_key.clone()) {
                    continue;
                }
                program.trait_impls.push(TraitImpl {
                    trait_item,
                    self_is_local_adt: raw.self_is_local_adt,
                    is_blanket: raw.is_blanket,
                    test: false,
                });
            } else {
                if seen_prod_impls.contains(&raw.impl_key)
                    || !seen_test_impls.insert(raw.impl_key.clone())
                {
                    continue;
                }
                program.trait_impls.push(TraitImpl {
                    trait_item,
                    self_is_local_adt: raw.self_is_local_adt,
                    is_blanket: raw.is_blanket,
                    test: true,
                });
            }
        }
    }
}

fn ensure_module(tree: &mut Tree, package: NodeId, path: &[String]) -> NodeId {
    let mut node = package;
    for segment in path {
        node = tree.child(node, NodeKind::Module, segment);
    }
    node
}

fn register_file(
    program: &mut Program,
    file_ids: &mut HashMap<String, FileId>,
    path: &str,
    module: NodeId,
    lines: usize,
    generated: bool,
) -> FileId {
    if let Some(&id) = file_ids.get(path) {
        if let Some(existing) = program.files.get_mut(id.index()) {
            existing.generated |= generated;
        }
        return id;
    }
    let id = FileId::new(program.files.len());
    program.files.push(File {
        path: path.to_owned(),
        module,
        test: false,
        generated,
        prod_lines: lines,
    });
    file_ids.insert(path.to_owned(), id);
    id
}

fn resolve_wrappers(
    key_to_id: &HashMap<CanonicalKey, ItemId>,
    raw_forwarders: &[&RawForwarder],
    raw_accessors: &[&RawAccessor],
) -> HashMap<ItemId, Wrapper> {
    let mut forwarders: Vec<(ItemId, ItemId, Vec<ItemId>)> = raw_forwarders
        .iter()
        .filter_map(|raw| {
            let item = *key_to_id.get(&raw.item)?;
            let target = *key_to_id.get(&raw.target)?;
            let fields: Option<Vec<ItemId>> = raw
                .fields
                .iter()
                .map(|field| key_to_id.get(field).copied())
                .collect();
            Some((item, target, fields?))
        })
        .collect();
    forwarders.sort_by_key(|(item, ..)| *item);

    let mut wrappers = HashMap::new();
    for (item, target, fields) in forwarders {
        if wrappers.contains_key(&item) || reaches(&wrappers, target, item) {
            continue;
        }
        wrappers.insert(item, Wrapper::Forwarder { target, fields });
    }
    for raw in raw_accessors {
        let Some(&item) = key_to_id.get(&raw.item) else {
            continue;
        };
        let lent: Vec<ItemId> = raw
            .lent
            .iter()
            .filter_map(|key| key_to_id.get(key).copied())
            .collect();
        let copied: Vec<ItemId> = raw
            .copied
            .iter()
            .filter_map(|key| key_to_id.get(key).copied())
            .collect();
        let stored: Vec<ItemId> = raw
            .stored
            .iter()
            .filter_map(|key| key_to_id.get(key).copied())
            .collect();
        wrappers.entry(item).or_insert(Wrapper::Accessor {
            lent,
            copied,
            stored,
            to_read: raw.to_read,
        });
    }
    let read: HashSet<ItemId> = wrappers
        .values()
        .filter_map(|wrapper| match wrapper {
            Wrapper::Accessor {
                lent,
                copied,
                stored,
                ..
            } => Some(
                lent.iter()
                    .chain(copied)
                    .filter(move |field| !stored.contains(field)),
            ),
            Wrapper::Forwarder { .. } => None,
        })
        .flatten()
        .copied()
        .collect();
    for wrapper in wrappers.values_mut() {
        if let Wrapper::Accessor {
            lent,
            copied,
            stored,
            ..
        } = wrapper
        {
            for field in stored.iter().filter(|field| read.contains(field)) {
                copied.retain(|other| other != field);
                if !lent.contains(field) {
                    lent.push(*field);
                }
            }
        }
    }
    wrappers
}

fn reaches(wrappers: &HashMap<ItemId, Wrapper>, from: ItemId, to: ItemId) -> bool {
    let mut at = from;
    let mut seen = HashSet::new();
    loop {
        if at == to {
            return true;
        }
        if !seen.insert(at) {
            return false;
        }
        match wrappers.get(&at) {
            Some(Wrapper::Forwarder { target, .. }) => at = *target,
            _ => return false,
        }
    }
}

fn field_copies(program: &Program, field: ItemId, access: WireAccess) -> bool {
    program.item(field).kind == ItemKind::Field && fields_copy(program, &[field], access)
}

fn fields_copy(program: &Program, fields: &[ItemId], access: WireAccess) -> bool {
    match access {
        WireAccess::CopyOrRead => true,
        WireAccess::Work => false,
        WireAccess::SharedBorrow => fields.iter().all(|&field| program.field(field).plain()),
        WireAccess::MethodCall => fields.iter().all(|&field| program.field(field).scalar()),
    }
}

fn relax(program: &mut Program, accesses: &[WireAccess]) {
    for (index, &access) in accesses.iter().enumerate() {
        let Some(reference) = program.references.get(index) else {
            continue;
        };
        let mut item = reference.item;
        for _ in 0..256 {
            match program.wrappers.get(&item) {
                Some(Wrapper::Forwarder { target, .. }) => item = *target,
                _ => break,
            }
        }
        let copies = match program.wrappers.get(&item) {
            Some(Wrapper::Accessor {
                lent,
                to_read: true,
                ..
            }) if !lent.is_empty() => Some(fields_copy(program, lent, access)),
            _ => None,
        };
        if let Some(copies) = copies
            && let Some(reference) = program.references.get_mut(index)
        {
            reference.copies = copies;
        }
    }
}

fn convert_item_kind(kind: WireItemKind) -> ItemKind {
    match kind {
        WireItemKind::Type => ItemKind::Type,
        WireItemKind::Impl => ItemKind::Impl,
        WireItemKind::Function => ItemKind::Function,
        WireItemKind::Field => ItemKind::Field,
        WireItemKind::Variant => ItemKind::Variant,
        WireItemKind::Constant => ItemKind::Constant,
    }
}

fn convert_shape(shape: WireShape) -> Shape {
    match shape {
        WireShape::Nothing => Shape::Nothing,
        WireShape::Scalar => Shape::Scalar,
        WireShape::Plain => Shape::Plain,
        WireShape::Other => Shape::Other,
    }
}

fn convert_field_facts(facts: WireFieldFacts) -> FieldFacts {
    FieldFacts {
        shape: convert_shape(facts.shape),
        may_escape: facts.may_escape,
    }
}

/// The file and holder of a production site, `None` for an unknown file or test code.
fn production_site(
    program: &mut Program,
    package: NodeId,
    file_ids: &HashMap<String, FileId>,
    key_to_id: &HashMap<CanonicalKey, ItemId>,
    file: &str,
    module: &[String],
    holder: Option<&CanonicalKey>,
) -> Option<(FileId, Option<ItemId>)> {
    let &file = file_ids.get(file)?;
    let module = ensure_module(&mut program.tree, package, module);
    let holder = holder.and_then(|key| key_to_id.get(key).copied());
    let test = program.tree.is_test(module) || holder.is_some_and(|h| program.item(h).is_test());
    (!test).then_some((file, holder))
}

/// `log-and-swallow` and `error-source-erasure` sites of production code, one per place.
fn merge_swallows(
    crates: &[CrateFacts],
    file_ids: &HashMap<String, FileId>,
    key_to_id: &HashMap<CanonicalKey, ItemId>,
    program: &mut Program,
) {
    let mut seen_swallows: HashSet<(FileId, u32, u32)> = HashSet::new();
    let mut seen_erasures: HashSet<(FileId, u32, u32)> = HashSet::new();
    for krate in crates {
        let package = program
            .tree
            .child(Tree::root(), NodeKind::Package, &krate.package);
        for raw in &krate.log_swallows {
            let site = production_site(
                program,
                package,
                file_ids,
                key_to_id,
                &raw.file,
                &raw.module,
                raw.holder.as_ref(),
            );
            let Some((file, holder)) = site else {
                continue;
            };
            if seen_swallows.insert((file, raw.line, raw.column)) {
                program.log_swallows.push(LogSwallow {
                    file,
                    line: raw.line,
                    column: raw.column,
                    holder,
                    shape: raw.shape.clone(),
                    error: raw.error.clone(),
                    call: raw.call.clone(),
                    logger: raw.logger.clone(),
                    outcome: raw.outcome.clone(),
                    returns: raw.returns.clone(),
                });
            }
        }
        for raw in &krate.source_erasures {
            let site = production_site(
                program,
                package,
                file_ids,
                key_to_id,
                &raw.file,
                &raw.module,
                raw.holder.as_ref(),
            );
            let Some((file, holder)) = site else {
                continue;
            };
            if seen_erasures.insert((file, raw.line, raw.column)) {
                program.source_erasures.push(SourceErasure {
                    file,
                    line: raw.line,
                    column: raw.column,
                    holder,
                    error: raw.error.clone(),
                    call: raw.call.clone(),
                    target: raw.target.clone(),
                    via: raw.via.clone(),
                    holds: raw.holds.clone(),
                    shape: raw.shape.clone(),
                });
            }
        }
    }
}

/// Detached tasks and stub functions of production targets (not tests, benches or examples).
fn merge_tasks_and_stubs(
    crates: &[CrateFacts],
    file_ids: &HashMap<String, FileId>,
    key_to_id: &HashMap<CanonicalKey, ItemId>,
    program: &mut Program,
) {
    let mut seen_tasks: HashSet<(FileId, u32, u32)> = HashSet::new();
    let mut seen_stubs: HashSet<ItemId> = HashSet::new();
    for krate in crates {
        if krate.role.unwrap_or(Role::Normal) != Role::Normal
            || krate.is_test_harness
            || krate.target_kind == TargetKind::Example
        {
            continue;
        }
        let package = program
            .tree
            .child(Tree::root(), NodeKind::Package, &krate.package);
        for raw in &krate.detached_tasks {
            let site = production_site(
                program,
                package,
                file_ids,
                key_to_id,
                &raw.file,
                &raw.module,
                raw.holder.as_ref(),
            );
            let Some((file, holder)) = site else {
                continue;
            };
            if seen_tasks.insert((file, raw.line, raw.column)) {
                program.detached_tasks.push(DetachedTask {
                    file,
                    line: raw.line,
                    column: raw.column,
                    holder,
                    spawner: raw.spawner.clone(),
                    output: raw.output.clone(),
                    dropped: raw.dropped.clone(),
                    runs: raw.runs.clone(),
                    option_failure: raw.option_failure,
                });
            }
        }
        for raw in &krate.stub_fns {
            let (Some(&file), Some(&item)) = (file_ids.get(&raw.file), key_to_id.get(&raw.item))
            else {
                continue;
            };
            let module = ensure_module(&mut program.tree, package, &raw.module);
            if program.tree.is_test(module)
                || program.item(item).is_test()
                || !seen_stubs.insert(item)
            {
                continue;
            }
            program.stub_fns.push(StubFn {
                file,
                line: raw.line,
                column: raw.column,
                item,
                returns: raw.returns.clone(),
                unused: raw.unused.clone(),
                marker: raw.marker.clone(),
                trait_impl: raw.trait_impl,
            });
        }
    }
}

/// Collects the facts of `inert-config-field` and `pass-through-layer`. Config fields and layer
/// functions come from production units only; field reads from every unit, a read in a test
/// unit counting as a test read. A config type counts as public API only in a library a
/// registry would accept (`registry`): agent workspaces often leave out `publish = false`.
fn merge_config_and_layers(
    crates: &[CrateFacts],
    publishable: &HashSet<String>,
    registry: &HashSet<String>,
    program: &mut Program,
) {
    let mut fields: BTreeMap<CanonicalKey, ConfigField> = BTreeMap::new();
    let mut layer_fns: BTreeMap<CanonicalKey, RawLayerFn> = BTreeMap::new();
    for krate in crates {
        let production =
            krate.role.unwrap_or(Role::Normal) == Role::Normal && !krate.is_test_harness;
        for raw in &krate.config_fields {
            fields
                .entry(raw.field.clone())
                .or_insert_with(|| ConfigField {
                    public_api: raw.exported && registry.contains(&raw.owner.package),
                    raw: raw.clone(),
                });
        }
        for read in &krate.field_reads {
            let reads: &mut FieldReads = program.field_reads.entry(read.field.clone()).or_default();
            let slot = if production && !read.test {
                &mut reads.production
            } else {
                &mut reads.test
            };
            let at = (read.file.clone(), read.line, read.column);
            if slot.as_ref().is_none_or(|first| at < *first) {
                *slot = Some(at);
            }
        }
        if production {
            program
                .config_uses
                .extend(krate.config_uses.iter().cloned());
        }
        for raw in &krate.layer_fns {
            layer_fns
                .entry(raw.item.clone())
                .or_insert_with(|| raw.clone());
        }
        for raw in &krate.layer_types {
            program
                .layer_types
                .entry(raw.key.clone())
                .or_insert_with(|| raw.clone());
        }
    }
    program.config_fields = fields.into_values().collect();
    program.layer_fns = layer_fns.into_values().collect();
    program.public_layer_fns = program
        .layer_fns
        .iter()
        .filter(|raw| raw.exported && publishable.contains(&raw.item.package))
        .map(|raw| raw.item.clone())
        .collect();
    for raw in &program.layer_fns {
        let layers = std::iter::once(&raw.layer).chain(raw.target.as_ref().map(|(_, layer)| layer));
        for layer in layers {
            if let WireLayer::Module { package, path } = layer
                && !program.layer_modules.contains_key(layer)
            {
                let package = program.tree.child(Tree::root(), NodeKind::Package, package);
                let node = ensure_module(&mut program.tree, package, path);
                program.layer_modules.insert(layer.clone(), node);
            }
        }
    }
}
