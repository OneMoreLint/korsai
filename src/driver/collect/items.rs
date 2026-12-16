//! Facts about the definitions of a crate: items, fields, variants, associated items, traits
//! and trait impls.

use std::collections::BTreeSet;

use rustc_abi::ExternAbi;
use rustc_attr_ir::{Attribute, AttributeKind};
use rustc_hir::def::{DefKind, Res};
use rustc_hir::def_id::{DefId, LocalDefId};
use rustc_hir::{
    self as hir, Impl, ImplItemKind, ItemKind, PathSegment, TraitItemKind, UseKind, UseTree,
    VariantData,
};
use rustc_middle::ty::{self, GenericArgKind, TyCtxt};
use rustc_span::{ExpnKind, Ident, MacroKind, Span, Symbol, kw};

use korsai::wire::{
    CanonicalKey, CrateFacts, RawCrateAllow, RawImportPath, RawItem, RawReexport, RawTraitImpl,
    RawTraitInfo, ReexportKind, WireFieldFacts, WireItemKind, WirePoint, WireVis,
};

use crate::blocking;
use crate::errors;
use crate::keys::KeyBuilder;
use crate::types;
use crate::walk::scan::{self, CrateScan};
use crate::walk::sites::Sites;
use crate::walk::{Collector, Cx};

pub struct Definitions<'a> {
    scan: &'a CrateScan,
    test_target: bool,
    items: Vec<RawItem>,
    traits: Vec<RawTraitInfo>,
    trait_impls: Vec<RawTraitImpl>,
    reexports: Vec<RawReexport>,
    import_paths: Vec<RawImportPath>,
}

impl<'a> Definitions<'a> {
    pub fn new(scan: &'a CrateScan, test_target: bool) -> Definitions<'a> {
        Definitions {
            scan,
            test_target,
            items: Vec::new(),
            traits: Vec::new(),
            trait_impls: Vec::new(),
            reexports: Vec::new(),
            import_paths: Vec::new(),
        }
    }
}

impl<'tcx> Collector<'tcx> for Definitions<'_> {
    fn top_item(&mut self, cx: &mut Cx<'_, 'tcx>, item: &'tcx hir::Item<'tcx>, generated: bool) {
        // Derived impls count for single-impl-trait too.
        if let ItemKind::Impl(imp) = &item.kind
            && imp.of_trait.is_some()
        {
            self.trait_impl(cx, item.owner_id.def_id);
        }
        if let ItemKind::Use(tree) = &item.kind
            && !generated
        {
            self.use_tree(cx, item.owner_id.def_id, tree, &[]);
        }
        if !generated {
            let mut item_cx = ItemCx {
                tcx: cx.tcx,
                keys: cx.keys,
                sites: cx.sites,
                scan: self.scan,
                out: self,
            };
            item_cx.item(item);
        }
    }

    fn finish(self: Box<Self>, facts: &mut CrateFacts) {
        facts.items = self.items;
        facts.traits = self.traits;
        facts.trait_impls = self.trait_impls;
        facts.reexports = self.reexports;
        facts.reexports.sort();
        facts.reexports.dedup();
        facts.import_paths = self.import_paths;
        facts.import_paths.sort();
        facts.import_paths.dedup();
    }
}

