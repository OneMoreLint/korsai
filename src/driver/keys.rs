use std::collections::HashMap;

use rustc_hir::def::{CtorOf, DefKind};
use rustc_hir::def_id::DefId;
use rustc_middle::ty::{self, TyCtxt};

use onemorelint::wire::{CanonicalKey, WireItemKind, WorkspacePlan};

use super::types;

pub struct KeyBuilder<'a, 'tcx> {
    tcx: TyCtxt<'tcx>,
    current_package: &'a str,
    lib_crate_to_package: HashMap<String, String>,
}

impl<'a, 'tcx> KeyBuilder<'a, 'tcx> {
    pub fn new(tcx: TyCtxt<'tcx>, plan: &'a WorkspacePlan, current_package: &'a str) -> Self {
        let mut lib_crate_to_package = HashMap::new();
        for pkg in &plan.packages {
            if let Some(lib_crate) = &pkg.lib_crate {
                lib_crate_to_package.insert(lib_crate.clone(), pkg.package.clone());
            }
        }
        Self {
            tcx,
            current_package,
            lib_crate_to_package,
        }
    }

    pub fn package_for_def(&self, def_id: DefId) -> Option<String> {
        if def_id.is_local() {
            return Some(self.current_package.to_owned());
        }
        let krate = self.tcx.crate_name(def_id.krate);
        self.lib_crate_to_package.get(krate.as_str()).cloned()
    }

    pub fn is_workspace_def(&self, def_id: DefId) -> bool {
        self.package_for_def(def_id).is_some()
    }

    pub fn module_path(&self, def_id: DefId) -> Vec<String> {
        let mut path = Vec::new();
        let mut cursor = if matches!(self.tcx.def_kind(def_id), DefKind::Mod) {
            Some(def_id)
        } else {
            self.tcx.opt_parent(def_id)
        };
        while let Some(id) = cursor {
            if matches!(self.tcx.def_kind(id), DefKind::Mod) && !id.is_crate_root() {
                path.push(self.tcx.item_name(id).as_str().to_owned());
            }
            cursor = self.tcx.opt_parent(id);
        }
        path.reverse();
        path
    }

    pub fn is_top_level_def(&self, def_id: DefId) -> bool {
        let mut cursor = self.tcx.opt_parent(def_id);
        while let Some(parent) = cursor {
            match self.tcx.def_kind(parent) {
                DefKind::Mod => return true,
                DefKind::Struct
                | DefKind::Enum
                | DefKind::Union
                | DefKind::Variant
                | DefKind::Trait
                | DefKind::Impl { .. } => {
                    cursor = self.tcx.opt_parent(parent);
                }
                _ => return false,
            }
        }
        false
    }

    pub fn key_for_def(&self, def_id: DefId) -> Option<CanonicalKey> {
        let package = self.package_for_def(def_id)?;
        if !self.is_top_level_def(def_id) {
            return None;
        }
        let def_id = match self.tcx.def_kind(def_id) {
            DefKind::Ctor(CtorOf::Struct | CtorOf::Variant, _) => self.tcx.parent(def_id),
            _ => def_id,
        };
        let (kind, name) = self.kind_and_name(def_id)?;
        let module = self.module_path(def_id);
        Some(CanonicalKey {
            package,
            module,
            kind,
            name,
        })
    }

