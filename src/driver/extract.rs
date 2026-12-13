use std::collections::{BTreeSet, HashMap, HashSet};
use std::path::Path;

use rustc_attr_ir::{Attribute, AttributeKind};
use rustc_hir::def::{DefKind, Res};
use rustc_hir::def_id::{DefId, LocalDefId};
use rustc_hir::intravisit::{self, Visitor};
use rustc_hir::{
    self as hir, BodyId, ConstItemRhs, Expr, ExprKind, GenericArg, Impl, ImplItemKind,
    ItemKind as HirItemKind, MatchSource, Pat, PatExprKind, PatKind, QPath, TraitItemKind,
    TraitRef, TyKind, VariantData,
};
use rustc_middle::ty::{self, TyCtxt, TypeckResults};
use rustc_span::{ExpnKind, MacroKind, Span};

use korsai::wire::{
    CanonicalKey, CrateFacts, RawAccessor, RawBlockingCall, RawClock, RawCrateAllow, RawFile,
    RawForwarder, RawItem, RawModule, RawRef, RawSwallowedError, RawTraitImpl, RawTraitInfo, Role, TargetInfo,
    WireAccess, WireFieldFacts, WireItemKind, WorkspacePlan,
};

use super::access;
use super::blocking;
use super::body;
use super::clock::{self, Clock};
use super::errors;
use super::files::{file_name_to_path, file_stats, relative_path, span_line_count};
use super::keys::KeyBuilder;
use super::types;

pub fn extract(
    tcx: TyCtxt<'_>,
    plan: &WorkspacePlan,
    target: &TargetInfo,
    is_test_harness: bool,
) -> CrateFacts {
    let keys = KeyBuilder::new(tcx, plan, target);
    let ws_root = Path::new(&plan.workspace_root);
    let current_manifest_dir = plan
        .packages
        .iter()
        .find(|p| p.package == target.package)
        .map_or(plan.workspace_root.as_str(), |p| p.manifest_dir.as_str());

    let target_src = relative_path(ws_root, Path::new(&target.src_path))
        .unwrap_or_else(|| target.src_path.clone());

    let mut facts = CrateFacts {
        package: target.package.clone(),
        target_src,
        role: Some(target.role),
        rank: target.rank,
        is_test_harness,
        ..CrateFacts::default()
    };

    let (synthetic_items, test_fns) = collect_test_markers(tcx);
    let mut known_files = collect_modules(tcx, &keys, ws_root, target, &synthetic_items, &mut facts);
    let item_parents = collect_items(
        tcx,
        &keys,
        ws_root,
        target.role,
        &synthetic_items,
        &test_fns,
        &mut facts,
    );

    let mut walker = CrateWalker {
        tcx,
        keys: &keys,
        ws_root,
        manifest_dir: Path::new(current_manifest_dir),
        role: target.role,
        is_test_harness,
        synthetic_items: &synthetic_items,
        test_fns: &test_fns,
        item_parents: &item_parents,
        known_files: &mut known_files,
        included_files: Vec::new(),
        references: Vec::new(),
        forwarders: Vec::new(),
        accessors: Vec::new(),
        swallowed_errors: Vec::new(),
        blocking_calls: Vec::new(),
        timed: Vec::new(),
        paused_holders: Vec::new(),
        measured: HashSet::new(),
        measured_locals: HashSet::new(),
        context: WalkContext {
            module: keys.root_path(),
            holder: None,
            test: target.role != Role::Normal,
            in_async: false,
            in_drop: false,
            in_offload: false,
            in_saturating: false,
        },
        current_typeck: None,
    };

    let mut derive_used: BTreeSet<CanonicalKey> = BTreeSet::new();
    let crate_items = tcx.hir_crate_items(());
    for item_id in crate_items.free_items() {
        let item = tcx.hir_item(item_id);
        let local_did = item.owner_id.def_id;
        if synthetic_items.contains(&local_did) {
            continue;
        }
        if is_derived_impl(tcx, item) || is_external_bang_macro_item(&keys, item) {
            if target.role == Role::Normal && !is_test_harness {
                collect_macro_uses(tcx, &keys, item, &mut derive_used);
            }
            continue;
        }
        if matches!(
            item.kind,
            HirItemKind::Use(..) | HirItemKind::ExternCrate(..) | HirItemKind::Mod(..)
        ) {
            continue;
        }
        if !keys.is_top_level_def(local_did.to_def_id()) {
            continue;
        }
        walker.visit_top_item(item);
    }

    walker.settle_clocks(&mut facts.clocks);
    facts.files.extend(walker.included_files);
    facts.references = walker.references;
    facts.forwarders = walker.forwarders;
    facts.accessors = walker.accessors;
    facts.swallowed_errors = walker.swallowed_errors;
    facts.blocking_calls = walker.blocking_calls;
    facts.derive_used = derive_used.into_iter().collect();
    facts
}

fn collect_modules(
    tcx: TyCtxt<'_>,
    keys: &KeyBuilder<'_, '_>,
    ws_root: &Path,
    target: &TargetInfo,
    synthetic_items: &HashSet<LocalDefId>,
    facts: &mut CrateFacts,
) -> HashSet<String> {
    let mut known_files: HashSet<String> = HashSet::new();
    let root_rel = relative_path(ws_root, Path::new(&target.src_path));
    if let Some(ref rel) = root_rel {
        known_files.insert(rel.clone());
    }
    let root_path = Path::new(&target.src_path);
    let (root_lines, root_generated) = file_stats(root_path);
    facts.modules.push(RawModule {
        path: keys.root_path(),
        file: root_rel,
        lines: root_lines,
        generated: root_generated,
        inline_in_file: None,
        test_only: target.role != Role::Normal,
    });

    let crate_items = tcx.hir_crate_items(());
    let source_map = tcx.sess.source_map();
    for item_id in crate_items.free_items() {
        let item = tcx.hir_item(item_id);
        let local_did = item.owner_id.def_id;
        if synthetic_items.contains(&local_did) || is_external_bang_macro_item(keys, item) {
            continue;
        }
        if let HirItemKind::Mod(_, module) = &item.kind {
            if !keys.is_top_level_def(local_did.to_def_id()) {
                continue;
            }
            let mod_path = keys.module_path(local_did.to_def_id());
            let decl_file = span_file_path(source_map, item.span);
            let inner_file = span_file_path(source_map, module.spans.inner_span);
            let file_path = match (&decl_file, &inner_file) {
                (Some(d), Some(i)) if d != i => Some(i.clone()),
                (None, Some(i)) => Some(i.clone()),
                _ => None,
            };
            let (rel_file, lines, generated, inline_in_file) = if let Some(ref abs) = file_path {
                let rel = relative_path(ws_root, abs);
                let (count, is_gen) = file_stats(abs);
                if let Some(ref r) = rel {
                    known_files.insert(r.clone());
                }
                (rel, count, is_gen, None)
            } else {
                let inline_info = decl_file
                    .as_deref()
                    .and_then(|abs| relative_path(ws_root, abs))
                    .map(|rel| (rel, span_line_count(source_map, item.span)));
                (None, 0, false, inline_info)
            };
            facts.modules.push(RawModule {
                path: mod_path,
                file: rel_file,
                lines,
                generated,
                inline_in_file,
                test_only: target.role != Role::Normal,
            });
        }
    }
    known_files
}

#[allow(clippy::too_many_arguments)]
fn collect_items<'tcx>(
    tcx: TyCtxt<'tcx>,
    keys: &KeyBuilder<'_, 'tcx>,
    ws_root: &Path,
    role: Role,
    synthetic_items: &HashSet<LocalDefId>,
    test_fns: &HashSet<LocalDefId>,
    facts: &mut CrateFacts,
) -> HashMap<CanonicalKey, Option<CanonicalKey>> {
    let mut item_parents: HashMap<CanonicalKey, Option<CanonicalKey>> = HashMap::new();
    let supertraits = collect_supertraits(tcx, keys, synthetic_items);
    let (cli_dto_types, wasm_bindgen_exports) = collect_item_hints(tcx, synthetic_items);

    for item_id in tcx.hir_crate_items(()).free_items() {
        let item = tcx.hir_item(item_id);
        let local_did = item.owner_id.def_id;
        if synthetic_items.contains(&local_did) || !keys.is_top_level_def(local_did.to_def_id()) {
            continue;
        }
        // Record workspace trait impls even for derived impls so single-impl-trait counts them.
        if let HirItemKind::Impl(imp) = &item.kind
            && imp.of_trait.is_some()
        {
            record_trait_impl(tcx, keys, local_did, role, &mut facts.trait_impls);
        }
        if is_derived_impl(tcx, item) || is_external_bang_macro_item(keys, item) {
            continue;
        }
        collect_item(
            tcx,
            keys,
            ws_root,
            item,
            test_fns,
            &supertraits,
            &cli_dto_types,
            &wasm_bindgen_exports,
            facts,
            &mut item_parents,
        );
    }
    item_parents
}

