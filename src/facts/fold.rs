use std::collections::{HashMap, HashSet};

use crate::wire::{
    CanonicalKey, CrateFacts, ForwardTarget, WireBoundKind, WireLayer, WireLock, WireParam,
    WireSection, WireTyArg,
};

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
pub fn fold_targets(crates: &mut [CrateFacts]) {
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
    if path.first().is_some_and(|first| first == segment) {
        path.remove(0);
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
    for raw in &mut krate.lock_sections {
        path(&mut raw.module);
        raw.holder.iter_mut().for_each(key);
        if let WireLock::Field { field, .. } = &mut raw.lock {
            key(field);
        }
        match &mut raw.verdict {
            WireSection::Clean { callees } | WireSection::Unknown { callees, .. } => {
                callees.iter_mut().for_each(key);
            }
        }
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
    for raw in &mut krate.held_across_await {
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
    for raw in &mut krate.json_accesses {
        site(&mut raw.module, &mut raw.holder);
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