impl Definitions<'_> {
    fn trait_impl(&mut self, cx: &Cx<'_, '_>, impl_did: LocalDefId) {
        let impl_did = impl_did.to_def_id();
        let Some(trait_ref) = cx.tcx.impl_opt_trait_ref(impl_did) else {
            return;
        };
        let trait_did = trait_ref.instantiate_identity().skip_normalization().def_id;
        let (Some(trait_key), Some(impl_key)) = (
            cx.keys.key_for_def(trait_did),
            cx.keys.key_for_def(impl_did),
        ) else {
            return;
        };
        let self_ty = self_type(cx.tcx, impl_did);
        self.trait_impls.push(RawTraitImpl {
            impl_key,
            trait_key,
            self_in_trait_crate: matches!(self_ty.kind(), ty::Adt(adt, _) if adt.did().krate == trait_did.krate),
            is_blanket: self_ty.walk().any(|arg| {
                matches!(arg.kind(), GenericArgKind::Type(ty) if matches!(ty.kind(), ty::Param(_)))
            }),
            test: self.test_target,
            self_key: match self_ty.kind() {
                ty::Adt(adt, _) if cx.keys.is_workspace_def(adt.did()) => {
                    cx.keys.key_for_def(adt.did())
                }
                _ => None,
            },
        });
    }

    /// Records a `pub` name for another package's definition, and each import through the
    /// crate of a workspace package. `outer` holds the segments of the enclosing `{..}` lists.
    fn use_tree<'tcx>(
        &mut self,
        cx: &Cx<'_, 'tcx>,
        def_id: LocalDefId,
        tree: &'tcx UseTree<'tcx>,
        outer: &[&'tcx PathSegment<'tcx>],
    ) {
        let mut segments = outer.to_vec();
        segments.extend(tree.prefix.segments.iter());
        let (res, name) = match tree.kind {
            UseKind::Nested { items } => {
                for (inner, _, inner_did) in items {
                    self.use_tree(cx, *inner_did, inner, &segments);
                }
                return;
            }
            UseKind::Single(ident) => (
                tree.prefix.res.type_ns.or(tree.prefix.res.value_ns),
                Some(ident),
            ),
            UseKind::Glob => (tree.prefix.res.type_ns, None),
        };
        let Some(Res::Def(def_kind, target_did)) = res else {
            return;
        };
        let target = match (name, def_kind) {
            (Some(_), DefKind::Mod) | (None, _) => None,
            (Some(_), _) => match cx.keys.key_for_def(target_did) {
                Some(key) => Some(key),
                None => return,
            },
        };
        let span = name.map_or(tree.prefix.span, |ident| ident.span);
        let (file, line, column) = cx.sites.definition(span);
        if let Some(target) = &target {
            self.import_path(cx, def_id, target, &segments, (file.clone(), line, column));
        }
        let Some(current) = cx.keys.package_for_def(def_id.to_def_id()) else {
            return;
        };
        let Some(target_package) = cx.keys.package_for_def(target_did) else {
            return;
        };
        if target_package == current
            || !cx.tcx.visibility(def_id).is_public()
            || is_macro_support(cx.tcx, def_id, name.map(|ident| ident.name))
            || name.is_some_and(|ident| {
                has_cfg_sibling(
                    cx.tcx,
                    def_id,
                    span,
                    line,
                    ReexportKind::Use,
                    ident.as_str(),
                )
            })
        {
            return;
        }
        let alias = match (name, &target) {
            (Some(ident), Some(target)) => Some(alias_key(cx, def_id, current, target, ident)),
            _ => None,
        };
        self.reexports.push(RawReexport {
            module: cx.keys.module_path(def_id.to_def_id()),
            kind: if target.is_some() {
                ReexportKind::Use
            } else {
                ReexportKind::Glob
            },
            alias,
            target,
            target_package: target_package.to_owned(),
            file,
            line,
            column,
        });
    }

    fn import_path(
        &mut self,
        cx: &Cx<'_, '_>,
        def_id: LocalDefId,
        target: &CanonicalKey,
        segments: &[&PathSegment<'_>],
        (file, line, column): (Option<String>, u32, u32),
    ) {
        let mut written = segments
            .iter()
            .filter(|segment| segment.ident.name != kw::PathRoot)
            .peekable();
        let Some(first) = written.peek() else {
            return;
        };
        let Res::Def(DefKind::Mod, crate_did) = first.res else {
            return;
        };
        if crate_did.is_local() || !crate_did.is_crate_root() {
            return;
        }
        let Some(via) = cx.keys.package_for_def(crate_did) else {
            return;
        };
        self.import_paths.push(RawImportPath {
            module: cx.keys.module_path(def_id.to_def_id()),
            target: target.clone(),
            via: via.to_owned(),
            written: written
                .map(|segment| segment.ident.as_str().to_owned())
                .collect(),
            file,
            line,
            column,
        });
    }
}

fn alias_key(
    cx: &Cx<'_, '_>,
    def_id: LocalDefId,
    package: &str,
    target: &CanonicalKey,
    ident: Ident,
) -> CanonicalKey {
    CanonicalKey {
        package: package.to_owned(),
        module: cx.keys.module_path(def_id.to_def_id()),
        kind: target.kind,
        name: ident.as_str().to_owned(),
    }
}

/// Everything recording the facts of one top-level item needs.
struct ItemCx<'c, 'a, 'tcx> {
    tcx: TyCtxt<'tcx>,
    keys: &'c KeyBuilder<'c, 'tcx>,
    sites: &'c Sites<'tcx>,
    scan: &'a CrateScan,
    out: &'c mut Definitions<'a>,
}

/// Where and how a definition is written.
#[derive(Clone)]
struct Written {
    owner: Vec<String>,
    /// The span that locates the definition: its name, or the impl header.
    name: Span,
    exported: bool,
    from_macro: bool,
}