fn collect_item_hints(
    tcx: TyCtxt<'_>,
    synthetic_items: &HashSet<LocalDefId>,
) -> (HashSet<DefId>, Vec<String>) {
    let mut cli_dto_types = HashSet::new();
    let mut wasm_exports = Vec::new();
    let has_wasm_bindgen = tcx
        .crates(())
        .iter()
        .any(|&c| tcx.crate_name(c).as_str() == "wasm_bindgen");

    for item_id in tcx.hir_crate_items(()).free_items() {
        let item = tcx.hir_item(item_id);
        let local_did = item.owner_id.def_id;
        if synthetic_items.contains(&local_did) {
            continue;
        }
        if let HirItemKind::Impl(imp) = &item.kind
            && imp.of_trait.is_some()
            && let Some(tr) = tcx.impl_opt_trait_ref(local_did.to_def_id())
        {
            let trait_did = tr.instantiate_identity().skip_normalization().def_id;
            let krate = tcx.crate_name(trait_did.krate);
            let name = tcx.item_name(trait_did);
            let is_cli_trait = matches!(
                (krate.as_str(), name.as_str()),
                ("clap" | "clap_builder", "Parser" | "Args" | "Subcommand")
                    | ("structopt", "StructOpt")
            );
            if is_cli_trait {
                let self_ty = types::peel_refs(
                    tcx.type_of(local_did.to_def_id())
                        .instantiate_identity()
                        .skip_normalization(),
                );
                if let ty::Adt(adt, _) = self_ty.kind() {
                    cli_dto_types.insert(adt.did());
                }
            }
        }
    }

    if has_wasm_bindgen {
        for owner in tcx.hir_crate_items(()).owners() {
            let hir_id = tcx.local_def_id_to_hir_id(owner);
            for attr in tcx.hir_attrs(hir_id) {
                if let Attribute::Parsed(AttributeKind::ExportName { name, .. }) = attr {
                    let s = name.as_str();
                    if s.starts_with("__wbg_") || s.starts_with("__wasm_bindgen") {
                        wasm_exports.push(s.to_owned());
                    }
                }
            }
        }
    }

    (cli_dto_types, wasm_exports)
}

fn is_wasm_bindgen_export(exports: &[String], fn_name: &str) -> bool {
    if exports.is_empty() {
        return false;
    }
    let lowered = fn_name.to_ascii_lowercase();
    let needle = format!("_{lowered}_");
    let suffix = format!("_{lowered}");
    exports.iter().any(|exp| {
        let e = exp.to_ascii_lowercase();
        e.contains(&needle) || e.ends_with(&suffix)
    })
}

fn collect_supertraits<'tcx>(
    tcx: TyCtxt<'tcx>,
    keys: &KeyBuilder<'_, 'tcx>,
    synthetic_items: &HashSet<LocalDefId>,
) -> HashSet<CanonicalKey> {
    let mut supertraits = HashSet::new();
    for item_id in tcx.hir_crate_items(()).free_items() {
        let item = tcx.hir_item(item_id);
        if synthetic_items.contains(&item.owner_id.def_id) {
            continue;
        }
        if let HirItemKind::Trait { bounds, .. } = &item.kind {
            for bound in *bounds {
                if let hir::GenericBound::Trait(poly) = bound
                    && let Res::Def(DefKind::Trait, did) = poly.trait_ref.path.res
                    && let Some(key) = keys.key_for_def(did)
                {
                    supertraits.insert(key);
                }
            }
        }
    }
    supertraits
}

fn record_trait_impl<'tcx>(
    tcx: TyCtxt<'tcx>,
    keys: &KeyBuilder<'_, 'tcx>,
    impl_local_did: LocalDefId,
    role: Role,
    out: &mut Vec<RawTraitImpl>,
) {
    let impl_did = impl_local_did.to_def_id();
    let Some(tr) = tcx.impl_opt_trait_ref(impl_did) else {
        return;
    };
    let trait_did = tr.instantiate_identity().skip_normalization().def_id;
    let Some(trait_key) = keys.key_for_def(trait_did) else {
        return;
    };
    let Some(impl_key) = keys.key_for_def(impl_did) else {
        return;
    };
    let self_ty = types::peel_refs(
        tcx.type_of(impl_did)
            .instantiate_identity()
            .skip_normalization(),
    );
    let is_blanket = matches!(self_ty.kind(), ty::Param(_));
    let self_is_local_adt = matches!(self_ty.kind(), ty::Adt(adt, _) if keys.is_workspace_def(adt.did()));
    out.push(RawTraitImpl {
        impl_key,
        trait_key,
        self_is_local_adt,
        is_blanket,
        test: role != Role::Normal,
    });
}

fn base_raw_item(
    key: CanonicalKey,
    owner: Vec<String>,
    parent: Option<CanonicalKey>,
    file: Option<String>,
    line: u32,
    exported: bool,
    from_macro: bool,
) -> RawItem {
    RawItem {
        name: key.name.clone(),
        owner,
        kind: key.kind,
        parent,
        file,
        line,
        trait_impl: false,
        takes_self: false,
        own_test: false,
        exported,
        allow_dead_code: false,
        dead_code_justified: false,
        is_entry_or_ffi: false,
        is_async: false,
        async_like: false,
        stringly_error: false,
        from_macro,
        is_cli_dto: false,
        field: None,
        crate_allow: None,
        key,
    }
}

#[allow(clippy::too_many_arguments, clippy::too_many_lines)]
fn collect_item<'tcx>(
    tcx: TyCtxt<'tcx>,
    keys: &KeyBuilder<'_, 'tcx>,
    ws_root: &Path,
    item: &hir::Item<'tcx>,
    test_fns: &HashSet<LocalDefId>,
    supertraits: &HashSet<CanonicalKey>,
    cli_dto_types: &HashSet<DefId>,
    wasm_bindgen_exports: &[String],
    facts: &mut CrateFacts,
    item_parents: &mut HashMap<CanonicalKey, Option<CanonicalKey>>,
) {
    let local_did = item.owner_id.def_id;
    let def_id = local_did.to_def_id();
    let owner = keys.module_path(def_id);
    let (file, line) = span_location(tcx, ws_root, item.span);
    let exported = tcx.effective_visibilities(()).is_reachable(local_did);
    let allow_dead_code = errors::has_unjustified_allow_dead_code(tcx, local_did);
    let dead_code_justified = errors::has_justified_allow_dead_code(tcx, local_did);
    let crate_allow = crate_allow(tcx, ws_root, local_did);
    let is_cli_dto = cli_dto_types.contains(&def_id);
    let vis_is_public = tcx.visibility(local_did).is_public();
    let from_macro = is_non_include_macro(item.span);
    let items = &mut facts.items;

    match &item.kind {
        HirItemKind::Struct(_, _, vdata) | HirItemKind::Union(_, _, vdata) => {
            if let Some(key) = keys.key_for_def(def_id) {
                let mut raw = base_raw_item(key.clone(), owner.clone(), None, file, line, exported, from_macro);
                raw.kind = WireItemKind::Type;
                raw.allow_dead_code = allow_dead_code;
                raw.dead_code_justified = dead_code_justified;
                raw.crate_allow.clone_from(&crate_allow);
                raw.is_entry_or_ffi = errors::is_entry_or_ffi(tcx, local_did, false, &key.name, item.span);
                raw.is_cli_dto = is_cli_dto;
                push_item(items, item_parents, raw);
                collect_fields(tcx, keys, ws_root, vdata, &owner, &key, items, item_parents);
            }
        }
        HirItemKind::Enum(_, _, enum_def) => {
            if let Some(key) = keys.key_for_def(def_id) {
                let mut raw = base_raw_item(key.clone(), owner.clone(), None, file.clone(), line, exported, from_macro);
                raw.kind = WireItemKind::Type;
                raw.allow_dead_code = allow_dead_code;
                raw.dead_code_justified = dead_code_justified;
                raw.crate_allow.clone_from(&crate_allow);
                raw.is_entry_or_ffi = errors::is_entry_or_ffi(tcx, local_did, false, &key.name, item.span);
                raw.is_cli_dto = is_cli_dto;
                push_item(items, item_parents, raw);
                for variant in enum_def.variants {
                    if let Some(var_key) = keys.key_for_def(variant.def_id.to_def_id()) {
                        let mut vraw = base_raw_item(var_key.clone(), owner.clone(), Some(key.clone()), file.clone(), line, exported, from_macro);
                        vraw.kind = WireItemKind::Variant;
                        push_item(items, item_parents, vraw);
                        collect_fields(tcx, keys, ws_root, &variant.data, &owner, &var_key, items, item_parents);
                    }
                }
            }
        }
        HirItemKind::Trait { items: trait_items, .. } => {
            if let Some(key) = keys.key_for_def(def_id) {
                facts.traits.push(RawTraitInfo {
                    key: key.clone(),
                    file: file.clone(),
                    line,
                    exported,
                    has_members: !trait_items.is_empty(),
                    is_supertrait: supertraits.contains(&key),
                });
                let mut raw = base_raw_item(key.clone(), owner.clone(), None, file.clone(), line, exported, from_macro);
                raw.kind = WireItemKind::Type;
                raw.allow_dead_code = allow_dead_code;
                raw.dead_code_justified = dead_code_justified;
                raw.crate_allow.clone_from(&crate_allow);
                push_item(items, item_parents, raw);
                for ti_ref in *trait_items {
                    let ti = tcx.hir_trait_item(*ti_ref);
                    if let Some(ti_key) = keys.key_for_def(ti.owner_id.def_id.to_def_id()) {
                        let mut traw = base_raw_item(ti_key, owner.clone(), Some(key.clone()), file.clone(), line, exported, from_macro);
                        traw.takes_self = matches!(&ti.kind, TraitItemKind::Fn(sig, _) if sig.decl.implicit_self().has_implicit_self());
                        push_item(items, item_parents, traw);
                    }
                }
            }
        }
        HirItemKind::TyAlias(..) => {
            if let Some(key) = keys.key_for_def(def_id) {
                let mut raw = base_raw_item(key, owner, None, file, line, exported, from_macro);
                raw.kind = WireItemKind::Type;
                raw.allow_dead_code = allow_dead_code;
                raw.dead_code_justified = dead_code_justified;
                raw.crate_allow.clone_from(&crate_allow);
                push_item(items, item_parents, raw);
            }
        }
        HirItemKind::Const(..) | HirItemKind::Static(..) => {
            if let Some(key) = keys.key_for_def(def_id) {
                let ffi = errors::is_entry_or_ffi(tcx, local_did, false, &key.name, item.span);
                let mut raw = base_raw_item(key, owner, None, file, line, exported, from_macro);
                raw.kind = WireItemKind::Constant;
                raw.allow_dead_code = allow_dead_code;
                raw.dead_code_justified = dead_code_justified;
                raw.crate_allow.clone_from(&crate_allow);
                raw.is_entry_or_ffi = ffi;
                push_item(items, item_parents, raw);
            }
        }
        HirItemKind::Fn { sig, body, .. } => {
            if let Some(key) = keys.key_for_def(def_id) {
                let own_test = test_fns.contains(&local_did) || has_test_attr(tcx, local_did);
                let is_async = sig.header.is_async();
                let async_like =
                    !is_async && blocking::is_async_like(tcx, local_did, tcx.hir_body(*body));
                let is_extern = !matches!(sig.header.abi, rustc_abi::ExternAbi::Rust);
                let ffi = errors::is_entry_or_ffi(tcx, local_did, is_extern, &key.name, item.span)
                    || is_wasm_bindgen_export(wasm_bindgen_exports, &key.name);
                let mut raw = base_raw_item(key, owner, None, file, line, exported, from_macro);
                raw.kind = WireItemKind::Function;
                raw.takes_self = sig.decl.implicit_self().has_implicit_self();
                raw.own_test = own_test;
                raw.allow_dead_code = allow_dead_code;
                raw.dead_code_justified = dead_code_justified;
                raw.crate_allow.clone_from(&crate_allow);
                raw.is_entry_or_ffi = ffi;
                raw.is_async = is_async;
                raw.async_like = async_like;
                raw.stringly_error = !own_test
                    && vis_is_public
                    && !ffi
                    && errors::is_stringly_error_fn(tcx, local_did, is_async);
                push_item(items, item_parents, raw);
            }
        }
        HirItemKind::Impl(imp) => {
            collect_impl(
                tcx,
                keys,
                ws_root,
                local_did,
                imp,
                &owner,
                wasm_bindgen_exports,
                items,
                item_parents,
            );
        }
        _ => {}
    }
}

