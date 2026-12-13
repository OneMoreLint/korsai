//! Facts about the definitions of a crate: items, fields, variants, associated items, traits
//! and trait impls.

use rustc_abi::ExternAbi;
use rustc_hir::def_id::{DefId, LocalDefId};
use rustc_hir::{self as hir, Impl, ImplItemKind, ItemKind, TraitItemKind, VariantData};
use rustc_middle::ty::{self, TyCtxt};
use rustc_span::{ExpnKind, MacroKind, Span};

use korsai::wire::{
    CanonicalKey, CrateFacts, RawCrateAllow, RawItem, RawTraitImpl, RawTraitInfo, WireFieldFacts,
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
}

impl<'a> Definitions<'a> {
    pub fn new(scan: &'a CrateScan, test_target: bool) -> Definitions<'a> {
        Definitions {
            scan,
            test_target,
            items: Vec::new(),
            traits: Vec::new(),
            trait_impls: Vec::new(),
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
            self_is_local_adt: matches!(self_ty.kind(), ty::Adt(adt, _) if cx.keys.is_workspace_def(adt.did())),
            is_blanket: matches!(self_ty.kind(), ty::Param(_)),
            test: self.test_target,
        });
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
            ItemKind::Struct(_, _, fields) | ItemKind::Union(_, _, fields) => {
                let mut raw = self.raw(key.clone(), None, &written);
                self.set_dead_code(&mut raw, local_did);
                raw.is_entry_or_ffi =
                    errors::is_entry_or_ffi(self.tcx, local_did, false, &key.name, item.span);
                raw.is_cli_dto = self.scan.cli_dto_types.contains(&def_id);
                self.out.items.push(raw);
                self.fields(fields, &written.owner, &key);
            }
            ItemKind::Enum(_, _, enum_def) => {
                let mut raw = self.raw(key.clone(), None, &written);
                self.set_dead_code(&mut raw, local_did);
                raw.is_entry_or_ffi =
                    errors::is_entry_or_ffi(self.tcx, local_did, false, &key.name, item.span);
                raw.is_cli_dto = self.scan.cli_dto_types.contains(&def_id);
                self.out.items.push(raw);
                for variant in enum_def.variants {
                    if let Some(variant_key) = self.keys.key_for_def(variant.def_id.to_def_id()) {
                        let at = Written {
                            name: variant.ident.span,
                            ..written.clone()
                        };
                        let raw = self.raw(variant_key.clone(), Some(key.clone()), &at);
                        self.out.items.push(raw);
                        self.fields(&variant.data, &written.owner, &variant_key);
                    }
                }
            }
            ItemKind::Trait { items, .. } => self.trait_items(local_did, &key, &written, items),
            ItemKind::TyAlias(..) => {
                let mut raw = self.raw(key, None, &written);
                self.set_dead_code(&mut raw, local_did);
                self.out.items.push(raw);
            }
            ItemKind::Const(..) | ItemKind::Static(..) => {
                let ffi = errors::is_entry_or_ffi(self.tcx, local_did, false, &key.name, item.span);
                let mut raw = self.raw(key, None, &written);
                self.set_dead_code(&mut raw, local_did);
                raw.is_entry_or_ffi = ffi;
                self.out.items.push(raw);
            }
            ItemKind::Fn { sig, body, .. } => self.function(item, key, &written, sig, *body),
            _ => {}
        }
    }

    fn trait_items(
        &mut self,
        local_did: LocalDefId,
        key: &CanonicalKey,
        written: &Written,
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
        let mut raw = self.raw(key.clone(), None, written);
        self.set_dead_code(&mut raw, local_did);
        self.out.items.push(raw);
        for &trait_item in items {
            let trait_item = self.tcx.hir_trait_item(trait_item);
            if let Some(item_key) = self.keys.key_for_def(trait_item.owner_id.to_def_id()) {
                let at = Written {
                    name: trait_item.ident.span,
                    ..written.clone()
                };
                let mut raw = self.raw(item_key, Some(key.clone()), &at);
                raw.takes_self = matches!(&trait_item.kind, TraitItemKind::Fn(sig, _) if sig.decl.implicit_self().has_implicit_self());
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
        let ffi = errors::is_entry_or_ffi(self.tcx, local_did, is_extern, &key.name, item.span)
            || is_wasm_bindgen_export(&self.scan.wasm_exports, &key.name);
        let mut raw = self.raw(key, None, written);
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
            let mut raw = self.raw(key, Some(parent.clone()), &written);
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
        let mut raw = self.raw(impl_key.clone(), local_target.clone(), &header);
        raw.trait_impl = trait_impl;
        self.out.items.push(raw);
        let parent = local_target.unwrap_or(impl_key);
        let parent_exported = !trait_impl && impl_target_is_exported(self.tcx, impl_did);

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
            let (takes_self, is_async, is_extern, async_like) = match &impl_item.kind {
                ImplItemKind::Fn(sig, body) => (
                    sig.decl.implicit_self().has_implicit_self(),
                    sig.header.is_async(),
                    !matches!(sig.header.abi, ExternAbi::Rust),
                    !sig.header.is_async()
                        && blocking::is_async_like(self.tcx, local_did, self.tcx.hir_body(*body)),
                ),
                _ => (false, false, false, false),
            };
            let name = impl_item.ident.as_str();
            let ffi = errors::is_entry_or_ffi(self.tcx, local_did, is_extern, name, impl_item.span)
                || is_wasm_bindgen_export(&self.scan.wasm_exports, name);
            let stringly = matches!(impl_item.kind, ImplItemKind::Fn(..))
                && public
                && !ffi
                && errors::is_stringly_error_fn(self.tcx, local_did, is_async);
            let mut raw = self.raw(key, Some(parent.clone()), &written);
            raw.trait_impl = trait_impl;
            raw.takes_self = takes_self;
            self.set_dead_code(&mut raw, local_did);
            raw.is_entry_or_ffi = ffi;
            raw.is_async = is_async;
            raw.async_like = async_like;
            raw.stringly_error = stringly;
            self.out.items.push(raw);
        }
    }

    fn raw(&self, key: CanonicalKey, parent: Option<CanonicalKey>, written: &Written) -> RawItem {
        let (file, line, column) = self.sites.definition(written.name);
        RawItem {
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
    exports.iter().any(|export| {
        let export = export.to_ascii_lowercase();
        export.contains(&needle) || export.ends_with(&suffix)
    })
}
