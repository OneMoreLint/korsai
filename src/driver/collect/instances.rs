//! The type parameters of workspace items and the types code gives them: the instantiation
//! sets of `single-instantiation-generic`. Arguments come from the type checker, as written
//! in the code; nothing is monomorphized, so a parameter passed on to another generic is
//! recorded as that parameter.

use std::collections::{BTreeSet, HashMap};
use std::rc::Rc;

use rustc_hir::def::DefKind;
use rustc_hir::def_id::DefId;
use rustc_hir::{self as hir, Expr, ExprKind, ItemKind};
use rustc_middle::ty::print::with_no_trimmed_paths;
use rustc_middle::ty::{
    self, GenericArgs, GenericParamDef, GenericParamDefKind, Ty, TypeVisitableExt,
};
use rustc_span::Span;

use korsai::wire::{
    CanonicalKey, CrateFacts, RawGenericParam, RawInstantiation, StableHash, WireArgKind,
    WireParam, WireTyArg,
};

use crate::passes::bodies::hash_arg;
use crate::types;
use crate::walk::{Call, Collector, Cx, Function};

#[derive(Default)]
pub struct Instances {
    keys: HashMap<DefId, Option<CanonicalKey>>,
    seen: BTreeSet<(WireParam, WireTyArg, Option<CanonicalKey>)>,
    instantiations: Vec<RawInstantiation>,
    params: Vec<RawGenericParam>,
}

/// Where arguments are found.
struct At {
    span: Span,
    module: Rc<[String]>,
    holder: Option<CanonicalKey>,
    test: bool,
}

impl Instances {
    fn key(&mut self, cx: &Cx<'_, '_>, def_id: DefId) -> Option<CanonicalKey> {
        self.keys
            .entry(def_id)
            .or_insert_with(|| cx.keys.key_for_def(def_id))
            .clone()
    }

    /// A type parameter by the item that declares it; a trait's `Self` is the trait's own.
    fn param(&mut self, cx: &Cx<'_, '_>, param: &GenericParamDef) -> Option<WireParam> {
        let owner = if cx.tcx.def_kind(param.def_id) == DefKind::TyParam {
            cx.tcx.parent(param.def_id)
        } else {
            param.def_id
        };
        Some(WireParam {
            owner: self.key(cx, owner)?,
            index: param.index,
        })
    }

    fn declare(&mut self, cx: &Cx<'_, '_>, def_id: DefId) {
        for param in &cx.tcx.generics_of(def_id).own_params {
            if !matches!(
                param.kind,
                GenericParamDefKind::Type {
                    synthetic: false,
                    ..
                }
            ) {
                continue;
            }
            let Some(wire) = self.param(cx, param) else {
                continue;
            };
            let (file, line, column) = cx.sites.definition(cx.tcx.def_span(param.def_id));
            self.params.push(RawGenericParam {
                param: wire,
                name: param.name.to_string(),
                file,
                line,
                column,
            });
        }
    }