fn crate_allow(tcx: TyCtxt<'_>, ws_root: &Path, local_did: LocalDefId) -> Option<RawCrateAllow> {
    let (attr_span, allowed) = errors::crate_root_dead_code_allow(tcx, local_did)?;
    let (file, line) = span_location(tcx, ws_root, attr_span);
    Some(RawCrateAllow {
        file,
        line,
        lint: allowed,
    })
}

fn push_item(
    items: &mut Vec<RawItem>,
    item_parents: &mut HashMap<CanonicalKey, Option<CanonicalKey>>,
    item: RawItem,
) {
    item_parents.insert(item.key.clone(), item.parent.clone());
    items.push(item);
}

#[allow(clippy::too_many_arguments)]
fn collect_fields<'tcx>(
    tcx: TyCtxt<'tcx>,
    keys: &KeyBuilder<'_, 'tcx>,
    ws_root: &Path,
    vdata: &VariantData<'tcx>,
    owner: &[String],
    parent_key: &CanonicalKey,
    items: &mut Vec<RawItem>,
    item_parents: &mut HashMap<CanonicalKey, Option<CanonicalKey>>,
) {
    for field in vdata.fields() {
        let field_did = field.def_id.to_def_id();
        if let Some(field_key) = keys.key_for_def(field_did) {
            let ty = tcx.type_of(field_did).instantiate_identity().skip_normalization();
            let shape = types::shape(tcx, ty);
            let may_escape = !field.vis_span.is_empty();
            let (file, line) = span_location(tcx, ws_root, field.span);
            let exported = tcx.effective_visibilities(()).is_reachable(field.def_id);
            push_item(
                items,
                item_parents,
                RawItem {
                    name: field_key.name.clone(),
                    owner: owner.to_vec(),
                    kind: WireItemKind::Field,
                    parent: Some(parent_key.clone()),
                    file,
                    line,
                    trait_impl: false,
                    takes_self: false,
                    own_test: false,
                    exported,
                    allow_dead_code: false,
                    dead_code_justified: false,
                    is_entry_or_ffi: false,
                    is_async: false,
                    async_like: false,
                    stringly_error: false,
                    from_macro: is_non_include_macro(field.span),
                    is_cli_dto: false,
                    field: Some(WireFieldFacts { shape, may_escape }),
                    crate_allow: None,
                    key: field_key,
                },
            );
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn collect_impl<'tcx>(
    tcx: TyCtxt<'tcx>,
    keys: &KeyBuilder<'_, 'tcx>,
    ws_root: &Path,
    impl_local_did: LocalDefId,
    imp: &Impl<'tcx>,
    owner: &[String],
    wasm_bindgen_exports: &[String],
    items: &mut Vec<RawItem>,
    item_parents: &mut HashMap<CanonicalKey, Option<CanonicalKey>>,
) {
    let impl_did = impl_local_did.to_def_id();
    let Some(impl_key) = keys.key_for_def(impl_did) else {
        return;
    };
    let local_target = keys.local_impl_target(impl_did);
    let impl_span = tcx.def_span(impl_did);
    let (impl_file, impl_line) = span_location(tcx, ws_root, impl_span);
    let impl_from_macro = is_non_include_macro(impl_span);
    push_item(
        items,
        item_parents,
        RawItem {
            name: impl_key.name.clone(),
            owner: owner.to_vec(),
            kind: WireItemKind::Impl,
            parent: local_target.clone(),
            file: impl_file,
            line: impl_line,
            trait_impl: imp.of_trait.is_some(),
            takes_self: false,
            own_test: false,
            exported: true,
            allow_dead_code: false,
            dead_code_justified: false,
            is_entry_or_ffi: false,
            is_async: false,
            async_like: false,
            stringly_error: false,
            from_macro: impl_from_macro,
            is_cli_dto: false,
            field: None,
            crate_allow: None,
            key: impl_key.clone(),
        },
    );
    let assoc_parent = local_target.unwrap_or(impl_key);
    let is_trait_impl = imp.of_trait.is_some();
    let parent_exported = !is_trait_impl && impl_target_is_exported(tcx, impl_did);

    for ii_ref in imp.items {
        let ii = tcx.hir_impl_item(*ii_ref);
        let ii_local = ii.owner_id.def_id;
        let ii_did = ii_local.to_def_id();
        let Some(ii_key) = keys.key_for_def(ii_did) else {
            continue;
        };
        let (file, line) = span_location(tcx, ws_root, ii.span);
        let vis_is_public = !is_trait_impl && tcx.visibility(ii_local).is_public();
        let exported = tcx.effective_visibilities(()).is_reachable(ii_local)
            || (vis_is_public && parent_exported);
        let allow_dead_code = errors::has_unjustified_allow_dead_code(tcx, ii_local);
        let dead_code_justified = errors::has_justified_allow_dead_code(tcx, ii_local);
        let from_macro = impl_from_macro || is_non_include_macro(ii.span);
        let (takes_self, is_async, is_extern, async_like) = match &ii.kind {
            ImplItemKind::Fn(sig, body) => (
                sig.decl.implicit_self().has_implicit_self(),
                sig.header.is_async(),
                !matches!(sig.header.abi, rustc_abi::ExternAbi::Rust),
                !sig.header.is_async()
                    && blocking::is_async_like(tcx, ii_local, tcx.hir_body(*body)),
            ),
            _ => (false, false, false, false),
        };
        let ffi = errors::is_entry_or_ffi(tcx, ii_local, is_extern, ii.ident.as_str(), ii.span)
            || is_wasm_bindgen_export(wasm_bindgen_exports, ii.ident.as_str());
        let stringly = matches!(ii.kind, ImplItemKind::Fn(..))
            && vis_is_public
            && !is_trait_impl
            && !ffi
            && errors::is_stringly_error_fn(tcx, ii_local, is_async);
        push_item(
            items,
            item_parents,
            RawItem {
                name: ii_key.name.clone(),
                owner: owner.to_vec(),
                kind: ii_key.kind,
                parent: Some(assoc_parent.clone()),
                file,
                line,
                trait_impl: is_trait_impl,
                takes_self,
                own_test: false,
                exported,
                allow_dead_code,
                dead_code_justified,
                is_entry_or_ffi: ffi,
                is_async,
                async_like,
                stringly_error: stringly,
                from_macro,
                is_cli_dto: false,
                field: None,
                crate_allow: crate_allow(tcx, ws_root, ii_local),
                key: ii_key,
            },
        );
    }
}

fn is_non_include_macro(span: Span) -> bool {
    if !span.from_expansion() {
        return false;
    }
    let expn = span.ctxt().outer_expn_data();
    !matches!(expn.kind, ExpnKind::Macro(MacroKind::Bang, name) if name.as_str() == "include")
}

fn impl_target_is_exported(tcx: TyCtxt<'_>, impl_did: DefId) -> bool {
    let self_ty = types::peel_refs(
        tcx.type_of(impl_did)
            .instantiate_identity()
            .skip_normalization(),
    );
    match self_ty.kind() {
        ty::Adt(adt, _) => adt
            .did()
            .as_local()
            .is_some_and(|local| tcx.effective_visibilities(()).is_reachable(local)),
        _ => false,
    }
}

struct MacroUseVisitor<'a, 'tcx> {
    tcx: TyCtxt<'tcx>,
    keys: &'a KeyBuilder<'a, 'tcx>,
    typeck: Option<&'tcx TypeckResults<'tcx>>,
    used: &'a mut BTreeSet<CanonicalKey>,
}

impl MacroUseVisitor<'_, '_> {
    fn record_did(&mut self, def_id: DefId) {
        if let Some(key) = self.keys.key_for_def(def_id) {
            self.used.insert(key);
        }
    }

    fn record_res(&mut self, res: Res) {
        if let Res::Def(_, did) = res {
            self.record_did(did);
        }
    }

    fn visit_owner_body(&mut self, owner_did: LocalDefId, body_id: BodyId) {
        let prev = self.typeck;
        if self.tcx.has_typeck_results(owner_did) {
            self.typeck = Some(self.tcx.typeck(owner_did));
        }
        intravisit::walk_body(self, self.tcx.hir_body(body_id));
        self.typeck = prev;
    }
}

impl<'tcx> Visitor<'tcx> for MacroUseVisitor<'_, 'tcx> {
    fn visit_nested_item(&mut self, id: hir::ItemId) {
        self.visit_item(self.tcx.hir_item(id));
    }

    fn visit_nested_impl_item(&mut self, id: hir::ImplItemId) {
        let ii = self.tcx.hir_impl_item(id);
        let prev = self.typeck;
        self.typeck = None;
        intravisit::walk_generics(self, ii.generics);
        match ii.kind {
            ImplItemKind::Fn(sig, body_id) => {
                intravisit::walk_fn_decl(self, sig.decl);
                self.visit_owner_body(ii.owner_id.def_id, body_id);
            }
            ImplItemKind::Const(ty, ConstItemRhs::Body(body_id)) => {
                self.visit_ty_unambig(ty);
                self.visit_owner_body(ii.owner_id.def_id, body_id);
            }
            ImplItemKind::Type(ty) | ImplItemKind::Const(ty, ConstItemRhs::Direct(_)) => {
                self.visit_ty_unambig(ty);
            }
        }
        self.typeck = prev;
    }

    fn visit_nested_body(&mut self, id: BodyId) {
        let owner = self.tcx.hir_body_owner_def_id(id);
        let prev = self.typeck;
        if self.tcx.has_typeck_results(owner) {
            self.typeck = Some(self.tcx.typeck(owner));
        }
        intravisit::walk_body(self, self.tcx.hir_body(id));
        self.typeck = prev;
    }

    fn visit_item(&mut self, item: &'tcx hir::Item<'tcx>) {
        let prev = self.typeck;
        self.typeck = None;
        match &item.kind {
            HirItemKind::Const(_, generics, ty, ConstItemRhs::Body(body_id)) => {
                intravisit::walk_generics(self, generics);
                self.visit_ty_unambig(ty);
                self.visit_owner_body(item.owner_id.def_id, *body_id);
            }
            HirItemKind::Static(_, _, ty, body_id) => {
                self.visit_ty_unambig(ty);
                self.visit_owner_body(item.owner_id.def_id, *body_id);
            }
            HirItemKind::Fn {
                sig,
                generics,
                body: body_id,
                ..
            } => {
                intravisit::walk_generics(self, generics);
                intravisit::walk_fn_decl(self, sig.decl);
                self.visit_owner_body(item.owner_id.def_id, *body_id);
            }
            HirItemKind::Impl(imp) => {
                intravisit::walk_generics(self, imp.generics);
                self.visit_ty_unambig(imp.self_ty);
                for ii_ref in imp.items {
                    self.visit_nested_impl_item(*ii_ref);
                }
            }
            HirItemKind::Mod(_, module) => {
                for &child in module.item_ids {
                    self.visit_nested_item(child);
                }
            }
            _ => intravisit::walk_item(self, item),
        }
        self.typeck = prev;
    }

    fn visit_ty(&mut self, ty: &'tcx hir::Ty<'tcx, hir::AmbigArg>) {
        if let TyKind::Path(ref qpath) = ty.kind {
            if let Some(typeck) = self.typeck
                && typeck.hir_owner == ty.hir_id.owner
            {
                self.record_res(typeck.qpath_res(qpath, ty.hir_id));
            } else if let QPath::Resolved(_, path) = qpath {
                self.record_res(path.res);
            }
        }
        intravisit::walk_ty(self, ty);
    }

    fn visit_pat(&mut self, pat: &'tcx Pat<'tcx>) {
        if let Some(typeck) = self.typeck
            && typeck.hir_owner == pat.hir_id.owner
        {
            match &pat.kind {
                PatKind::TupleStruct(qpath, _, _) | PatKind::Struct(qpath, _, _) => {
                    self.record_res(typeck.qpath_res(qpath, pat.hir_id));
                }
                _ => {}
            }
        }
        intravisit::walk_pat(self, pat);
    }

    fn visit_expr(&mut self, expr: &'tcx Expr<'tcx>) {
        if let Some(typeck) = self.typeck
            && typeck.hir_owner == expr.hir_id.owner
        {
            match &expr.kind {
                ExprKind::Path(qpath) => {
                    self.record_res(typeck.qpath_res(qpath, expr.hir_id));
                }
                ExprKind::Struct(qpath, ..) => {
                    self.record_res(typeck.qpath_res(qpath, expr.hir_id));
                }
                ExprKind::MethodCall(..) => {
                    if let Some(did) = typeck.type_dependent_def_id(expr.hir_id) {
                        self.record_did(did);
                    }
                }
                _ => {}
            }
        }
        intravisit::walk_expr(self, expr);
    }
}

fn collect_macro_uses<'tcx>(
    tcx: TyCtxt<'tcx>,
    keys: &KeyBuilder<'_, 'tcx>,
    item: &'tcx hir::Item<'tcx>,
    used: &mut BTreeSet<CanonicalKey>,
) {
    let mut visitor = MacroUseVisitor {
        tcx,
        keys,
        typeck: None,
        used,
    };
    visitor.visit_item(item);
}

fn span_location(tcx: TyCtxt<'_>, ws_root: &Path, span: Span) -> (Option<String>, u32) {
    let source_map = tcx.sess.source_map();
    let effective = if span.from_expansion() {
        span.source_callsite()
    } else {
        span
    };
    let loc = source_map.lookup_char_pos(effective.lo());
    let file = file_name_to_path(&loc.file.name).and_then(|abs| relative_path(ws_root, &abs));
    let line = u32::try_from(loc.line).unwrap_or(u32::MAX).max(1);
    (file, line)
}

/// Identifies compiler-generated test harness items (`#[rustc_test_marker]`, `#[rustc_main]`)
/// and extracts the `LocalDefId`s of the actual `#[test]` functions they point to.
fn collect_test_markers(tcx: TyCtxt<'_>) -> (HashSet<LocalDefId>, HashSet<LocalDefId>) {
    let mut synthetic = HashSet::new();
    let mut test_fns = HashSet::new();
    let crate_items = tcx.hir_crate_items(());

    // Map (parent_mod, fn_name) -> LocalDefId for quick matching of test markers.
    let mut mod_fns: HashMap<(DefId, String), LocalDefId> = HashMap::new();
    for item_id in crate_items.free_items() {
        let item = tcx.hir_item(item_id);
        let local_did = item.owner_id.def_id;
        if let HirItemKind::Fn { ident, .. } = item.kind {
            let parent = tcx.parent(local_did.to_def_id());
            mod_fns.insert((parent, ident.as_str().to_owned()), local_did);
        }
    }

    for item_id in crate_items.free_items() {
        let item = tcx.hir_item(item_id);
        let local_did = item.owner_id.def_id;
        let attrs = tcx.hir_attrs(item.hir_id());
        let is_marker = attrs
            .iter()
            .any(|attr| matches!(attr, Attribute::Parsed(AttributeKind::RustcTestMarker(_))));
        let is_test_harness_main = attrs
            .iter()
            .any(|attr| matches!(attr, Attribute::Parsed(AttributeKind::RustcMain)))
            && item.span.from_expansion();

        if is_marker {
            synthetic.insert(local_did);
            if let HirItemKind::Const(ident, ..) = item.kind {
                let parent = tcx.parent(local_did.to_def_id());
                if let Some(&fn_did) = mod_fns.get(&(parent, ident.as_str().to_owned())) {
                    test_fns.insert(fn_did);
                }
            }
        } else if is_test_harness_main {
            synthetic.insert(local_did);
        }
    }
    (synthetic, test_fns)
}

fn is_external_bang_macro_item(keys: &KeyBuilder<'_, '_>, item: &hir::Item<'_>) -> bool {
    if !item.span.from_expansion() {
        return false;
    }
    let expn = item.span.ctxt().outer_expn_data();
    matches!(expn.kind, ExpnKind::Macro(MacroKind::Bang, name) if name.as_str() != "include")
        && expn
            .macro_def_id
            .is_some_and(|did| !keys.is_workspace_def(did))
}

fn is_derived_impl(tcx: TyCtxt<'_>, item: &hir::Item<'_>) -> bool {
    if item.span.from_expansion()
        && matches!(
            item.span.ctxt().outer_expn_data().kind,
            ExpnKind::Macro(MacroKind::Derive, _)
        )
    {
        return true;
    }
    if !matches!(item.kind, HirItemKind::Impl(_)) {
        return false;
    }
    tcx.hir_attrs(item.hir_id())
        .iter()
        .any(|attr| matches!(attr, Attribute::Parsed(AttributeKind::AutomaticallyDerived)))
}

fn has_test_attr(tcx: TyCtxt<'_>, local_did: LocalDefId) -> bool {
    let hir_id = tcx.local_def_id_to_hir_id(local_did);
    tcx.hir_attrs(hir_id).iter().any(|attr| match attr {
        Attribute::Parsed(AttributeKind::RustcTestMarker(_)) => true,
        Attribute::Tool { item, .. } => item
            .path
            .segments
            .last()
            .is_some_and(|s| s.as_str() == "test"),
        _ => false,
    })
}

#[allow(clippy::struct_excessive_bools)]
#[derive(Clone)]
struct WalkContext {
    module: Vec<String>,
    holder: Option<CanonicalKey>,
    test: bool,
    in_async: bool,
    in_drop: bool,
    in_offload: bool,
    in_saturating: bool,
}

struct Timed {
    call: &'static str,
    clock: Clock,
    file: String,
    line: u32,
    module: Vec<String>,
    holder: Option<CanonicalKey>,
    in_test: bool,
}

struct CrateWalker<'a, 'tcx> {
    tcx: TyCtxt<'tcx>,
    keys: &'a KeyBuilder<'a, 'tcx>,
    ws_root: &'a Path,
    manifest_dir: &'a Path,
    role: Role,
    is_test_harness: bool,
    synthetic_items: &'a HashSet<LocalDefId>,
    test_fns: &'a HashSet<LocalDefId>,
    item_parents: &'a HashMap<CanonicalKey, Option<CanonicalKey>>,
    known_files: &'a mut HashSet<String>,
    included_files: Vec<RawFile>,
    references: Vec<RawRef>,
    forwarders: Vec<RawForwarder>,
    accessors: Vec<RawAccessor>,
    swallowed_errors: Vec<RawSwallowedError>,
    blocking_calls: Vec<RawBlockingCall>,
    timed: Vec<Timed>,
    paused_holders: Vec<Option<CanonicalKey>>,
    /// Holders that assert on an elapsed-time measurement.
    measured: HashSet<Option<CanonicalKey>>,
    /// Locals holding an elapsed-time measurement, until an assertion reads them.
    measured_locals: HashSet<hir::HirId>,
    context: WalkContext,
    current_typeck: Option<&'tcx TypeckResults<'tcx>>,
}

impl<'tcx> CrateWalker<'_, 'tcx> {
    #[allow(clippy::too_many_lines)]
    fn visit_top_item(&mut self, item: &'tcx hir::Item<'tcx>) {
        let local_did = item.owner_id.def_id;
        let def_id = local_did.to_def_id();
        let prev = self.context.clone();

        self.context.module = self.keys.module_path(def_id);
        self.context.test = self.role != Role::Normal;

        match &item.kind {
            HirItemKind::Impl(imp) => {
                self.context.holder = None;
                self.context.in_drop = errors::is_drop_impl(self.tcx, def_id);
                // Visit impl header (generics, trait ref, self_ty).
                intravisit::walk_generics(self, imp.generics);
                if let Some(of_trait) = imp.of_trait {
                    self.visit_trait_ref(&of_trait.trait_ref);
                }
                self.visit_ty_unambig(imp.self_ty);
                // Visit each associated item inside the impl.
                let is_trait_impl = imp.of_trait.is_some();
                for ii_ref in imp.items {
                    let ii = self.tcx.hir_impl_item(*ii_ref);
                    self.visit_assoc_impl_item(ii, is_trait_impl);
                }
            }
            HirItemKind::Trait {
                generics,
                bounds,
                items: trait_items,
                ..
            } => {
                self.context.holder = self.keys.key_for_def(def_id);
                intravisit::walk_generics(self, generics);
                for bound in *bounds {
                    intravisit::walk_param_bound(self, bound);
                }
                for ti_ref in *trait_items {
                    let ti = self.tcx.hir_trait_item(*ti_ref);
                    self.visit_assoc_trait_item(ti);
                }
            }
            HirItemKind::Fn {
                ident,
                sig,
                generics,
                body: body_id,
                ..
            } => {
                let item_key = self.keys.key_for_def(def_id);
                let is_test = self.test_fns.contains(&local_did) || has_test_attr(self.tcx, local_did);
                self.context.holder.clone_from(&item_key);
                self.context.test = self.context.test || is_test;
                self.context.in_async = sig.header.is_async();
                self.context.in_saturating = ident.as_str().starts_with("saturating_");

                if clock::starts_paused_attr(self.tcx.hir_attrs(item.hir_id())) {
                    self.paused_holders.push(item_key.clone());
                }

                if let Some(ref key) = item_key {
                    let hir_body = self.tcx.hir_body(*body_id);
                    let wrappers = body::wrappers(
                        self.tcx,
                        self.keys,
                        local_did,
                        sig.decl,
                        hir_body,
                        key,
                        None,
                    );
                    self.forwarders.extend(wrappers.forwarder);
                    self.accessors.extend(wrappers.accessor);
                }

                intravisit::walk_generics(self, generics);
                intravisit::walk_fn_decl(self, sig.decl);
                self.visit_fn_body(local_did, *body_id);
            }
            HirItemKind::Struct(_, generics, vdata) | HirItemKind::Union(_, generics, vdata) => {
                self.context.holder = self.keys.key_for_def(def_id);
                intravisit::walk_generics(self, generics);
                self.visit_variant_fields(vdata);
            }
            HirItemKind::Enum(_, generics, enum_def) => {
                self.context.holder = self.keys.key_for_def(def_id);
                intravisit::walk_generics(self, generics);
                for variant in enum_def.variants {
                    let var_prev = self.context.clone();
                    self.context.holder = self.keys.key_for_def(variant.def_id.to_def_id());
                    self.visit_variant_fields(&variant.data);
                    if let Some(disr) = variant.disr_expr {
                        self.visit_fn_body(disr.def_id, disr.body);
                    }
                    self.context = var_prev;
                }
            }
            HirItemKind::TyAlias(_, generics, ty) => {
                self.context.holder = self.keys.key_for_def(def_id);
                intravisit::walk_generics(self, generics);
                self.visit_ty_unambig(ty);
            }
            HirItemKind::Const(_, generics, ty, rhs) => {
                self.context.holder = self.keys.key_for_def(def_id);
                intravisit::walk_generics(self, generics);
                self.visit_ty_unambig(ty);
                self.visit_const_rhs(local_did, *rhs);
            }
            HirItemKind::Static(_, _, ty, body_id) => {
                self.context.holder = self.keys.key_for_def(def_id);
                self.visit_ty_unambig(ty);
                self.visit_fn_body(local_did, *body_id);
            }
            _ => {}
        }

        self.context = prev;
    }

    fn visit_const_rhs(&mut self, owner_did: LocalDefId, rhs: ConstItemRhs<'tcx>) {
        match rhs {
            ConstItemRhs::Body(body_id) => self.visit_fn_body(owner_did, body_id),
            ConstItemRhs::Direct(const_arg) => {
                if let hir::ConstArgKind::Anon(anon) = const_arg.kind {
                    self.visit_fn_body(anon.def_id, anon.body);
                }
            }
        }
    }

    fn visit_variant_fields(&mut self, vdata: &'tcx VariantData<'tcx>) {
        for field in vdata.fields() {
            let prev = self.context.clone();
            self.context.holder = self.keys.key_for_def(field.def_id.to_def_id());
            self.visit_ty_unambig(field.ty);
            self.context = prev;
        }
    }

    fn visit_assoc_impl_item(&mut self, ii: &'tcx hir::ImplItem<'tcx>, is_trait_impl: bool) {
        let local_did = ii.owner_id.def_id;
        let def_id = local_did.to_def_id();
        let prev = self.context.clone();
        let item_key = self.keys.key_for_def(def_id);
        // Members of an impl nested in a function body have no key: their uses belong to
        // the enclosing function.
        if item_key.is_some() {
            self.context.holder.clone_from(&item_key);
        }

        intravisit::walk_generics(self, ii.generics);
        match &ii.kind {
            ImplItemKind::Fn(sig, body_id) => {
                self.context.in_async = sig.header.is_async();
                self.context.in_saturating = ii.ident.as_str().starts_with("saturating_");
                if !is_trait_impl
                    && let Some(ref key) = item_key
                {
                    let parent_key = self.item_parents.get(key).and_then(|p| p.as_ref());
                    let hir_body = self.tcx.hir_body(*body_id);
                    let wrappers = body::wrappers(
                        self.tcx,
                        self.keys,
                        local_did,
                        sig.decl,
                        hir_body,
                        key,
                        parent_key,
                    );
                    self.forwarders.extend(wrappers.forwarder);
                    self.accessors.extend(wrappers.accessor);
                }
                intravisit::walk_fn_decl(self, sig.decl);
                self.visit_fn_body(local_did, *body_id);
            }
            ImplItemKind::Const(ty, rhs) => {
                self.visit_ty_unambig(ty);
                self.visit_const_rhs(local_did, *rhs);
            }
            ImplItemKind::Type(ty) => {
                self.visit_ty_unambig(ty);
            }
        }
        self.context = prev;
    }

    fn visit_assoc_trait_item(&mut self, ti: &'tcx hir::TraitItem<'tcx>) {
        let local_did = ti.owner_id.def_id;
        let def_id = local_did.to_def_id();
        let prev = self.context.clone();
        self.context.holder = self.keys.key_for_def(def_id);

        intravisit::walk_generics(self, ti.generics);
        match &ti.kind {
            TraitItemKind::Fn(sig, trait_fn) => {
                self.context.in_async = sig.header.is_async();
                self.context.in_saturating = ti.ident.as_str().starts_with("saturating_");
                intravisit::walk_fn_decl(self, sig.decl);
                if let hir::TraitFn::Provided(body_id) = trait_fn {
                    self.visit_fn_body(local_did, *body_id);
                }
            }
            TraitItemKind::Const(ty, rhs_opt) => {
                self.visit_ty_unambig(ty);
                if let Some(rhs) = rhs_opt {
                    self.visit_const_rhs(local_did, *rhs);
                }
            }
            TraitItemKind::Type(bounds, ty_opt) => {
                for bound in *bounds {
                    intravisit::walk_param_bound(self, bound);
                }
                if let Some(ty) = ty_opt {
                    self.visit_ty_unambig(ty);
                }
            }
        }
        self.context = prev;
    }

    fn visit_fn_body(&mut self, owner_did: LocalDefId, body_id: BodyId) {
        let prev_typeck = self.current_typeck;
        self.current_typeck = Some(self.tcx.typeck(owner_did));
        let hir_body = self.tcx.hir_body(body_id);
        intravisit::walk_body(self, hir_body);
        self.current_typeck = prev_typeck;
    }

    fn written_by_another_package(&self, span: Span) -> bool {
        if !span.from_expansion() {
            return false;
        }
        let expn = span.ctxt().outer_expn_data();
        if matches!(expn.kind, ExpnKind::Macro(MacroKind::Bang, name) if name.as_str() == "include")
        {
            return false;
        }
        let source_map = self.tcx.sess.source_map();
        let Some(file) = span_file_path(source_map, span) else {
            return true;
        };
        !file.starts_with(self.manifest_dir)
    }

    fn position(&mut self, span: Span) -> Option<(String, u32)> {
        let source_map = self.tcx.sess.source_map();
        // Use callsite for macro expansions originating within the same package,
        // or the span's own location if it's an `include!()` file inside the workspace.
        let effective = if span.from_expansion() {
            let own_file = span_file_path(source_map, span);
            if own_file
                .as_ref()
                .is_some_and(|p| p.starts_with(self.ws_root))
            {
                // Keep real file for `include!()` or local macro body inside workspace;
                // Wait: for `macros` fixture (macro defined in same package), callsite is
                // where the macro is invoked. Check if it's `include!`.
                let expn = span.ctxt().outer_expn_data();
                if matches!(expn.kind, rustc_span::ExpnKind::Macro(_, name) if name.as_str() == "include") {
                    span
                } else {
                    span.source_callsite()
                }
            } else {
                span.source_callsite()
            }
        } else {
            span
        };

        let loc = source_map.lookup_char_pos(effective.lo());
        let abs = file_name_to_path(&loc.file.name)?;
        let rel = relative_path(self.ws_root, &abs)?;
        if self.known_files.insert(rel.clone()) {
            let (lines, generated) = file_stats(&abs);
            self.included_files.push(RawFile {
                path: rel.clone(),
                module: self.context.module.clone(),
                test: self.context.test,
                lines,
                generated,
            });
        }
        let line = u32::try_from(loc.line).unwrap_or(u32::MAX).max(1);
        Some((rel, line))
    }

    fn record_def_ref(
        &mut self,
        span: Span,
        def_id: DefId,
        access: WireAccess,
        result: Option<WireAccess>,
    ) {
        // A reference expanded from another package's macro (`common::log_event!` expanding to
        // `$crate::telemetry::emit(..)`) still keeps its target alive; it is recorded at the
        // user's call site and flagged so structural rules can ignore it.
        let foreign_macro = self.written_by_another_package(span);
        let Some(item) = self.keys.key_for_def(def_id) else {
            return;
        };
        let span = if foreign_macro { span.source_callsite() } else { span };
        let Some((file, line)) = self.position(span) else {
            return;
        };
        self.references.push(RawRef {
            file,
            line,
            from: self.context.module.clone(),
            holder: self.context.holder.clone(),
            item,
            access,
            result,
            test: self.context.test,
            offloaded: self.context.in_offload,
            foreign_macro,
        });
    }

    fn record_res(&mut self, span: Span, res: Res, access: WireAccess, result: Option<WireAccess>) {
        match res {
            Res::Def(_, def_id) => self.record_def_ref(span, def_id, access, result),
            Res::SelfTyAlias { alias_to, .. } => {
                self.record_def_ref(span, alias_to, access, result);
            }
            Res::SelfCtor(impl_did) => {
                self.record_def_ref(span, impl_did, access, result);
            }
            _ => {}
        }
    }

    fn maybe_record_blocking(&mut self, span: Span, def_id: DefId, receiver: Option<ty::Ty<'tcx>>) {
        if self.context.test || self.context.in_offload || self.written_by_another_package(span) {
            return;
        }
        if self.keys.is_workspace_def(def_id) {
            return;
        }
        let Some(call) = blocking::blocking_call(self.tcx, def_id)
            .map(str::to_owned)
            .or_else(|| receiver.and_then(|ty| blocking::blocking_file_io(self.tcx, def_id, ty)))
        else {
            return;
        };
        let Some((file, line)) = self.position(span) else {
            return;
        };
        self.blocking_calls.push(RawBlockingCall {
            file,
            line,
            module: self.context.module.clone(),
            holder: self.context.holder.clone(),
            call,
            in_async: self.context.in_async,
            in_test: self.context.test,
        });
    }

    fn record_swallowed(&mut self, span: Span, kind: &'static str) {
        let Some((file, line)) = self.position(span) else {
            return;
        };
        self.swallowed_errors.push(RawSwallowedError {
            file,
            line,
            module: self.context.module.clone(),
            holder: self.context.holder.clone(),
            kind: kind.to_owned(),
            in_test: self.context.test,
        });
    }

    fn maybe_record_clock(&mut self, span: Span, hir_id: hir::HirId, def_id: DefId, args: &[Expr<'tcx>]) {
        if self.role == Role::Bench || !(self.is_test_harness || self.role == Role::Test) {
            return;
        }
        if self.keys.is_workspace_def(def_id) {
            return;
        }
        if clock::is_tokio_start_paused_true(self.tcx, def_id, args) {
            self.paused_holders.push(self.context.holder.clone());
            return;
        }
        if clock::is_measurement(self.tcx, def_id, args) {
            if clock::in_assertion(self.tcx, hir_id) {
                self.measured.insert(self.context.holder.clone());
            } else if let Some(binding) = clock::measured_binding(self.tcx, hir_id) {
                self.measured_locals.insert(binding);
            }
            return;
        }
        if self.written_by_another_package(span) {
            return;
        }
        let Some((call, kind)) = clock::keeping_time(self.tcx, def_id) else {
            return;
        };
        if clock::waits_zero(args) {
            return;
        }
        let Some((file, line)) = self.position(span) else {
            return;
        };
        self.timed.push(Timed {
            call,
            clock: kind,
            file,
            line,
            module: self.context.module.clone(),
            holder: self.context.holder.clone(),
            in_test: self.context.test,
        });
    }

    fn resolve_qpath(&self, qpath: &QPath<'tcx>, hir_id: hir::HirId) -> Res {
        if let Some(typeck) = self.current_typeck
            && typeck.hir_owner == hir_id.owner
        {
            typeck.qpath_res(qpath, hir_id)
        } else if let QPath::Resolved(_, path) = qpath {
            path.res
        } else {
            Res::Err
        }
    }

    fn walk_qpath_args(&mut self, qpath: &'tcx QPath<'tcx>) {
        match qpath {
            QPath::Resolved(self_ty, path) => {
                if let Some(ty) = self_ty {
                    self.visit_ty_unambig(ty);
                }
                for seg in path.segments {
                    if let Some(args) = seg.args {
                        self.visit_generic_args(args);
                    }
                }
            }
            QPath::TypeRelative(ty, seg) => {
                self.visit_ty_unambig(ty);
                if let Some(args) = seg.args {
                    self.visit_generic_args(args);
                }
            }
        }
    }

    fn visit_generic_args(&mut self, args: &'tcx hir::GenericArgs<'tcx>) {
        for arg in args.args {
            match arg {
                GenericArg::Type(ty) => self.visit_ty(ty),
                GenericArg::Const(c) => {
                    if let hir::ConstArgKind::Anon(anon) = c.kind {
                        self.visit_fn_body(anon.def_id, anon.body);
                    }
                }
                GenericArg::Lifetime(_) | GenericArg::Infer(_) => {}
            }
        }
        for constraint in args.constraints {
            match constraint.kind {
                hir::AssocItemConstraintKind::Equality { term } => match term {
                    hir::Term::Ty(ty) => self.visit_ty_unambig(ty),
                    hir::Term::Const(c) => {
                        if let hir::ConstArgKind::Anon(anon) = c.kind {
                            self.visit_fn_body(anon.def_id, anon.body);
                        }
                    }
                },
                hir::AssocItemConstraintKind::Bound { bounds } => {
                    for bound in bounds {
                        intravisit::walk_param_bound(self, bound);
                    }
                }
            }
        }
    }

    fn resolve_struct_field(&self, parent_res: Res, hir_id: hir::HirId) -> Option<DefId> {
        let typeck = self.current_typeck.filter(|t| t.hir_owner == hir_id.owner)?;
        let field_idx = typeck.field_index(hir_id);
        let Res::Def(kind, def_id) = parent_res else {
            return None;
        };
        let adt_def = match kind {
            DefKind::Struct | DefKind::Union => self.tcx.adt_def(def_id),
            DefKind::Variant => {
                let enum_did = self.tcx.parent(def_id);
                let adt_def = self.tcx.adt_def(enum_did);
                let variant = adt_def.variants().iter().find(|v| v.def_id == def_id)?;
                return variant.fields.get(field_idx).map(|f| f.did);
            }
            DefKind::TyAlias => {
                let ty = types::peel_refs(
                    self.tcx
                        .type_of(def_id)
                        .instantiate_identity()
                        .skip_normalization(),
                );
                match ty.kind() {
                    ty::Adt(adt, _) => adt,
                    _ => return None,
                }
            }
            _ => return None,
        };
        if adt_def.is_enum() {
            return None;
        }
        adt_def.non_enum_variant().fields.get(field_idx).map(|f| f.did)
    }

    fn visit_call_expr(
        &mut self,
        expr: &'tcx Expr<'tcx>,
        callee: &'tcx Expr<'tcx>,
        args: &'tcx [Expr<'tcx>],
    ) {
        let mut is_offload = false;
        if let ExprKind::Path(ref qpath) = callee.kind {
            let res = self.resolve_qpath(qpath, callee.hir_id);
            if let Res::Def(DefKind::Fn | DefKind::AssocFn, def_id) = res {
                self.maybe_record_clock(callee.span, expr.hir_id, def_id, args);
                self.maybe_record_blocking(callee.span, def_id, None);
                is_offload = blocking::is_blocking_offload(self.tcx, def_id);
            }
            let res_access = Some(access::result(self.tcx, self.current_typeck, expr.hir_id));
            self.record_res(callee.span, res, WireAccess::Work, res_access);
            self.walk_qpath_args(qpath);
        } else {
            self.visit_expr(callee);
        }
        let prev_offload = self.context.in_offload;
        if is_offload {
            self.context.in_offload = true;
        }
        for arg in args {
            self.visit_expr(arg);
        }
        self.context.in_offload = prev_offload;
    }

    fn visit_method_call_expr(
        &mut self,
        expr: &'tcx Expr<'tcx>,
        segment: &'tcx hir::PathSegment<'tcx>,
        receiver: &'tcx Expr<'tcx>,
        args: &'tcx [Expr<'tcx>],
        span: Span,
    ) {
        let mut is_offload = false;
        if let Some(typeck) = self.current_typeck.filter(|t| t.hir_owner == expr.hir_id.owner)
            && let Some(def_id) = typeck.type_dependent_def_id(expr.hir_id)
        {
            self.maybe_record_clock(span, expr.hir_id, def_id, args);
            self.maybe_record_blocking(span, def_id, Some(typeck.expr_ty_adjusted(receiver)));
            is_offload = blocking::is_blocking_offload(self.tcx, def_id);
            let mode = access::method_call(
                self.tcx,
                Some(def_id),
                segment.ident.as_str(),
                args.len(),
            );
            let res_access = Some(access::result(self.tcx, self.current_typeck, expr.hir_id));
            self.record_def_ref(span, def_id, mode, res_access);
        }
        if let Some(gargs) = segment.args {
            self.visit_generic_args(gargs);
        }
        self.visit_expr(receiver);
        let prev_offload = self.context.in_offload;
        if is_offload {
            self.context.in_offload = true;
        }
        for arg in args {
            self.visit_expr(arg);
        }
        self.context.in_offload = prev_offload;
    }

    fn settle_clocks(&mut self, out: &mut Vec<RawClock>) {
        let mut paused: HashSet<CanonicalKey> = HashSet::new();
        // A pause outside any item covers only clocks outside any item, not the whole crate.
        let mut paused_loose = false;
        let fakes = self
            .timed
            .iter()
            .filter(|t| t.clock == Clock::Fake)
            .map(|t| t.holder.clone())
            .chain(self.paused_holders.drain(..));
        for fake in fakes {
            match fake {
                Some(holder) => {
                    paused.insert(holder);
                }
                None => paused_loose = true,
            }
        }
        // A test that calls a helper which pauses the clock runs paused too.
        for _ in 0..3 {
            let callers: Vec<CanonicalKey> = self
                .references
                .iter()
                .filter(|r| paused.contains(&r.item))
                .filter_map(|r| r.holder.clone())
                .filter(|holder| !paused.contains(holder))
                .collect();
            if callers.is_empty() {
                break;
            }
            paused.extend(callers);
        }

        for timed in std::mem::take(&mut self.timed) {
            // Pausing fakes Tokio's clock only: `std::thread::sleep` still waits.
            let on_paused_clock = timed.call.starts_with("tokio::time::")
                && match &timed.holder {
                    Some(holder) => paused.iter().any(|fake| self.is_inside(holder, fake)),
                    None => paused_loose,
                };
            // Sleeping synchronizes on real time; a timestamp only matters when a test
            // asserts on a measurement (`assert!(start.elapsed() < ..)`).
            let flaky = match timed.clock {
                Clock::Sleep => true,
                Clock::Now => self.measured.contains(&timed.holder),
                Clock::Fake => false,
            };
            if flaky && !on_paused_clock {
                out.push(RawClock {
                    file: timed.file,
                    line: timed.line,
                    module: timed.module,
                    holder: timed.holder,
                    call: timed.call.to_owned(),
                    in_test: timed.in_test,
                });
            }
        }
    }

    fn is_inside(&self, item: &CanonicalKey, outer: &CanonicalKey) -> bool {
        let mut current = Some(item);
        for _ in 0..16 {
            let Some(key) = current else {
                break;
            };
            if key == outer {
                return true;
            }
            current = self.item_parents.get(key).and_then(|p| p.as_ref());
        }
        false
    }
}