impl<'tcx> ItemCx<'_, '_, 'tcx> {
    fn item(&mut self, item: &'tcx hir::Item<'tcx>) {
        let local_did = item.owner_id.def_id;
        let def_id = local_did.to_def_id();
        let written = Written {
            owner: self.keys.module_path(def_id),
            name: item.kind.ident().map_or(item.span, |ident| ident.span),
            exported: self.tcx.effective_visibilities(()).is_reachable(local_did),
            from_macro: is_non_include_macro(item.span),
        };
        if let ItemKind::Impl(imp) = &item.kind {
            self.impl_items(local_did, imp, &written.owner);
            return;
        }
        let Some(key) = self.keys.key_for_def(def_id) else {
            return;
        };
        match &item.kind {
            ItemKind::Struct(_, generics, fields) | ItemKind::Union(_, generics, fields) => {
                self.push_adt(local_did, &key, &written, item.span, Some(generics));
                self.fields(fields, &written.owner, &key);
            }
            ItemKind::Enum(_, generics, enum_def) => {
                self.push_adt(local_did, &key, &written, item.span, Some(generics));
                for variant in enum_def.variants {
                    if let Some(variant_key) = self.keys.key_for_def(variant.def_id.to_def_id()) {
                        let at = Written {
                            name: variant.ident.span,
                            ..written.clone()
                        };
                        let raw =
                            self.raw(variant.def_id, variant_key.clone(), Some(key.clone()), &at);
                        self.out.items.push(raw);
                        self.fields(&variant.data, &written.owner, &variant_key);
                    }
                }
            }
            ItemKind::Trait {
                generics,
                bounds,
                items,
                ..
            } => {
                self.trait_items(local_did, &key, &written, generics, bounds, items);
            }
            ItemKind::TyAlias(..) => {
                self.alias_reexport(local_did, &key, &written);
                let mut raw = self.raw(local_did, key, None, &written);
                self.set_dead_code(&mut raw, local_did);
                self.out.items.push(raw);
            }
            ItemKind::Const(_, _, ty, _) | ItemKind::Static(_, _, ty, _) => {
                let ffi = errors::is_entry_or_ffi(self.tcx, local_did, &key.name, item.span);
                let mut raw = self.raw(local_did, key, None, &written);
                if written.exported {
                    let item_ty = self
                        .tcx
                        .type_of(local_did)
                        .instantiate_identity()
                        .skip_normalization();
                    raw.sig_types = self.keys.ty_item_sig_types(item_ty, ty);
                }
                self.set_dead_code(&mut raw, local_did);
                raw.is_entry_or_ffi = ffi;
                self.out.items.push(raw);
            }
            ItemKind::Fn { sig, body, .. } => self.function(item, key, &written, sig, *body),
            _ => {}
        }
    }

    fn alias_reexport(&mut self, local_did: LocalDefId, key: &CanonicalKey, written: &Written) {
        let ty = self
            .tcx
            .type_of(local_did)
            .instantiate_identity()
            .skip_normalization();
        let ty::Adt(adt, args) = ty.kind() else {
            return;
        };
        if !args.is_empty() {
            return;
        }
        let Some(target_package) = self.keys.package_for_def(adt.did()) else {
            return;
        };
        if target_package == key.package
            || !self.tcx.visibility(local_did).is_public()
            || is_macro_support(self.tcx, local_did, Some(Symbol::intern(&key.name)))
        {
            return;
        }
        let (file, line, column) = self.sites.definition(written.name);
        if has_cfg_sibling(
            self.tcx,
            local_did,
            written.name,
            line,
            ReexportKind::TypeAlias,
            &key.name,
        ) {
            return;
        }
        self.out.reexports.push(RawReexport {
            module: written.owner.clone(),
            alias: Some(key.clone()),
            target: self.keys.key_for_def(adt.did()),
            target_package: target_package.to_owned(),
            kind: ReexportKind::TypeAlias,
            file,
            line,
            column,
        });
    }

    fn push_adt(
        &mut self,
        local_did: LocalDefId,
        key: &CanonicalKey,
        written: &Written,
        span: Span,
        generics: Option<&'tcx hir::Generics<'tcx>>,
    ) {
        let mut raw = self.raw(local_did, key.clone(), None, written);
        if written.exported {
            raw.sig_types = self.keys.hir_bounds_sig_types(generics, &[], None);
        }
        self.set_dead_code(&mut raw, local_did);
        raw.is_entry_or_ffi = errors::is_entry_or_ffi(self.tcx, local_did, &key.name, span)
            || self
                .scan
                .is_uniffi_export(&["INTERFACE", "RECORD", "ENUM", "ERROR"], &key.name);
        raw.is_cli_dto = self.scan.cli_dto_types.contains(&local_did.to_def_id());
        self.out.items.push(raw);
    }

