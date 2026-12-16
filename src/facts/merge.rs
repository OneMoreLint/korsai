use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};

use super::load::Dependencies;
use super::program::{
    BlockingCall, BodyHash, BoolArg, BoundKind, BoundSite, Callee, ClockContext, ClockUse,
    ConfigField, DetachedTask, ErrorTextMatch, FieldReads, File, FileId, Forwarder, Gate,
    GenericParam, ImportPath, Instantiation, Item, ItemId, ItemKind, LogSwallow, PanicSite,
    ParamDecl, Program, Reexport, Reference, SourceErasure, StubFn, SwallowedError, TestInstance,
    TraitImpl, TraitInfo, TupleIndex, TyArg, Wrapper,
};
use super::tree::{NodeId, NodeKind, Tree};
use crate::wire::{
    CanonicalKey, CrateFacts, ForwardTarget, RawAccessor, RawForwarder, RawLayerFn, Role,
    TargetKind, WireAccess, WireBoundKind, WireLayer, WireParam, WireTyArg,
};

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
    build_only: &HashSet<String>,
    dependencies: &Dependencies,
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
    for pkg in build_only {
        let node = program.tree.child(Tree::root(), NodeKind::Package, pkg);
        program.build_only_packages.insert(node);
    }
    for (pkg, deps) in &dependencies.workspace_deps {
        let node = program.tree.child(Tree::root(), NodeKind::Package, pkg);
        let deps = deps
            .iter()
            .map(|dep| program.tree.child(Tree::root(), NodeKind::Package, dep))
            .collect();
        program.workspace_deps.insert(node, deps);
    }
    for (pkg, features) in &dependencies.dev_only_features {
        let node = program.tree.child(Tree::root(), NodeKind::Package, pkg);
        program.dev_only_features.insert(node, features.clone());
    }
    let key_to_id = merge_items(&crates, &file_ids, &mut program);
    let (accesses, raw_forwarders, raw_accessors) =
        merge_references_and_clocks(&crates, &file_ids, &key_to_id, &mut program);
    merge_anti_slop_facts(&crates, &file_ids, &key_to_id, &mut program);
    merge_config_and_layers(&crates, publishable, registry, &mut program);
    merge_declarations(&crates, &file_ids, &key_to_id, &mut program);
    merge_bodies(&crates, &key_to_id, &mut program);

    program.forwarders = resolve_forwarders(&key_to_id, &raw_forwarders);
    program.wrappers = resolve_wrappers(&key_to_id, &program.forwarders, &raw_accessors);
    relax(&mut program, &accesses);
    merge_instantiations(&crates, &file_ids, &key_to_id, &mut program);
    program.item_ids = key_to_id;
    program
        .clock_uses
        .sort_by(|a, b| (a.file, a.line, a.call.as_str()).cmp(&(b.file, b.line, b.call.as_str())));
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

fn is_production_unit(krate: &CrateFacts) -> bool {
    krate.role.unwrap_or(Role::Normal) == Role::Normal && !krate.is_test_harness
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
    let mut namespace: HashMap<String, HashMap<CanonicalKey, HashSet<Defined>>> = HashMap::new();
    let mut seen_targets: HashSet<(String, String)> = HashSet::new();
    let mut targets: Vec<(String, String)> = Vec::new();
    for krate in crates.iter() {
        match target_segment(krate) {
            None => {
                let pkg_ns = namespace.entry(krate.package.clone()).or_default();
                for item in &krate.items {
                    pkg_ns
                        .entry(item.key.clone())
                        .or_default()
                        .insert((item.file.clone(), item.line));
                }
            }
            Some(segment) => {
                let target = (krate.package.clone(), segment.to_owned());
                if seen_targets.insert(target.clone()) {
                    targets.push(target);
                }
            }
        }
    }
    let mut folded: HashMap<String, HashSet<String>> = HashMap::new();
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
        let pkg_ns = namespace.get(&package);
        let agrees = items.iter().all(|(key, at)| {
            pkg_ns
                .and_then(|ns| ns.get(key))
                .is_none_or(|known| known.contains(at))
        });
        if agrees {
            let pkg_ns = namespace.entry(package.clone()).or_default();
            for (key, at) in items {
                pkg_ns.entry(key).or_default().insert(at);
            }
            folded.entry(package).or_default().insert(segment);
        }
    }
    for krate in crates.iter_mut() {
        let Some(segment) = target_segment(krate)
            .filter(|&seg| {
                folded
                    .get(&krate.package)
                    .is_some_and(|segs| segs.contains(seg))
            })
            .map(str::to_owned)
        else {
            continue;
        };
        unsegment_crate(krate, &segment);
    }
}

fn unsegment_path(path: &mut Vec<String>, segment: &str) {
    if let Some((first, rest)) = path.split_first()
        && first == segment
    {
        *path = rest.to_vec();
    }
}

fn unsegment_key(key: &mut CanonicalKey, package: &str, segment: &str) {
    if key.package == package {
        unsegment_path(&mut key.module, segment);
    }
}