impl<'tcx> Visitor<'tcx> for CrateWalker<'_, 'tcx> {
    fn visit_nested_item(&mut self, id: hir::ItemId) {
        let item = self.tcx.hir_item(id);
        self.visit_item(item);
    }

    fn visit_item(&mut self, item: &'tcx hir::Item<'tcx>) {
        if !self.synthetic_items.contains(&item.owner_id.def_id) {
            let prev_typeck = self.current_typeck;
            self.current_typeck = None;
            match &item.kind {
                HirItemKind::Fn {
                    sig,
                    body: body_id,
                    generics,
                    ..
                } => {
                    let prev_async = self.context.in_async;
                    let prev_offload = self.context.in_offload;
                    self.context.in_async = sig.header.is_async();
                    self.context.in_offload = false;
                    intravisit::walk_generics(self, generics);
                    intravisit::walk_fn_decl(self, sig.decl);
                    self.visit_fn_body(item.owner_id.def_id, *body_id);
                    self.context.in_async = prev_async;
                    self.context.in_offload = prev_offload;
                }
                HirItemKind::Const(_, generics, ty, rhs) => {
                    intravisit::walk_generics(self, generics);
                    self.visit_ty_unambig(ty);
                    self.visit_const_rhs(item.owner_id.def_id, *rhs);
                }
                HirItemKind::Static(_, _, ty, body_id) => {
                    self.visit_ty_unambig(ty);
                    self.visit_fn_body(item.owner_id.def_id, *body_id);
                }
                HirItemKind::Impl(imp) => {
                    let is_trait_impl = imp.of_trait.is_some();
                    intravisit::walk_generics(self, imp.generics);
                    if let Some(of_trait) = imp.of_trait {
                        self.visit_trait_ref(&of_trait.trait_ref);
                    }
                    self.visit_ty_unambig(imp.self_ty);
                    for ii_ref in imp.items {
                        let ii = self.tcx.hir_impl_item(*ii_ref);
                        self.visit_assoc_impl_item(ii, is_trait_impl);
                    }
                }
                _ => {}
            }
            self.current_typeck = prev_typeck;
        }
    }