    fn trait_items(
        &mut self,
        local_did: LocalDefId,
        key: &CanonicalKey,
        written: &Written,
        generics: &'tcx hir::Generics<'tcx>,
        bounds: &'tcx [hir::GenericBound<'tcx>],
        items: &[hir::TraitItemId],
    ) {
        let (file, line, column) = self.sites.definition(written.name);
        self.out.traits.push(RawTraitInfo {
            key: key.clone(),
            file,
            line,
            column,
            exported: written.exported,
            has_members: !items.is_empty(),
            is_supertrait: self.scan.supertraits.contains(key),
        });
        let mut raw = self.raw(local_did, key.clone(), None, written);
        if written.exported {
            raw.sig_types = self.keys.hir_bounds_sig_types(Some(generics), bounds, None);
        }
        self.set_dead_code(&mut raw, local_did);
        self.out.items.push(raw);
        for &trait_item in items {
            let trait_item = self.tcx.hir_trait_item(trait_item);
            if let Some(item_key) = self.keys.key_for_def(trait_item.owner_id.to_def_id()) {
                let at = Written {
                    name: trait_item.ident.span,
                    ..written.clone()
                };
                let mut raw =
                    self.raw(trait_item.owner_id.def_id, item_key, Some(key.clone()), &at);
                raw.takes_self = matches!(&trait_item.kind, TraitItemKind::Fn(sig, _) if sig.decl.implicit_self().has_implicit_self());
                if written.exported {
                    raw.sig_types = match &trait_item.kind {
                        TraitItemKind::Fn(..) => self.keys.fn_sig_types(trait_item.owner_id.def_id),
                        TraitItemKind::Const(ty, _) => {
                            let item_ty = self
                                .tcx
                                .type_of(trait_item.owner_id.def_id)
                                .instantiate_identity()
                                .skip_normalization();
                            self.keys.ty_item_sig_types(item_ty, ty)
                        }
                        TraitItemKind::Type(item_bounds, default_ty) => {
                            self.keys.hir_bounds_sig_types(
                                Some(trait_item.generics),
                                item_bounds,
                                *default_ty,
                            )
                        }
                    };
                }
                self.out.items.push(raw);
            }
        }
    }

    fn function(
        &mut self,
        item: &hir::Item<'tcx>,
        key: CanonicalKey,
        written: &Written,
        sig: &hir::FnSig<'tcx>,
        body: hir::BodyId,
    ) {
        let local_did = item.owner_id.def_id;
        let own_test = scan::is_test_fn(self.tcx, self.scan, local_did);
        let is_async = sig.header.is_async();
        let is_extern = !matches!(sig.header.abi, ExternAbi::Rust);
        let ffi = is_extern
            || errors::is_entry_or_ffi(self.tcx, local_did, &key.name, item.span)
            || is_wasm_bindgen_export(&self.scan.wasm_exports, &key.name)
            || self.scan.is_uniffi_export(&["FUNC"], &key.name);
        let mut raw = self.raw(local_did, key, None, written);
        raw.takes_self = sig.decl.implicit_self().has_implicit_self();
        raw.own_test = own_test;
        self.set_dead_code(&mut raw, local_did);
        raw.is_entry_or_ffi = ffi;
        raw.is_async = is_async;
        raw.async_like =
            !is_async && blocking::is_async_like(self.tcx, local_did, self.tcx.hir_body(body));
        raw.stringly_error = !own_test
            && self.tcx.visibility(local_did).is_public()
            && !ffi
            && errors::is_stringly_error_fn(self.tcx, local_did, is_async);
        self.out.items.push(raw);
    }

    fn fields(&mut self, fields: &VariantData<'tcx>, owner: &[String], parent: &CanonicalKey) {
        for field in fields.fields() {
            let field_did = field.def_id.to_def_id();
            let Some(key) = self.keys.key_for_def(field_did) else {
                continue;
            };
            let ty = self
                .tcx
                .type_of(field_did)
                .instantiate_identity()
                .skip_normalization();
            let written = Written {
                owner: owner.to_vec(),
                name: if field.is_positional() {
                    field.ty.span
                } else {
                    field.ident.span
                },
                exported: self
                    .tcx
                    .effective_visibilities(())
                    .is_reachable(field.def_id),
                from_macro: is_non_include_macro(field.span),
            };
            let mut raw = self.raw(field.def_id, key, Some(parent.clone()), &written);
            if written.exported {
                raw.sig_types = self.keys.ty_item_sig_types(ty, field.ty);
            }
            raw.field = Some(WireFieldFacts {
                shape: types::shape(self.tcx, ty),
                may_escape: !field.vis_span.is_empty(),
            });
            self.out.items.push(raw);
        }
    }

    fn impl_items(&mut self, impl_local_did: LocalDefId, imp: &Impl<'tcx>, owner: &[String]) {
        let impl_did = impl_local_did.to_def_id();
        let Some(impl_key) = self.keys.key_for_def(impl_did) else {
            return;
        };
        let local_target = self.keys.local_impl_target(impl_did);
        let impl_span = self.tcx.def_span(impl_did);
        let impl_from_macro = is_non_include_macro(impl_span);
        let trait_impl = imp.of_trait.is_some();
        let header = Written {
            owner: owner.to_vec(),
            name: impl_span,
            exported: true,
            from_macro: impl_from_macro,
        };
        let mut raw = self.raw(
            impl_local_did,
            impl_key.clone(),
            local_target.clone(),
            &header,
        );
        raw.trait_impl = trait_impl;
        self.out.items.push(raw);
        let parent = local_target.unwrap_or(impl_key);
        let parent_exported = !trait_impl && impl_target_is_exported(self.tcx, impl_did);
        let self_ty = self
            .tcx
            .type_of(impl_did)
            .instantiate_identity()
            .skip_normalization();
        let object = match self_ty.kind() {
            ty::Adt(adt, _) if !trait_impl => Some(self.tcx.item_name(adt.did())),
            _ => None,
        };
        let object = object.as_ref().map(Symbol::as_str);

        for &impl_item in imp.items {
            let impl_item = self.tcx.hir_impl_item(impl_item);
            let local_did = impl_item.owner_id.def_id;
            let Some(key) = self.keys.key_for_def(local_did.to_def_id()) else {
                continue;
            };
            let public = !trait_impl && self.tcx.visibility(local_did).is_public();
            let written = Written {
                owner: owner.to_vec(),
                name: impl_item.ident.span,
                exported: self.tcx.effective_visibilities(()).is_reachable(local_did)
                    || (public && parent_exported),
                from_macro: impl_from_macro || is_non_include_macro(impl_item.span),
            };
            let is_extern = matches!(
                &impl_item.kind,
                ImplItemKind::Fn(sig, _) if !matches!(sig.header.abi, ExternAbi::Rust)
            );
            let name = impl_item.ident.as_str();
            let ffi = is_extern
                || errors::is_entry_or_ffi(self.tcx, local_did, name, impl_item.span)
                || is_wasm_bindgen_export(&self.scan.wasm_exports, name)
                || object.is_some_and(|object| {
                    self.scan
                        .is_uniffi_export(&["METHOD", "CONSTRUCTOR"], &format!("{object}_{name}"))
                });
            let mut raw = self.raw(local_did, key, Some(parent.clone()), &written);
            raw.trait_impl = trait_impl;
            self.set_dead_code(&mut raw, local_did);
            raw.is_entry_or_ffi = ffi;
            if let ImplItemKind::Fn(sig, body) = &impl_item.kind {
                let is_async = sig.header.is_async();
                raw.takes_self = sig.decl.implicit_self().has_implicit_self();
                raw.is_async = is_async;
                raw.async_like = !is_async
                    && blocking::is_async_like(self.tcx, local_did, self.tcx.hir_body(*body));
                raw.stringly_error =
                    public && !ffi && errors::is_stringly_error_fn(self.tcx, local_did, is_async);
            }
            self.out.items.push(raw);
        }
    }

    fn raw(
        &self,
        local_did: LocalDefId,
        key: CanonicalKey,
        parent: Option<CanonicalKey>,
        written: &Written,
    ) -> RawItem {
        let (file, line, column) = self.sites.definition(written.name);
        let (visibility, vis_scope) = if key.kind == WireItemKind::Impl {
            (WireVis::Private, None)
        } else {
            visibility(self.tcx, self.keys, local_did)
        };
        RawItem {
            visibility,
            vis_scope,
            cfg_features: cfg_features(self.tcx, local_did),
            pub_at: pub_at(self.tcx, local_did),
            extent: extent(self.tcx, local_did),
            name: key.name.clone(),
            owner: written.owner.clone(),
            kind: key.kind,
            parent,
            file,
            line,
            column,
            trait_impl: false,
            takes_self: false,
            own_test: false,
            exported: written.exported,
            allow_dead_code: false,
            dead_code_justified: false,
            is_entry_or_ffi: false,
            is_async: false,
            async_like: false,
            stringly_error: false,
            from_macro: written.from_macro,
            is_cli_dto: false,
            field: None,
            crate_allow: None,
            sig_types: Vec::new(),
            key,
        }
    }

    /// Records how `dead_code` is suppressed at an item: a bare allow, a justified one, or a
    /// bare crate-root allow (reported once at the attribute).
    fn set_dead_code(&self, raw: &mut RawItem, local_did: LocalDefId) {
        use errors::DeadCodeSuppression::{Bare, CrateRoot, Justified};
        let suppression = errors::dead_code_suppression(self.tcx, local_did);
        raw.allow_dead_code = suppression == Bare;
        raw.dead_code_justified = matches!(suppression, Justified | CrateRoot { .. });
        raw.crate_allow = match suppression {
            CrateRoot { span, lint } => {
                let (file, line, column) = self.sites.definition(span);
                Some(RawCrateAllow {
                    file,
                    line,
                    column,
                    lint: lint.as_str().to_owned(),
                })
            }
            _ => None,
        };
    }
}