    /// The arguments of every workspace struct, enum, union and function item that `ty`
    /// names, at any depth.
    fn in_type<'tcx>(
        &mut self,
        cx: &Cx<'_, 'tcx>,
        context: DefId,
        ty: Ty<'tcx>,
        found: &mut Vec<(WireParam, WireTyArg)>,
    ) {
        for part in ty.walk() {
            let Some(part) = part.as_type() else {
                continue;
            };
            match part.kind() {
                ty::Adt(adt, args) => self.of_item(cx, context, adt.did(), args, found),
                ty::FnDef(def_id, args) => {
                    self.of_item(cx, context, def_id, args.skip_binder(), found);
                }
                _ => {}
            }
        }
    }

    /// The arguments `args` give the type parameters of `def_id` and of its parents.
    fn of_item<'tcx>(
        &mut self,
        cx: &Cx<'_, 'tcx>,
        context: DefId,
        def_id: DefId,
        args: GenericArgs<'tcx>,
        found: &mut Vec<(WireParam, WireTyArg)>,
    ) {
        if args.is_empty() || !cx.keys.is_workspace_def(def_id) {
            return;
        }
        let generics = cx.tcx.generics_of(def_id);
        for (index, arg) in args.iter().enumerate().take(generics.count()) {
            let Some(arg) = arg.as_type() else {
                continue;
            };
            let param = generics.param_at(index, cx.tcx);
            if !matches!(param.kind, GenericParamDefKind::Type { .. }) {
                continue;
            }
            if let Some(param) = self.param(cx, param)
                && let Some(arg) = self.argument(cx, context, arg)
            {
                found.push((param, arg));
            }
        }
    }

    fn argument<'tcx>(
        &mut self,
        cx: &Cx<'_, 'tcx>,
        context: DefId,
        ty: Ty<'tcx>,
    ) -> Option<WireTyArg> {
        if ty.references_error() || ty.has_infer() {
            return None;
        }
        if let ty::Param(param) = ty.kind() {
            let generics = cx.tcx.generics_of(context);
            let index = param.index as usize;
            if index >= generics.count() {
                return Some(WireTyArg::Opaque);
            }
            let def = generics.param_at(index, cx.tcx);
            let named =
                def.name == param.name && matches!(def.kind, GenericParamDefKind::Type { .. });
            let wire = named.then(|| self.param(cx, def)).flatten();
            return Some(wire.map_or(WireTyArg::Opaque, WireTyArg::Param));
        }
        let ty = cx.tcx.erase_and_anonymize_regions(ty);
        if ty.has_param() || ty.walk().any(|part| part.as_type().is_some_and(unnameable)) {
            return Some(WireTyArg::Opaque);
        }
        let kind = match ty.kind() {
            _ if ty.is_unit() => WireArgKind::Unit,
            ty::Never => WireArgKind::Never,
            ty::Adt(adt, _) if adt.is_phantom_data() => WireArgKind::PhantomData,
            _ => WireArgKind::Named,
        };
        let key = match types::peel_refs(ty).kind() {
            ty::Adt(adt, _) if cx.keys.is_workspace_def(adt.did()) => self.key(cx, adt.did()),
            _ => None,
        };
        Some(WireTyArg::Type {
            text: with_no_trimmed_paths!(ty.to_string()),
            hash: hash_arg(cx.tcx, StableHash::new(), ty.into()).finish(),
            key,
            kind,
        })
    }

    fn record(&mut self, cx: &mut Cx<'_, '_>, at: &At, found: Vec<(WireParam, WireTyArg)>) {
        let mut site = None;
        for (param, arg) in found {
            let seen = (param, arg, at.holder.clone());
            if self.seen.contains(&seen) {
                continue;
            }
            if site.is_none() {
                site = cx.sites.position(at.span, &at.module, at.test);
            }
            let Some(site) = &site else {
                return;
            };
            let (param, arg, holder) = seen.clone();
            self.seen.insert(seen);
            self.instantiations.push(RawInstantiation {
                param,
                arg,
                file: site.file.clone(),
                line: site.line,
                column: site.column,
                module: at.module.to_vec(),
                holder,
                test: at.test,
            });
        }
    }

    fn found_in<'tcx>(
        &mut self,
        cx: &Cx<'_, 'tcx>,
        context: DefId,
        types: impl IntoIterator<Item = Ty<'tcx>>,
    ) -> Vec<(WireParam, WireTyArg)> {
        let mut found = Vec::new();
        for ty in types {
            self.in_type(cx, context, ty, &mut found);
        }
        found
    }

    /// The types an item declares outside any body: fields, an alias, the type of a constant
    /// or a static, and an impl's header.
    fn item_types<'tcx>(&mut self, cx: &mut Cx<'_, 'tcx>, item: &'tcx hir::Item<'tcx>) {
        let def_id = item.owner_id.to_def_id();
        let tcx = cx.tcx;
        let module: Rc<[String]> = cx.keys.module_path(def_id).into();
        let test = cx.scope.test;
        let at = |span: Span, holder: Option<CanonicalKey>| At {
            span,
            module: Rc::clone(&module),
            holder,
            test,
        };
        match item.kind {
            ItemKind::Struct(..) | ItemKind::Enum(..) | ItemKind::Union(..) => {
                self.declare(cx, def_id);
                for field in tcx.adt_def(def_id).all_fields() {
                    let ty = tcx
                        .type_of(field.did)
                        .instantiate_identity()
                        .skip_normalization();
                    let found = self.found_in(cx, def_id, [ty]);
                    if !found.is_empty() {
                        let place = at(tcx.def_span(field.did), self.key(cx, field.did));
                        self.record(cx, &place, found);
                    }
                }
            }
            ItemKind::TyAlias(..) | ItemKind::Const(..) | ItemKind::Static(..) => {
                let ty = tcx
                    .type_of(def_id)
                    .instantiate_identity()
                    .skip_normalization();
                let found = self.found_in(cx, def_id, [ty]);
                if !found.is_empty() {
                    let place = at(tcx.def_span(def_id), self.key(cx, def_id));
                    self.record(cx, &place, found);
                }
            }
            ItemKind::Impl(imp) => {
                let self_ty = tcx
                    .type_of(def_id)
                    .instantiate_identity()
                    .skip_normalization();
                let mut found = Vec::new();
                self.in_type(cx, def_id, self_ty, &mut found);
                if imp.of_trait.is_some() {
                    let trait_ref = tcx
                        .impl_trait_ref(def_id)
                        .instantiate_identity()
                        .skip_normalization();
                    self.of_item(cx, def_id, trait_ref.def_id, trait_ref.args, &mut found);
                    for arg in trait_ref.args.types() {
                        self.in_type(cx, def_id, arg, &mut found);
                    }
                }
                if !found.is_empty() {
                    let place = at(tcx.def_span(def_id), self.key(cx, def_id));
                    self.record(cx, &place, found);
                }
            }
            _ => {}
        }
    }

    fn body_at(cx: &Cx<'_, '_>, span: Span) -> At {
        At {
            span,
            module: Rc::clone(&cx.scope.module),
            holder: cx.scope.holder(),
            test: cx.scope.test,
        }
    }
}