    fn visit_ty(&mut self, ty: &'tcx hir::Ty<'tcx, hir::AmbigArg>) {
        if let TyKind::Path(ref qpath) = ty.kind {
            let res = self.resolve_qpath(qpath, ty.hir_id);
            self.record_res(ty.span, res, WireAccess::CopyOrRead, None);
            self.walk_qpath_args(qpath);
            return;
        }
        intravisit::walk_ty(self, ty);
    }

    fn visit_trait_ref(&mut self, trait_ref: &'tcx TraitRef<'tcx>) {
        self.record_res(trait_ref.path.span, trait_ref.path.res, WireAccess::CopyOrRead, None);
        for seg in trait_ref.path.segments {
            if let Some(args) = seg.args {
                self.visit_generic_args(args);
            }
        }
    }

    fn visit_pat(&mut self, pat: &'tcx Pat<'tcx>) {
        match &pat.kind {
            PatKind::Expr(pat_expr) => {
                if let PatExprKind::Path(ref qpath) = pat_expr.kind {
                    let res = self.resolve_qpath(qpath, pat_expr.hir_id);
                    self.record_res(pat_expr.span, res, WireAccess::CopyOrRead, None);
                    self.walk_qpath_args(qpath);
                    return;
                }
            }
            PatKind::TupleStruct(qpath, subpats, _) => {
                let res = self.resolve_qpath(qpath, pat.hir_id);
                self.record_res(pat.span, res, WireAccess::CopyOrRead, None);
                self.walk_qpath_args(qpath);
                for sub in *subpats {
                    self.visit_pat(sub);
                }
                return;
            }
            PatKind::Struct(qpath, fields, _) => {
                let res = self.resolve_qpath(qpath, pat.hir_id);
                self.record_res(pat.span, res, WireAccess::CopyOrRead, None);
                self.walk_qpath_args(qpath);
                for field in *fields {
                    if let Some(field_did) = self.resolve_struct_field(res, field.hir_id) {
                        let mode = access::pattern_field(field.pat);
                        self.record_def_ref(field.ident.span, field_did, mode, None);
                    }
                    self.visit_pat(field.pat);
                }
                return;
            }
            _ => {}
        }
        intravisit::walk_pat(self, pat);
    }