    fn kind_and_name(&self, def_id: DefId) -> Option<(WireItemKind, String)> {
        let def_kind = self.tcx.def_kind(def_id);
        match def_kind {
            DefKind::Struct | DefKind::Enum | DefKind::Union | DefKind::Trait | DefKind::TyAlias => {
                Some((WireItemKind::Type, self.tcx.item_name(def_id).as_str().to_owned()))
            }
            DefKind::Variant => {
                let enum_did = self.tcx.parent(def_id);
                let name = format!(
                    "{}::{}",
                    self.tcx.item_name(enum_did),
                    self.tcx.item_name(def_id)
                );
                Some((WireItemKind::Variant, name))
            }
            DefKind::Field => {
                let parent_did = self.tcx.parent(def_id);
                let field_name = self.tcx.item_name(def_id);
                let prefix = match self.tcx.def_kind(parent_did) {
                    DefKind::Variant => {
                        let enum_did = self.tcx.parent(parent_did);
                        format!(
                            "{}::{}",
                            self.tcx.item_name(enum_did),
                            self.tcx.item_name(parent_did)
                        )
                    }
                    _ => self.tcx.item_name(parent_did).as_str().to_owned(),
                };
                Some((WireItemKind::Field, format!("{prefix}::{field_name}")))
            }
            DefKind::Fn => Some((
                WireItemKind::Function,
                self.tcx.item_name(def_id).as_str().to_owned(),
            )),
            DefKind::Const | DefKind::Static { .. } => Some((
                WireItemKind::Constant,
                self.tcx.item_name(def_id).as_str().to_owned(),
            )),
            DefKind::Impl { .. } => Some((WireItemKind::Impl, self.impl_names(def_id).1)),
            DefKind::AssocFn | DefKind::AssocConst | DefKind::AssocTy => {
                let parent_did = self.tcx.parent(def_id);
                let prefix = match self.tcx.def_kind(parent_did) {
                    DefKind::Trait => self.tcx.item_name(parent_did).as_str().to_owned(),
                    DefKind::Impl { .. } => self.impl_names(parent_did).0,
                    _ => return None,
                };
                let kind = match def_kind {
                    DefKind::AssocFn => WireItemKind::Function,
                    DefKind::AssocConst => WireItemKind::Constant,
                    DefKind::AssocTy => WireItemKind::Type,
                    _ => return None,
                };
                Some((kind, format!("{prefix}::{}", self.tcx.item_name(def_id))))
            }
            _ => None,
        }
    }

    pub fn parent_of_def(&self, def_id: DefId) -> Option<CanonicalKey> {
        let def_kind = self.tcx.def_kind(def_id);
        match def_kind {
            DefKind::Variant | DefKind::Field => self.key_for_def(self.tcx.parent(def_id)),
            DefKind::Impl { .. } => self.local_impl_target(def_id),
            DefKind::AssocFn | DefKind::AssocConst | DefKind::AssocTy => {
                let container = self.tcx.parent(def_id);
                match self.tcx.def_kind(container) {
                    DefKind::Trait => self.key_for_def(container),
                    DefKind::Impl { .. } => self
                        .local_impl_target(container)
                        .or_else(|| self.key_for_def(container)),
                    _ => None,
                }
            }
            _ => None,
        }
    }

    pub fn local_impl_target(&self, impl_did: DefId) -> Option<CanonicalKey> {
        let impl_pkg = self.package_for_def(impl_did)?;
        let self_ty = types::peel_refs(
            self.tcx
                .type_of(impl_did)
                .instantiate_identity()
                .skip_normalization(),
        );
        let ty::Adt(adt_def, _) = self_ty.kind() else {
            return None;
        };
        let adt_pkg = self.package_for_def(adt_def.did())?;
        if adt_pkg != impl_pkg {
            return None;
        }
        self.key_for_def(adt_def.did())
    }

    fn impl_names(&self, impl_did: DefId) -> (String, String) {
        let self_ty = types::peel_refs(
            self.tcx
                .type_of(impl_did)
                .instantiate_identity()
                .skip_normalization(),
        );
        let type_name = match self_ty.kind() {
            ty::Adt(adt_def, _) => self.tcx.item_name(adt_def.did()).as_str().to_owned(),
            _ => types::text(self.tcx, self_ty),
        };
        let trait_name = self.tcx.impl_opt_trait_ref(impl_did).map(|tr| {
            self.tcx
                .item_name(tr.instantiate_identity().skip_normalization().def_id)
                .as_str()
                .to_owned()
        });
        if let Some(tr) = trait_name {
            let prefix = format!("<{type_name} as {tr}>");
            (prefix.clone(), prefix)
        } else {
            let impl_name = format!("impl {type_name}");
            (type_name, impl_name)
        }
    }
}