/// A type that code cannot write down, so no parameter can be replaced by it.
fn unnameable(ty: Ty<'_>) -> bool {
    matches!(
        ty.kind(),
        ty::Closure(..)
            | ty::Coroutine(..)
            | ty::CoroutineClosure(..)
            | ty::CoroutineWitness(..)
            | ty::FnDef(..)
            | ty::Alias(..)
    )
}

impl<'tcx> Collector<'tcx> for Instances {
    fn top_item(&mut self, cx: &mut Cx<'_, 'tcx>, item: &'tcx hir::Item<'tcx>, generated: bool) {
        if !generated {
            self.item_types(cx, item);
        }
    }

    fn function(&mut self, cx: &mut Cx<'_, 'tcx>, function: &Function<'_, 'tcx>) {
        if function.key.is_none() {
            return;
        }
        let def_id = function.def_id.to_def_id();
        self.declare(cx, def_id);
        let tcx = cx.tcx;
        let sig = tcx.instantiate_bound_regions_with_erased(
            tcx.fn_sig(def_id)
                .instantiate_identity()
                .skip_normalization(),
        );
        let found = self.found_in(cx, def_id, sig.inputs_and_output.iter());
        if !found.is_empty() {
            let at = Instances::body_at(cx, tcx.def_span(def_id));
            self.record(cx, &at, found);
        }
    }

    fn call(&mut self, cx: &mut Cx<'_, 'tcx>, call: &Call<'tcx>) {
        let args_at = match call.expr.kind {
            ExprKind::Call(callee, _) => callee.hir_id,
            _ => call.expr.hir_id,
        };
        let Some(typeck) = cx.scope.typeck_of(args_at) else {
            return;
        };
        let Some(args) = typeck.node_args_opt(args_at) else {
            return;
        };
        let context = typeck.hir_owner.def_id.to_def_id();
        let mut found = Vec::new();
        self.of_item(cx, context, call.def_id, args, &mut found);
        for arg in args.types() {
            self.in_type(cx, context, arg, &mut found);
        }
        if !found.is_empty() {
            let at = Instances::body_at(cx, call.span);
            self.record(cx, &at, found);
        }
    }

    fn expr(&mut self, cx: &mut Cx<'_, 'tcx>, expr: &'tcx Expr<'tcx>) {
        let Some(typeck) = cx.scope.typeck_of(expr.hir_id) else {
            return;
        };
        let Some(ty) = typeck.expr_ty_opt(expr) else {
            return;
        };
        let context = typeck.hir_owner.def_id.to_def_id();
        let found = self.found_in(cx, context, [ty]);
        if !found.is_empty() {
            let at = Instances::body_at(cx, expr.span);
            self.record(cx, &at, found);
        }
    }

    fn finish(self: Box<Self>, facts: &mut CrateFacts) {
        let mut params = self.params;
        params.sort_by(|a, b| a.param.cmp(&b.param));
        params.dedup_by(|a, b| a.param == b.param);
        facts.generic_params = params;
        facts.instantiations = self.instantiations;
    }
}