/// A name that only macro output writes: `#[doc(hidden)]`, or `__`-prefixed, on the item or on
/// a module around it.
fn is_macro_support(tcx: TyCtxt<'_>, local_did: LocalDefId, name: Option<Symbol>) -> bool {
    let hidden_name = |name: &str| name.starts_with("__");
    name.is_some_and(|name| hidden_name(name.as_str()))
        || std::iter::successors(Some(local_did.to_def_id()), |&did| tcx.opt_parent(did)).any(
            |did| {
                tcx.is_doc_hidden(did)
                    || tcx
                        .opt_item_name(did)
                        .is_some_and(|name| hidden_name(name.as_str()))
            },
        )
}

fn visibility(
    tcx: TyCtxt<'_>,
    keys: &KeyBuilder<'_, '_>,
    local_did: LocalDefId,
) -> (WireVis, Option<Vec<String>>) {
    match tcx.visibility(local_did) {
        ty::Visibility::Public => (WireVis::Public, None),
        ty::Visibility::Restricted(module) => {
            let module = module.to_def_id();
            if module == tcx.parent_module_from_def_id(local_did).to_def_id() {
                (WireVis::Private, None)
            } else if module.is_crate_root() {
                (WireVis::Crate, None)
            } else {
                (WireVis::Restricted, Some(keys.module_path(module)))
            }
        }
    }
}