    fn visit_stmt(&mut self, stmt: &'tcx hir::Stmt<'tcx>) {
        if !self.context.test
            && !self.context.in_drop
            && !self.context.in_saturating
            && !self.written_by_another_package(stmt.span)
            && let Some(typeck) = self.current_typeck.filter(|t| t.hir_owner == stmt.hir_id.owner)
            && let Some(kind) = errors::check_stmt(self.tcx, typeck, stmt)
        {
            self.record_swallowed(stmt.span, kind);
        }
        intravisit::walk_stmt(self, stmt);
    }

    fn visit_expr(&mut self, expr: &'tcx Expr<'tcx>) {
        // Intercept `?` and `.await` desugarings so we don't emit synthetic Branch/IntoFuture calls.
        if let ExprKind::Match(scrutinee, _, MatchSource::TryDesugar(_) | MatchSource::AwaitDesugar) =
            expr.kind
        {
            if let ExprKind::Call(_, [inner]) = scrutinee.kind {
                self.visit_expr(inner);
            } else {
                self.visit_expr(scrutinee);
            }
            return;
        }

        if !self.context.test
            && !self.context.in_drop
            && !self.context.in_saturating
            && !self.written_by_another_package(expr.span)
            && let Some(typeck) = self.current_typeck.filter(|t| t.hir_owner == expr.hir_id.owner)
            && let Some(kind) = errors::check_expr(self.tcx, typeck, expr)
        {
            self.record_swallowed(expr.span, kind);
        }

        match &expr.kind {
            ExprKind::Closure(closure) => {
                if blocking::is_async_closure(closure.kind) {
                    let prev_async = self.context.in_async;
                    let prev_offload = self.context.in_offload;
                    self.context.in_async = true;
                    self.context.in_offload = false;
                    intravisit::walk_expr(self, expr);
                    self.context.in_async = prev_async;
                    self.context.in_offload = prev_offload;
                    return;
                }
            }
            ExprKind::Call(callee, args) => {
                self.visit_call_expr(expr, callee, args);
                return;
            }
            ExprKind::MethodCall(segment, receiver, args, span) => {
                self.visit_method_call_expr(expr, segment, receiver, args, *span);
                return;
            }
            ExprKind::Path(qpath) => {
                if let QPath::Resolved(None, path) = qpath
                    && let Res::Local(binding) = path.res
                    && self.measured_locals.contains(&binding)
                    && clock::in_assertion(self.tcx, expr.hir_id)
                {
                    self.measured.insert(self.context.holder.clone());
                }
                let res = self.resolve_qpath(qpath, expr.hir_id);
                self.record_res(expr.span, res, WireAccess::CopyOrRead, None);
                self.walk_qpath_args(qpath);
                return;
            }
            ExprKind::Field(base, ident) => {
                if let Some(typeck) = self.current_typeck.filter(|t| t.hir_owner == expr.hir_id.owner) {
                    let base_ty = types::peel_refs(typeck.expr_ty_adjusted(base));
                    if let ty::Adt(adt_def, _) = base_ty.kind()
                        && !adt_def.is_enum()
                    {
                        let idx = typeck.field_index(expr.hir_id);
                        if let Some(field) = adt_def.non_enum_variant().fields.get(idx) {
                            let mode = access::place(self.tcx, self.current_typeck, expr.hir_id)
                                .unwrap_or(WireAccess::CopyOrRead);
                            self.record_def_ref(ident.span, field.did, mode, None);
                        }
                    }
                }
                self.visit_expr(base);
                return;
            }
            ExprKind::Struct(qpath, fields, tail) => {
                let res = self.resolve_qpath(qpath, expr.hir_id);
                self.record_res(expr.span, res, WireAccess::CopyOrRead, None);
                self.walk_qpath_args(qpath);
                for field in *fields {
                    if let Some(field_did) = self.resolve_struct_field(res, field.hir_id) {
                        self.record_def_ref(field.ident.span, field_did, WireAccess::CopyOrRead, None);
                    }
                    self.visit_expr(field.expr);
                }
                if let hir::StructTailExpr::Base(base) = tail {
                    self.visit_expr(base);
                }
                return;
            }
            _ => {}
        }
        intravisit::walk_expr(self, expr);
    }

    fn visit_nested_body(&mut self, id: BodyId) {
        let owner = self.tcx.hir_body_owner_def_id(id);
        let prev = self.current_typeck;
        if self.tcx.has_typeck_results(owner) {
            self.current_typeck = Some(self.tcx.typeck(owner));
        }
        let body = self.tcx.hir_body(id);
        intravisit::walk_body(self, body);
        self.current_typeck = prev;
    }
}

fn span_file_path(
    source_map: &rustc_span::source_map::SourceMap,
    span: Span,
) -> Option<std::path::PathBuf> {
    let file = source_map.lookup_source_file(span.lo());
    file_name_to_path(&file.name)
}