/// The facts of the call graph: references, resolved trait calls and panic sites.
fn unsegment_calls(krate: &mut CrateFacts, package: &str, segment: &str) {
    let key = |key: &mut CanonicalKey| unsegment_key(key, package, segment);
    let path = |path: &mut Vec<String>| unsegment_path(path, segment);
    for raw in &mut krate.references {
        path(&mut raw.from);
        raw.holder.iter_mut().for_each(key);
        key(&mut raw.item);
    }
    for raw in &mut krate.dispatches {
        key(&mut raw.holder);
        key(&mut raw.callee);
    }
    for raw in &mut krate.panic_sites {
        path(&mut raw.module);
        raw.holder.iter_mut().for_each(key);
    }
    let param = |param: &mut WireParam| key(&mut param.owner);
    for raw in &mut krate.generic_params {
        param(&mut raw.param);
    }
    for raw in &mut krate.instantiations {
        param(&mut raw.param);
        path(&mut raw.module);
        raw.holder.iter_mut().for_each(key);
        match &mut raw.arg {
            WireTyArg::Type { key: arg, .. } => arg.iter_mut().for_each(key),
            WireTyArg::Param(source) => param(source),
            WireTyArg::Opaque => {}
        }
    }
    for raw in &mut krate.bound_sites {
        key(&mut raw.trait_key);
        path(&mut raw.module);
        raw.holder.iter_mut().for_each(key);
        match &mut raw.kind {
            WireBoundKind::Param(bounded) => param(bounded),
            WireBoundKind::Dyn(WireTyArg::Type { key: arg, .. }) => arg.iter_mut().for_each(key),
            WireBoundKind::Dyn(WireTyArg::Param(source)) => param(source),
            WireBoundKind::Dyn(WireTyArg::Opaque) | WireBoundKind::Untracked => {}
        }
    }
}

fn unsegment_crate(krate: &mut CrateFacts, segment: &str) {
    let package = krate.package.clone();
    let key = |key: &mut CanonicalKey| unsegment_key(key, &package, segment);
    let keys = |list: &mut Vec<CanonicalKey>| list.iter_mut().for_each(key);
    let path = |path: &mut Vec<String>| unsegment_path(path, segment);
    unsegment_sites(krate, &package, segment);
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
        keys(&mut item.sig_types);
    }
    unsegment_calls(krate, &package, segment);
    for raw in &mut krate.forwarders {
        key(&mut raw.item);
        if let ForwardTarget::Workspace(target) = &mut raw.target {
            key(target);
        }
        keys(&mut raw.fields);
    }
    for raw in &mut krate.accessors {
        key(&mut raw.item);
        keys(&mut raw.lent);
        keys(&mut raw.copied);
        keys(&mut raw.stored);
    }
    for raw in &mut krate.traits {
        key(&mut raw.key);
    }
    for raw in &mut krate.trait_impls {
        key(&mut raw.impl_key);
        key(&mut raw.trait_key);
        raw.self_key.iter_mut().for_each(key);
    }
    for raw in &mut krate.reexports {
        path(&mut raw.module);
        raw.alias.iter_mut().for_each(key);
        raw.target.iter_mut().for_each(key);
    }
    for raw in &mut krate.import_paths {
        path(&mut raw.module);
        key(&mut raw.target);
    }
    keys(&mut krate.derive_used);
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
        keys(&mut raw.sig_types);
    }
    for raw in &mut krate.layer_types {
        key(&mut raw.key);
    }
    for raw in &mut krate.conversions {
        key(&mut raw.target);
    }
    for raw in &mut krate.body_hashes {
        key(&mut raw.item);
    }
}