/// Where the visibility of the definition is written as a bare `pub`, outside a macro.
fn pub_at(tcx: TyCtxt<'_>, local_did: LocalDefId) -> Option<WirePoint> {
    let span = match tcx.hir_node_by_def_id(local_did) {
        hir::Node::Item(item) => item.vis_span,
        hir::Node::ImplItem(item) => match item.impl_kind {
            hir::ImplItemImplKind::Inherent { vis_span } => vis_span,
            hir::ImplItemImplKind::Trait { .. } => return None,
        },
        hir::Node::Field(field) => field.vis_span,
        hir::Node::ForeignItem(item) => item.vis_span,
        _ => return None,
    };
    if span.is_empty() || span.from_expansion() {
        return None;
    }
    let map = tcx.sess.source_map();
    (map.span_to_snippet(span).ok()? == "pub").then(|| point(tcx, span.lo()))
}

/// The code of the definition, its body included, from start to the point after its end;
/// `None` when a macro wrote it.
fn extent(tcx: TyCtxt<'_>, local_did: LocalDefId) -> Option<(WirePoint, WirePoint)> {
    let span = tcx.hir_span_with_body(tcx.local_def_id_to_hir_id(local_did));
    (!span.from_expansion() && !span.is_dummy())
        .then(|| (point(tcx, span.lo()), point(tcx, span.hi())))
}

fn point(tcx: TyCtxt<'_>, at: rustc_span::BytePos) -> WirePoint {
    let loc = tcx.sess.source_map().lookup_char_pos(at);
    WirePoint {
        line: u32::try_from(loc.line).unwrap_or(u32::MAX),
        column: u32::try_from(loc.col.0 + 1).unwrap_or(u32::MAX),
    }
}

/// The features named by the `cfg`s on the definition and on every item and module around it
/// that a build without `cfg(test)` needs on.
fn cfg_features(tcx: TyCtxt<'_>, local_did: LocalDefId) -> Vec<String> {
    let mut features = BTreeSet::new();
    for local in std::iter::successors(Some(local_did), |&local| tcx.opt_local_parent(local)) {
        features.extend(scan::hir_cfg_features(
            tcx,
            tcx.local_def_id_to_hir_id(local),
        ));
    }
    features.into_iter().collect()
}

fn self_type(tcx: TyCtxt<'_>, impl_did: DefId) -> ty::Ty<'_> {
    types::peel_refs(
        tcx.type_of(impl_did)
            .instantiate_identity()
            .skip_normalization(),
    )
}

fn impl_target_is_exported(tcx: TyCtxt<'_>, impl_did: DefId) -> bool {
    match self_type(tcx, impl_did).kind() {
        ty::Adt(adt, _) => adt
            .did()
            .as_local()
            .is_some_and(|local| tcx.effective_visibilities(()).is_reachable(local)),
        _ => false,
    }
}

fn is_non_include_macro(span: Span) -> bool {
    span.from_expansion()
        && !matches!(
            span.ctxt().outer_expn_data().kind,
            ExpnKind::Macro(MacroKind::Bang, name) if name.as_str() == "include"
        )
}

fn is_wasm_bindgen_export(exports: &[String], fn_name: &str) -> bool {
    if exports.is_empty() {
        return false;
    }
    let lowered = fn_name.to_ascii_lowercase();
    let needle = format!("_{lowered}_");
    let suffix = format!("_{lowered}");
    exports
        .iter()
        .any(|export| export.contains(&needle) || export.ends_with(&suffix))
}

/// Whether a `#[cfg(..)]`-gated `pub type` or `pub use` has another `#[cfg(..)]` declaration of
/// the same name at the same lexical scope in the same source file (a feature/platform dispatch
/// pair whose inactive branch rustc stripped before HIR).
fn has_cfg_sibling(
    tcx: TyCtxt<'_>,
    local_did: LocalDefId,
    span: Span,
    active_line: u32,
    kind: ReexportKind,
    name: &str,
) -> bool {
    if span.from_expansion() || active_line == 0 {
        return false;
    }
    let has_cfg = tcx
        .hir_attrs(tcx.local_def_id_to_hir_id(local_did))
        .iter()
        .any(|attr| matches!(attr, Attribute::Parsed(AttributeKind::CfgTrace(entries)) if !entries.is_empty()));
    if !has_cfg {
        return false;
    }
    let sf = tcx.sess.source_map().lookup_source_file(span.lo());
    let Some(src) = sf.src.as_deref() else {
        return false;
    };
    has_cfg_sibling_in_src(src, active_line, kind, name)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Tok<'a> {
    Ident(&'a str),
    Punct(u8),
}

fn skip_block_comment(bytes: &[u8], i: &mut usize, line: &mut u32) {
    *i += 2;
    let mut nest = 1usize;
    while nest > 0 && *i < bytes.len() {
        if bytes.get(*i) == Some(&b'\n') {
            *line += 1;
            *i += 1;
        } else if bytes.get(*i) == Some(&b'/') && bytes.get(*i + 1) == Some(&b'*') {
            nest += 1;
            *i += 2;
        } else if bytes.get(*i) == Some(&b'*') && bytes.get(*i + 1) == Some(&b'/') {
            nest -= 1;
            *i += 2;
        } else {
            *i += 1;
        }
    }
}

fn skip_raw_string(bytes: &[u8], i: &mut usize, line: &mut u32) -> bool {
    let start = *i + 1;
    let mut hashes = 0usize;
    while bytes.get(start + hashes) == Some(&b'#') {
        hashes += 1;
    }
    if bytes.get(start + hashes) != Some(&b'"') {
        return false;
    }
    *i = start + hashes + 1;
    while *i < bytes.len() {
        if bytes.get(*i) == Some(&b'\n') {
            *line += 1;
            *i += 1;
        } else if bytes.get(*i) == Some(&b'"')
            && bytes
                .get(*i + 1..*i + 1 + hashes)
                .is_some_and(|s| s.iter().all(|&c| c == b'#'))
        {
            *i += 1 + hashes;
            break;
        } else {
            *i += 1;
        }
    }
    true
}

fn tokenize_rust(src: &str) -> Vec<(Tok<'_>, u32)> {
    let bytes = src.as_bytes();
    let mut out = Vec::new();
    let mut i = 0;
    let mut line: u32 = 1;
    while let Some(&b) = bytes.get(i) {
        match b {
            b'\n' => {
                line += 1;
                i += 1;
            }
            b' ' | b'\t' | b'\r' => i += 1,
            b'/' if bytes.get(i + 1) == Some(&b'/') => {
                i += 2;
                while bytes.get(i).is_some_and(|&c| c != b'\n') {
                    i += 1;
                }
            }
            b'/' if bytes.get(i + 1) == Some(&b'*') => skip_block_comment(bytes, &mut i, &mut line),
            b'"' => {
                i += 1;
                while let Some(&c) = bytes.get(i) {
                    if c == b'\n' {
                        line += 1;
                    } else if c == b'\\' {
                        i += 2;
                        continue;
                    } else if c == b'"' {
                        i += 1;
                        break;
                    }
                    i += 1;
                }
            }
            b'r' if matches!(bytes.get(i + 1), Some(b'"' | b'#')) => {
                if !skip_raw_string(bytes, &mut i, &mut line) {
                    out.push((Tok::Ident("r"), line));
                    i += 1;
                }
            }
            b'\'' => {
                if bytes.get(i + 1) == Some(&b'\\') {
                    i += 2;
                    while let Some(&c) = bytes.get(i) {
                        i += 1;
                        if c == b'\n' {
                            line += 1;
                            break;
                        }
                        if c == b'\'' {
                            break;
                        }
                    }
                } else if bytes.get(i + 2) == Some(&b'\'') {
                    i += 3;
                } else {
                    i += 1;
                }
            }
            b'a'..=b'z' | b'A'..=b'Z' | b'_' => {
                let start = i;
                i += 1;
                while bytes
                    .get(i)
                    .is_some_and(|c| c.is_ascii_alphanumeric() || *c == b'_')
                {
                    i += 1;
                }
                if let Some(ident) = src.get(start..i) {
                    out.push((Tok::Ident(ident), line));
                }
            }
            _ => {
                out.push((Tok::Punct(b), line));
                i += 1;
            }
        }
    }
    out
}

fn has_cfg_sibling_in_src(src: &str, active_line: u32, kind: ReexportKind, name: &str) -> bool {
    let tokens = tokenize_rust(src);
    let mut depth: usize = 0;
    let mut active_depth: Option<usize> = None;
    let mut cfg_depth: Option<usize> = None;
    let mut candidates: Vec<(usize, u32)> = Vec::new();
    let mut i = 0;

    while let Some(&(tok, line)) = tokens.get(i) {
        if active_depth.is_none() && line >= active_line {
            active_depth = Some(depth);
        }
        match tok {
            Tok::Punct(b'#') if tokens.get(i + 1).map(|t| t.0) == Some(Tok::Punct(b'[')) => {
                let is_cfg = tokens.get(i + 2).map(|t| t.0) == Some(Tok::Ident("cfg"))
                    && tokens.get(i + 3).map(|t| t.0) == Some(Tok::Punct(b'('));
                if is_cfg {
                    cfg_depth = Some(depth);
                }
                i += 2;
                let mut brackets = 1usize;
                while brackets > 0 && i < tokens.len() {
                    match tokens.get(i).map(|t| t.0) {
                        Some(Tok::Punct(b'[')) => brackets += 1,
                        Some(Tok::Punct(b']')) => brackets -= 1,
                        _ => {}
                    }
                    i += 1;
                }
                continue;
            }
            Tok::Ident("pub") if cfg_depth == Some(depth) => {
                if kind == ReexportKind::TypeAlias
                    && tokens.get(i + 1).map(|t| t.0) == Some(Tok::Ident("type"))
                    && let Some(&(Tok::Ident(decl), decl_line)) = tokens.get(i + 2)
                {
                    if decl == name {
                        candidates.push((depth, decl_line));
                    }
                    cfg_depth = None;
                    i += 3;
                    continue;
                }
                if kind == ReexportKind::Use
                    && tokens.get(i + 1).map(|t| t.0) == Some(Tok::Ident("use"))
                {
                    let start = i + 2;
                    let mut end = start;
                    while let Some(&(t, _)) = tokens.get(end) {
                        if t == Tok::Punct(b';') {
                            break;
                        }
                        end += 1;
                    }
                    if let Some(slice) = tokens.get(start..end)
                        && let Some(decl_line) = use_tree_exports(slice, name)
                    {
                        candidates.push((depth, decl_line));
                    }
                    cfg_depth = None;
                    i = end.saturating_add(1);
                    continue;
                }
                cfg_depth = None;
            }
            Tok::Punct(b'{') => {
                depth += 1;
                cfg_depth = None;
            }
            Tok::Punct(b'}') => {
                depth = depth.saturating_sub(1);
                cfg_depth = None;
            }
            Tok::Punct(b';') => {
                cfg_depth = None;
            }
            _ => {}
        }
        i += 1;
    }

    let Some(target_depth) = active_depth else {
        return false;
    };
    candidates
        .iter()
        .any(|&(d, l)| d == target_depth && l != active_line)
}

/// Returns the line of an exported identifier `name` inside the token slice of a `pub use ...;`.
fn use_tree_exports(tokens: &[(Tok<'_>, u32)], name: &str) -> Option<u32> {
    for (idx, &(tok, line)) in tokens.iter().enumerate() {
        if tok == Tok::Ident(name) {
            let next = tokens.get(idx + 1).map(|t| t.0);
            if matches!(next, None | Some(Tok::Punct(b',' | b'}'))) {
                return Some(line);
            }
        }
    }
    None
}