/// Facts about a place in code: the module it is in and the item that holds it.
fn unsegment_sites(krate: &mut CrateFacts, package: &str, segment: &str) {
    let key = |key: &mut CanonicalKey| unsegment_key(key, package, segment);
    let site = |module: &mut Vec<String>, holder: &mut Option<CanonicalKey>| {
        unsegment_path(module, segment);
        holder.iter_mut().for_each(key);
    };
    for raw in &mut krate.clocks {
        site(&mut raw.module, &mut raw.holder);
    }
    for raw in &mut krate.clock_contexts {
        key(&mut raw.holder);
    }
    for raw in &mut krate.env_gate_calls {
        key(&mut raw.test);
        key(&mut raw.helper);
    }
    for raw in &mut krate.swallowed_errors {
        site(&mut raw.module, &mut raw.holder);
    }
    for raw in &mut krate.blocking_calls {
        site(&mut raw.module, &mut raw.holder);
    }
    for raw in &mut krate.log_swallows {
        site(&mut raw.module, &mut raw.holder);
    }
    for raw in &mut krate.source_erasures {
        site(&mut raw.module, &mut raw.holder);
    }
    for raw in &mut krate.detached_tasks {
        site(&mut raw.module, &mut raw.holder);
    }
    for raw in &mut krate.bool_args {
        site(&mut raw.module, &mut raw.holder);
        key(&mut raw.callee);
    }
    for raw in &mut krate.error_text_matches {
        site(&mut raw.module, &mut raw.holder);
        key(&mut raw.producer);
    }
    for raw in &mut krate.tuple_indexes {
        site(&mut raw.module, &mut raw.holder);
        key(&mut raw.callee);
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

#[derive(Clone, Copy, Default)]
struct SeenPasses {
    prod: bool,
    test: bool,
}

impl SeenPasses {
    fn record(&mut self, is_test: bool) {
        if is_test {
            self.test = true;
        } else {
            self.prod = true;
        }
    }

    fn is_test_only(self) -> bool {
        self.test && !self.prod
    }
}

fn merge_modules_and_files(
    crates: &[CrateFacts],
    program: &mut Program,
) -> HashMap<String, FileId> {
    let mut module_passes: HashMap<NodeId, SeenPasses> = HashMap::new();
    let mut file_ids: HashMap<String, FileId> = HashMap::new();
    let mut file_passes: HashMap<FileId, SeenPasses> = HashMap::new();
    let mut inline_mods: HashMap<NodeId, (String, usize)> = HashMap::new();

    for krate in crates {
        let non_prod_unit = !is_production_unit(krate);
        let package = program
            .tree
            .child(Tree::root(), NodeKind::Package, &krate.package);
        for module in &krate.modules {
            let node = ensure_module(&mut program.tree, package, &module.path);
            let test = non_prod_unit || module.test_only;
            module_passes.entry(node).or_default().record(test);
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
                file_passes.entry(file_id).or_default().record(test);
            }
        }
        for file in &krate.files {
            let node = ensure_module(&mut program.tree, package, &file.module);
            let test = non_prod_unit || file.test;
            let file_id = register_file(
                program,
                &mut file_ids,
                &file.path,
                node,
                file.lines,
                file.generated,
            );
            file_passes.entry(file_id).or_default().record(test);
        }
    }

    for node in program.tree.ids() {
        let passes = module_passes.get(&node).copied().unwrap_or_default();
        if program
            .tree
            .node(node)
            .is_some_and(|node| node.kind == NodeKind::Module)
        {
            program.tree.set_test(node, passes.is_test_only());
        }
    }
    for (index, file) in program.files.iter_mut().enumerate() {
        let id = FileId::new(index);
        let passes = file_passes.get(&id).copied().unwrap_or_default();
        file.test = passes.is_test_only() || program.tree.is_test(file.module);
    }

    // Subtract top-level inline `#[cfg(test)]` module lines from each file's `prod_lines`.
    for (node, (file_path, span_lines)) in inline_mods {
        let is_top_level_test_mod = program.tree.node(node).is_some_and(|node| node.test)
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

struct ItemGateFacts<'a> {
    parent: Option<&'a CanonicalKey>,
    in_normal_role: bool,
    in_prod_pass: bool,
    own_test: bool,
}

fn merge_existing_item(
    program: &mut Program,
    existing: ItemId,
    package: NodeId,
    item: &crate::wire::RawItem,
    target_kind: TargetKind,
) {
    let vis_scope = item
        .vis_scope
        .as_deref()
        .map(|scope| ensure_module(&mut program.tree, package, scope));
    let Some(entry) = program.items.get_mut(existing.index()) else {
        return;
    };
    entry.own_test |= item.own_test;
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
        entry.crate_allow.clone_from(&item.crate_allow);
    }
    if let (Some(dst), Some(src)) = (entry.field.as_mut(), item.field) {
        dst.may_escape |= src.may_escape;
    }
    entry.in_lib |= target_kind == TargetKind::Lib;
    entry.pub_at = entry.pub_at.or(item.pub_at);
    entry.extent = entry.extent.or(item.extent);
    if entry.vis_scope.is_none() {
        entry.vis_scope = vis_scope;
    }
}

fn merge_items(
    crates: &[CrateFacts],
    file_ids: &HashMap<String, FileId>,
    program: &mut Program,
) -> HashMap<CanonicalKey, ItemId> {
    let mut key_to_id: HashMap<CanonicalKey, ItemId> = HashMap::new();
    let mut gate_facts: Vec<ItemGateFacts<'_>> = Vec::new();

    for krate in crates {
        let role = krate.role.unwrap_or(Role::Normal);
        let package = program
            .tree
            .child(Tree::root(), NodeKind::Package, &krate.package);
        for item in &krate.items {
            let id = if let Some(&existing) = key_to_id.get(&item.key) {
                merge_existing_item(program, existing, package, item, krate.target_kind);
                existing
            } else {
                let owner = ensure_module(&mut program.tree, package, &item.owner);
                let vis_scope = item
                    .vis_scope
                    .as_deref()
                    .map(|scope| ensure_module(&mut program.tree, package, scope));
                let file = item
                    .file
                    .as_deref()
                    .and_then(|path| file_ids.get(path).copied());
                let id = ItemId::new(program.items.len());
                program.items.push(Item {
                    name: item.name.clone(),
                    owner,
                    kind: item.kind,
                    parent: None,
                    file,
                    line: item.line,
                    column: item.column,
                    trait_impl: item.trait_impl,
                    takes_self: item.takes_self,
                    own_test: item.own_test,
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
                    field: item.field,
                    crate_allow: item.crate_allow.clone(),
                    visibility: item.visibility,
                    vis_scope,
                    cfg_features: item.cfg_features.clone(),
                    pub_at: item.pub_at,
                    extent: item.extent,
                    in_lib: krate.target_kind == TargetKind::Lib,
                });
                key_to_id.insert(item.key.clone(), id);
                gate_facts.push(ItemGateFacts {
                    parent: item.parent.as_ref(),
                    in_normal_role: false,
                    in_prod_pass: false,
                    own_test: false,
                });
                id
            };
            if let Some(facts) = gate_facts.get_mut(id.index()) {
                if role == Role::Normal {
                    facts.in_normal_role = true;
                    if !krate.is_test_harness && !item.own_test {
                        facts.in_prod_pass = true;
                    }
                }
                facts.own_test |= item.own_test;
            }
        }
    }

    for (index, facts) in gate_facts.iter().enumerate() {
        if let Some(parent_id) = facts.parent.and_then(|key| key_to_id.get(key).copied())
            && let Some(item) = program.items.get_mut(index)
        {
            item.parent = Some(parent_id);
        }
    }

    settle_item_gates(program, &gate_facts);
    key_to_id
}

fn settle_item_gates(program: &mut Program, gate_facts: &[ItemGateFacts<'_>]) {
    let item_count = program.items.len();
    let mut initial_test = vec![false; item_count];
    let mut scope_test_flags = vec![false; item_count];
    for (((item, facts), scope_test), initial) in program
        .items
        .iter()
        .zip(gate_facts)
        .zip(&mut scope_test_flags)
        .zip(&mut initial_test)
    {
        *scope_test = program.tree.is_test(item.owner) || !facts.in_normal_role;
        *initial = facts.own_test || !facts.in_prod_pass || *scope_test;
    }
    let gates: Vec<Gate> = program
        .items
        .iter()
        .zip(scope_test_flags.iter().zip(&initial_test))
        .map(|(item, (&scope_test, &initial))| {
            let mut parent_test = false;
            let mut cursor = item.parent;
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
            if scope_test {
                Gate::TestScope
            } else if initial || parent_test {
                Gate::TestItem
            } else {
                Gate::Production
            }
        })
        .collect();
    for (item, gate) in program.items.iter_mut().zip(gates) {
        item.gate = gate;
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
    let mut seen_clocks: HashSet<(FileId, u32, Option<ItemId>, String)> = HashSet::new();
    let mut clock_contexts: BTreeMap<(ItemId, crate::wire::ClockContextKind), String> =
        BTreeMap::new();
    let mut env_gate_calls: BTreeSet<(ItemId, ItemId)> = BTreeSet::new();

    let targets_with_prod: HashSet<(&str, &str)> = crates
        .iter()
        .filter(|k| is_production_unit(k))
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
            if role == Role::Normal && krate.is_test_harness && seen_prod_refs.contains(&dedup_key)
            {
                continue;
            }
            // Under `--test`, a reference absent from the target's production pass is test-only.
            let test = role != Role::Normal
                || (krate.is_test_harness && has_prod_pass)
                || raw.test
                || program.tree.is_test(from)
                || holder
                    .and_then(|h| program.item(h))
                    .is_some_and(Item::is_test);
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
                debug_only: raw.debug_only,
                unit: krate.target_kind,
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
            &mut clock_contexts,
            &mut env_gate_calls,
            program,
        );
    }

    program.clock_contexts = clock_contexts
        .into_iter()
        .map(|((holder, kind), call)| ClockContext { holder, kind, call })
        .collect();
    program.env_gate_calls = env_gate_calls.into_iter().collect();

    references.sort_by_key(|(reference, _)| (reference.file, reference.line));
    let (refs, accesses): (Vec<Reference>, Vec<WireAccess>) = references.into_iter().unzip();
    program.references = refs;
    (accesses, raw_forwarders, raw_accessors)
}

#[allow(clippy::too_many_arguments)]
fn merge_crate_clocks(
    krate: &CrateFacts,
    role: Role,
    package: NodeId,
    file_ids: &HashMap<String, FileId>,
    key_to_id: &HashMap<CanonicalKey, ItemId>,
    seen_clocks: &mut HashSet<(FileId, u32, Option<ItemId>, String)>,
    clock_contexts: &mut BTreeMap<(ItemId, crate::wire::ClockContextKind), String>,
    env_gate_calls: &mut BTreeSet<(ItemId, ItemId)>,
    program: &mut Program,
) {
    for context in &krate.clock_contexts {
        let Some(&holder) = key_to_id.get(&context.holder) else {
            continue;
        };
        clock_contexts
            .entry((holder, context.kind))
            .and_modify(|existing| {
                if context.call < *existing {
                    existing.clone_from(&context.call);
                }
            })
            .or_insert_with(|| context.call.clone());
    }
    for gate in &krate.env_gate_calls {
        if let (Some(&test), Some(&helper)) =
            (key_to_id.get(&gate.test), key_to_id.get(&gate.helper))
        {
            env_gate_calls.insert((test, helper));
        }
    }
    for clock in &krate.clocks {
        let Some(&file_id) = file_ids.get(&clock.file) else {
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
            || holder
                .and_then(|h| program.item(h))
                .is_some_and(Item::is_test);
        if !is_test_clock {
            continue;
        }
        if seen_clocks.insert((file_id, clock.line, holder, clock.call.clone())) {
            program.clock_uses.push(ClockUse {
                file: file_id,
                line: clock.line,
                column: clock.column,
                end: clock.end,
                holder,
                call: clock.call.clone(),
                is_now: clock.is_now,
            });
        }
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
    merge_bool_args(crates, file_ids, key_to_id, program);
    merge_tuple_indexes(crates, file_ids, key_to_id, program);
    merge_panics(crates, file_ids, key_to_id, program);
}

/// Production reads of a returned tuple's field by position, one per place.
fn merge_tuple_indexes(
    crates: &[CrateFacts],
    file_ids: &HashMap<String, FileId>,
    key_to_id: &HashMap<CanonicalKey, ItemId>,
    program: &mut Program,
) {
    let mut seen: HashSet<(FileId, u32, u32)> = HashSet::new();
    for krate in crates {
        let package = program
            .tree
            .child(Tree::root(), NodeKind::Package, &krate.package);
        for raw in &krate.tuple_indexes {
            if raw.test {
                continue;
            }
            let Some(&callee) = key_to_id.get(&raw.callee) else {
                continue;
            };
            let site = production_site(
                program,
                package,
                file_ids,
                key_to_id,
                &raw.file,
                &raw.module,
                raw.holder.as_ref(),
            );
            let Some((file, _)) = site else {
                continue;
            };
            if seen.insert((file, raw.line, raw.column)) {
                program.tuple_indexes.push(TupleIndex {
                    file,
                    line: raw.line,
                    column: raw.column,
                    callee,
                    index: raw.index,
                });
            }
        }
    }
}

/// Production calls that pass a `bool` written in the code to a `bool` parameter of a
/// workspace function whose name does not say what the parameter means.
fn merge_bool_args(
    crates: &[CrateFacts],
    file_ids: &HashMap<String, FileId>,
    key_to_id: &HashMap<CanonicalKey, ItemId>,
    program: &mut Program,
) {
    let mut seen: HashSet<(FileId, u32, u32, u32)> = HashSet::new();
    for krate in crates {
        let package = program
            .tree
            .child(Tree::root(), NodeKind::Package, &krate.package);
        for raw in &krate.bool_args {
            if raw.test {
                continue;
            }
            let Some(&callee) = key_to_id.get(&raw.callee) else {
                continue;
            };
            let param_name = raw.param_name.trim_start_matches('_');
            let stem = ["is_", "has_"]
                .iter()
                .find_map(|prefix| param_name.strip_prefix(prefix))
                .filter(|stem| !stem.is_empty())
                .unwrap_or(param_name);
            if param_name.is_empty()
                || program
                    .item(callee)
                    .is_none_or(|item| item.name.contains(stem))
            {
                continue;
            }
            let site = production_site(
                program,
                package,
                file_ids,
                key_to_id,
                &raw.file,
                &raw.module,
                raw.holder.as_ref(),
            );
            let Some((file, _)) = site else {
                continue;
            };
            if seen.insert((file, raw.line, raw.column, raw.param_index)) {
                program.bool_args.push(BoolArg {
                    file,
                    line: raw.line,
                    column: raw.column,
                    callee,
                    param_index: raw.param_index,
                    param_name: param_name.to_owned(),
                    code: raw.code.clone(),
                    via: raw.via,
                });
            }
        }
    }
}

/// Panic sites and resolved trait calls of production code, one per place.
fn merge_panics(
    crates: &[CrateFacts],
    file_ids: &HashMap<String, FileId>,
    key_to_id: &HashMap<CanonicalKey, ItemId>,
    program: &mut Program,
) {
    let mut seen_sites: HashSet<(FileId, u32, u32, Option<ItemId>)> = HashSet::new();
    let mut dispatches: BTreeSet<(ItemId, ItemId)> = BTreeSet::new();
    for krate in crates {
        if !is_production_unit(krate) {
            continue;
        }
        let package = program
            .tree
            .child(Tree::root(), NodeKind::Package, &krate.package);
        for raw in &krate.panic_sites {
            if has_dev_only_feature(program, package, &raw.cfg_features) {
                continue;
            }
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
            let (file_id, line, column, end, macro_body) = match &raw.written_in {
                Some(body) if let Some(&body_file) = file_ids.get(&body.file) => (
                    body_file,
                    body.line,
                    body.column,
                    body.end,
                    Some(body.name.clone()),
                ),
                _ => (file_id, raw.line, raw.column, raw.end, None),
            };
            if seen_sites.insert((file_id, line, column, holder)) {
                program.panic_sites.push(PanicSite {
                    file: file_id,
                    line,
                    column,
                    end,
                    holder,
                    kind: raw.kind,
                    call: raw.call.clone(),
                    macro_body,
                });
            }
        }
        for raw in &krate.dispatches {
            if let (Some(&holder), Some(&callee)) =
                (key_to_id.get(&raw.holder), key_to_id.get(&raw.callee))
            {
                dispatches.insert((holder, callee));
            }
        }
    }
    program.dispatches = dispatches.into_iter().collect();
}

fn merge_errors_and_blocking(
    crates: &[CrateFacts],
    file_ids: &HashMap<String, FileId>,
    key_to_id: &HashMap<CanonicalKey, ItemId>,
    program: &mut Program,
) {
    let mut seen_errors: HashSet<(FileId, u32, Option<ItemId>, String)> = HashSet::new();
    let mut seen_blocking: HashSet<(FileId, u32, Option<ItemId>, String, bool)> = HashSet::new();
    let mut seen_text_matches: HashSet<(FileId, u32, u32, ItemId)> = HashSet::new();

    for krate in crates {
        if !is_production_unit(krate) {
            continue;
        }
        let package = program
            .tree
            .child(Tree::root(), NodeKind::Package, &krate.package);
        for raw in &krate.swallowed_errors {
            if raw.in_test || has_dev_only_feature(program, package, &raw.cfg_features) {
                continue;
            }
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
            if seen_errors.insert((file_id, raw.line, holder, raw.code.clone())) {
                program.swallowed_errors.push(SwallowedError {
                    file: file_id,
                    line: raw.line,
                    column: raw.column,
                    end: raw.end,
                    holder,
                    code: raw.code.clone(),
                    error: raw.error.clone(),
                });
            }
        }
        for raw in &krate.blocking_calls {
            if raw.in_test || has_dev_only_feature(program, package, &raw.cfg_features) {
                continue;
            }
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
            if seen_blocking.insert((file_id, raw.line, holder, raw.call.clone(), raw.in_async)) {
                program.blocking_calls.push(BlockingCall {
                    file: file_id,
                    line: raw.line,
                    column: raw.column,
                    end: raw.end,
                    holder,
                    call: raw.call.clone(),
                    in_async: raw.in_async,
                });
            }
        }
        for raw in &krate.error_text_matches {
            let Some(&producer) = key_to_id.get(&raw.producer) else {
                continue;
            };
            let Some((file_id, _)) = production_site(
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
            if program.item(producer).is_none_or(Item::is_test) {
                continue;
            }
            if seen_text_matches.insert((file_id, raw.line, raw.column, producer)) {
                program.error_text_matches.push(ErrorTextMatch {
                    file: file_id,
                    line: raw.line,
                    column: raw.column,
                    end: raw.end,
                    producer,
                    method: raw.method.clone(),
                    code: raw.code.clone(),
                    error: raw.error.clone(),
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
        let production = is_production_unit(krate);
        if production {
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
            let test = !production || raw.test;
            if seen_prod_impls.contains(&raw.impl_key)
                || (test && seen_test_impls.contains(&raw.impl_key))
            {
                continue;
            }
            if test {
                seen_test_impls.insert(raw.impl_key.clone());
            } else {
                seen_prod_impls.insert(raw.impl_key.clone());
            }
            program.trait_impls.push(TraitImpl {
                trait_item,
                impl_item: key_to_id.get(&raw.impl_key).copied(),
                self_in_trait_crate: raw.self_in_trait_crate,
                self_key: raw.self_key.clone(),
                is_blanket: raw.is_blanket,
                test,
            });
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

/// One forwarder per function, by item; one whose keys do not resolve is left out.
fn resolve_forwarders(
    key_to_id: &HashMap<CanonicalKey, ItemId>,
    raw_forwarders: &[&RawForwarder],
) -> Vec<Forwarder> {
    let mut forwarders: Vec<Forwarder> = raw_forwarders
        .iter()
        .filter_map(|raw| {
            let target = match &raw.target {
                ForwardTarget::Workspace(key) => Callee::Workspace(*key_to_id.get(key)?),
                ForwardTarget::External(path) => Callee::External(path.clone()),
            };
            let fields: Option<Vec<ItemId>> = raw
                .fields
                .iter()
                .map(|field| key_to_id.get(field).copied())
                .collect();
            Some(Forwarder {
                item: *key_to_id.get(&raw.item)?,
                target,
                fields: fields?,
                arg_map: raw.arg_map.clone(),
                instance: raw.instance,
                stripped: raw.stripped,
            })
        })
        .collect();
    forwarders.sort_by_key(|forwarder| forwarder.item);
    forwarders.dedup_by_key(|forwarder| forwarder.item);
    forwarders
}

/// Wrappers that field and layer rules see through: forwarders to a workspace function that
/// call it as written, and accessors.
fn resolve_wrappers(
    key_to_id: &HashMap<CanonicalKey, ItemId>,
    forwarders: &[Forwarder],
    raw_accessors: &[&RawAccessor],
) -> HashMap<ItemId, Wrapper> {
    let mut wrappers = HashMap::new();
    for forwarder in forwarders {
        let Callee::Workspace(target) = forwarder.target else {
            continue;
        };
        if forwarder.stripped || reaches(&wrappers, target, forwarder.item) {
            continue;
        }
        wrappers.insert(
            forwarder.item,
            Wrapper::Forwarder {
                target,
                fields: forwarder.fields.clone(),
            },
        );
    }
    let resolve_ids = |keys: &[CanonicalKey]| -> Vec<ItemId> {
        keys.iter()
            .filter_map(|key| key_to_id.get(key).copied())
            .collect()
    };
    for raw in raw_accessors {
        let Some(&item) = key_to_id.get(&raw.item) else {
            continue;
        };
        wrappers.entry(item).or_insert_with(|| Wrapper::Accessor {
            lent: resolve_ids(&raw.lent),
            copied: resolve_ids(&raw.copied),
            stored: resolve_ids(&raw.stored),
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
    program
        .item(field)
        .is_some_and(|item| item.kind == ItemKind::Field)
        && fields_copy(program, &[field], access)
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

/// Whether any enclosing `#[cfg(feature = ...)]` on a raw site is only enabled via dev-deps.
fn has_dev_only_feature(program: &Program, package: NodeId, cfg_features: &[String]) -> bool {
    !cfg_features.is_empty()
        && program
            .dev_only_features
            .get(&package)
            .is_some_and(|features| {
                cfg_features
                    .iter()
                    .any(|feature| features.contains(feature))
            })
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
    if program.dev_only_packages.contains(&package) {
        return None;
    }
    let &file = file_ids.get(file)?;
    let module = ensure_module(&mut program.tree, package, module);
    let holder = holder.and_then(|key| key_to_id.get(key).copied());
    let test = program.tree.is_test(module)
        || holder
            .and_then(|h| program.item(h))
            .is_some_and(Item::is_test);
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
                    end: raw.end,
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
                    end: raw.end,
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
        if !is_production_unit(krate) || krate.target_kind == TargetKind::Example {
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
                    end: raw.end,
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
                || program.item(item).is_none_or(Item::is_test)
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
        let production = is_production_unit(krate);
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
        program
            .conversions
            .extend(krate.conversions.iter().cloned());
    }
    program.conversions.sort();
    program.conversions.dedup();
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

/// Collects the body fingerprints of production units, one per function.
fn merge_bodies(
    crates: &[CrateFacts],
    key_to_id: &HashMap<CanonicalKey, ItemId>,
    program: &mut Program,
) {
    let mut seen: HashSet<ItemId> = HashSet::new();
    for krate in crates.iter().filter(|krate| is_production_unit(krate)) {
        for raw in &krate.body_hashes {
            let Some(&item) = key_to_id.get(&raw.item) else {
                continue;
            };
            if seen.insert(item) {
                program.body_hashes.push(BodyHash {
                    item,
                    exact: raw.exact,
                    near: raw.near,
                    size: raw.size,
                });
            }
        }
    }
}

/// Collects re-exports from production units, and import paths from every unit; an import
/// that only a test unit or a test module compiles is a test import.
fn merge_declarations(
    crates: &[CrateFacts],
    file_ids: &HashMap<String, FileId>,
    key_to_id: &HashMap<CanonicalKey, ItemId>,
    program: &mut Program,
) {
    let file = |path: &Option<String>| path.as_deref().and_then(|p| file_ids.get(p).copied());
    let mut seen_reexports: HashSet<(Option<FileId>, u32, u32)> = HashSet::new();
    let mut seen_imports: HashSet<(Option<FileId>, u32, u32)> = HashSet::new();
    for krate in crates {
        let production = is_production_unit(krate);
        let package = program
            .tree
            .child(Tree::root(), NodeKind::Package, &krate.package);
        if production {
            for raw in &krate.items {
                if raw.sig_types.is_empty() {
                    continue;
                }
                let Some(&id) = key_to_id.get(&raw.key) else {
                    continue;
                };
                let entry = program.item_sig_types.entry(id).or_default();
                for sig_key in &raw.sig_types {
                    if let Some(&named_id) = key_to_id.get(sig_key) {
                        entry.push(named_id);
                    }
                }
            }
        }
        for raw in krate.reexports.iter().filter(|_| production) {
            if !seen_reexports.insert((file(&raw.file), raw.line, raw.column)) {
                continue;
            }
            let owner = ensure_module(&mut program.tree, package, &raw.module);
            let target_package =
                program
                    .tree
                    .child(Tree::root(), NodeKind::Package, &raw.target_package);
            program.reexports.push(Reexport {
                owner,
                target_package,
                alias: raw.alias.clone(),
                target: raw
                    .target
                    .as_ref()
                    .and_then(|key| key_to_id.get(key).copied()),
                kind: raw.kind,
                file: file(&raw.file),
                line: raw.line,
                column: raw.column,
            });
        }
        for raw in &krate.import_paths {
            let Some(&target) = key_to_id.get(&raw.target) else {
                continue;
            };
            if !seen_imports.insert((file(&raw.file), raw.line, raw.column)) {
                continue;
            }
            let from = ensure_module(&mut program.tree, package, &raw.module);
            let via = program
                .tree
                .child(Tree::root(), NodeKind::Package, &raw.via);
            program.import_paths.push(ImportPath {
                from,
                target,
                via,
                written: raw.written.clone(),
                test: !production || program.tree.is_test(from),
                file: file(&raw.file),
                line: raw.line,
                column: raw.column,
            });
        }
    }
}

/// The type parameters of workspace items and the arguments production code gives them.
fn merge_instantiations(
    crates: &[CrateFacts],
    file_ids: &HashMap<String, FileId>,
    key_to_id: &HashMap<CanonicalKey, ItemId>,
    program: &mut Program,
) {
    let param = |raw: &WireParam| generic_param(key_to_id, raw);
    let mut seen: HashSet<(GenericParam, TyArg, Option<ItemId>)> = HashSet::new();
    let mut seen_bounds: HashSet<(ItemId, BoundKind, Option<ItemId>)> = HashSet::new();
    for krate in crates.iter().filter(|krate| is_production_unit(krate)) {
        let package = program
            .tree
            .child(Tree::root(), NodeKind::Package, &krate.package);
        for raw in &krate.generic_params {
            if let Some(param) = param(&raw.param) {
                program.generic_params.entry(param).or_insert(ParamDecl {
                    name: raw.name.clone(),
                    file: raw
                        .file
                        .as_ref()
                        .and_then(|file| file_ids.get(file).copied()),
                    line: raw.line,
                    column: raw.column,
                    closure_output: raw.closure_output,
                    forwarded_only: raw.forwarded_only,
                });
            }
        }
        if program.dev_only_packages.contains(&package) {
            continue;
        }
        for raw in krate.instantiations.iter().filter(|raw| !raw.test) {
            let Some(target) = param(&raw.param) else {
                continue;
            };
            let arg = ty_arg(key_to_id, &raw.arg);
            let Some((file, holder)) = production_site(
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
            if seen.insert((target, arg.clone(), holder)) {
                program.instantiations.push(Instantiation {
                    param: target,
                    arg,
                    holder,
                    file,
                    line: raw.line,
                    column: raw.column,
                });
            }
        }
        merge_bound_sites(
            krate,
            package,
            file_ids,
            key_to_id,
            program,
            &mut seen_bounds,
        );
    }
    merge_test_instances(crates, key_to_id, program);
    program.bound_sites.sort_by(|a, b| {
        (a.trait_item, a.file, a.line, a.column, &a.kind).cmp(&(
            b.trait_item,
            b.file,
            b.line,
            b.column,
            &b.kind,
        ))
    });
    program.instantiations.sort_by(|a, b| {
        (a.param, a.file, a.line, a.column, &a.arg)
            .cmp(&(b.param, b.file, b.line, b.column, &b.arg))
    });
    program.instance_sets = super::instances::instance_sets(program);
}

/// The concrete types test code gives type parameters, directly or through other generic
/// items that forward their parameters, for both the test-use exemption and finding evidence.
fn merge_test_instances(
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
        let all_test = !is_production_unit(krate) || program.dev_only_packages.contains(&package);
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
                    if let Some(source) = generic_param(key_to_id, source)
                        && source != param
                    {
                        edges.entry(source).or_default().insert(param);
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

/// The bound sites of one production unit.
fn merge_bound_sites(
    krate: &CrateFacts,
    package: NodeId,
    file_ids: &HashMap<String, FileId>,
    key_to_id: &HashMap<CanonicalKey, ItemId>,
    program: &mut Program,
    seen: &mut HashSet<(ItemId, BoundKind, Option<ItemId>)>,
) {
    for raw in krate.bound_sites.iter().filter(|raw| !raw.test) {
        let Some(&trait_item) = key_to_id.get(&raw.trait_key) else {
            continue;
        };
        let kind = match &raw.kind {
            WireBoundKind::Param(bounded) => match generic_param(key_to_id, bounded) {
                Some(bounded) => BoundKind::Param(bounded),
                None => BoundKind::Untracked,
            },
            WireBoundKind::Dyn(object) => BoundKind::Dyn(ty_arg(key_to_id, object)),
            WireBoundKind::Untracked => BoundKind::Untracked,
        };
        let Some((file, holder)) = production_site(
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
        if seen.insert((trait_item, kind.clone(), holder)) {
            program.bound_sites.push(BoundSite {
                trait_item,
                kind,
                file,
                line: raw.line,
                column: raw.column,
            });
        }
    }
}

fn generic_param(
    key_to_id: &HashMap<CanonicalKey, ItemId>,
    raw: &WireParam,
) -> Option<GenericParam> {
    key_to_id.get(&raw.owner).map(|&owner| GenericParam {
        owner,
        index: raw.index,
    })
}

fn ty_arg(key_to_id: &HashMap<CanonicalKey, ItemId>, raw: &WireTyArg) -> TyArg {
    match raw {
        WireTyArg::Type {
            text,
            hash,
            key,
            kind,
        } => TyArg::Type {
            text: text.clone(),
            hash: *hash,
            key: key.as_ref().and_then(|key| key_to_id.get(key).copied()),
            kind: *kind,
        },
        WireTyArg::Param(source) => {
            generic_param(key_to_id, source).map_or(TyArg::Opaque, TyArg::Param)
        }
        WireTyArg::Opaque => TyArg::Opaque,
    }
}
