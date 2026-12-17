//! One walk over the crate's HIR. The walker keeps the context of the code it is in on a
//! stack of [`Scope`]s and hands every event a fact depends on (an item, a function body, a
//! statement, an expression, a resolved call, a reference to a definition) to the
//! [`Collector`]s, which turn them into facts.

pub mod scan;
pub mod sites;

use std::rc::Rc;

use rustc_hir::def::{DefKind, Res};
use rustc_hir::def_id::{DefId, LocalDefId};
use rustc_hir::intravisit::{self, Visitor};
use rustc_hir::{
    self as hir, BodyId, ConstItemRhs, Expr, ExprKind, GenericArg, HirId, ImplItemKind, ItemKind,
    Pat, PatExprKind, PatKind, QPath, TraitItemKind, TraitRef, TyKind, VariantData,
};
use rustc_middle::ty::{self, Ty, TyCtxt, TypeckResults};
use rustc_span::Span;

use korsai::models::schema::ActiveModels;
use korsai::wire::{CanonicalKey, CrateFacts, WireAccess};

use self::scan::CrateScan;
use self::sites::{Site, Sites};

use crate::access;
use crate::blocking;
use crate::errors;
use crate::keys::KeyBuilder;
use crate::panics;
use crate::types;

/// The context of the code being walked.
#[allow(clippy::struct_excessive_bools)]
#[derive(Clone)]
pub struct Scope<'tcx> {
    /// Module path of the innermost item.
    pub module: Rc<[String]>,
    /// The innermost item with a key. Items without one (those nested in a body) are part of
    /// the item whose body they are in, so their code keeps its holder.
    holder: Option<Rc<CanonicalKey>>,
    /// Test code: a test target, a `#[test]` function, or code inside one.
    pub test: bool,
    /// The body of an `async fn`, block or closure.
    pub in_async: bool,
    /// Inside an `impl Drop`.
    pub in_drop: bool,
    /// An argument of a call that moves work off the async executor (`spawn_blocking(..)`).
    pub in_offload: bool,
    /// Inside a task spawned on a pool made for blocking I/O; an `async` block there stays off
    /// the executor.
    pub in_io_pool: bool,
    /// A `saturating_*` function, which clamps on purpose.
    pub in_saturating: bool,
    /// Runs only with debug assertions on (see [`crate::panics::gated_on_debug`] and
    /// [`crate::panics::is_debug_condition`]), or never: the branch of `if false`
    /// ([`crate::panics::is_literal_false`]), such as sqlx's compile-time type check of a bind
    /// argument. Neither kind makes a panic site or a call-graph edge.
    pub debug_only: bool,
    /// Features required by enclosing statement/expression `#[cfg(...)]` attributes.
    pub cfg_features: Vec<String>,
    /// Written by a derive or another package's item macro (see [`scan::is_generated`]).
    pub generated: bool,
    /// Type information of the body being walked, if any.
    pub typeck: Option<&'tcx TypeckResults<'tcx>>,
}

impl<'tcx> Scope<'tcx> {
    pub fn module(&self) -> Vec<String> {
        self.module.to_vec()
    }

    pub fn holder(&self) -> Option<CanonicalKey> {
        self.holder.as_deref().cloned()
    }

    /// Type information for `hir_id`, when the body being walked has it.
    pub fn typeck_of(&self, hir_id: HirId) -> Option<&'tcx TypeckResults<'tcx>> {
        self.typeck
            .filter(|typeck| typeck.hir_owner == hir_id.owner)
    }
}

/// What a collector can use while handling an event.
pub struct Cx<'c, 'tcx> {
    pub tcx: TyCtxt<'tcx>,
    pub keys: &'c KeyBuilder<'c, 'tcx>,
    pub models: &'c ActiveModels,
    pub scope: &'c Scope<'tcx>,
    pub sites: &'c mut Sites<'tcx>,
}

impl Cx<'_, '_> {
    /// Where code at `span` is written (see [`Sites::position`]), for a fact of this scope.
    pub fn position(&mut self, span: Span) -> Option<Site> {
        self.sites
            .position(span, &self.scope.module, self.scope.test)
    }
}

/// Where a function with a body is defined.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum FnOwner {
    Free,
    Impl { trait_impl: bool },
    Trait,
}

/// A function with a body, reached before its signature and body are walked.
pub struct Function<'f, 'tcx> {
    pub def_id: LocalDefId,
    pub key: Option<&'f CanonicalKey>,
    pub owner: FnOwner,
    pub decl: &'tcx hir::FnDecl<'tcx>,
    pub body: &'tcx hir::Body<'tcx>,
}

/// A call of a function or method the type checker resolved.
pub struct Call<'tcx> {
    /// The callee path, or the method name through the closing parenthesis.
    pub span: Span,
    /// The whole call expression.
    pub expr: &'tcx Expr<'tcx>,
    pub def_id: DefId,
    pub args: &'tcx [Expr<'tcx>],
    /// The adjusted receiver type of a method call.
    pub receiver: Option<Ty<'tcx>>,
}

/// A definition named in the code: by a path, a field, a method call or a pattern.
pub struct Reference {
    pub span: Span,
    pub res: Res,
    pub naming: Naming,
    pub access: WireAccess,
    /// How the result of a call is used.
    pub result: Option<WireAccess>,
}

/// How a reference names its definition.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Naming {
    /// By a path, type, call, struct or pattern in user code: what keeps an item alive for
    /// `MacroUses`.
    Named,
    /// Through a field, a trait reference or a path pattern.
    Unnamed,
}

/// Turns walk events into facts. Every hook defaults to doing nothing; a new kind of fact is
/// one more collector.
pub trait Collector<'tcx> {
    /// Whether the collector sees generated code (and only that) instead of the user's code.
    fn generated(&self) -> bool {
        false
    }

    /// A top-level item, generated or not, before anything in it is walked; the scope is that
    /// of the crate.
    fn top_item(&mut self, _cx: &mut Cx<'_, 'tcx>, _item: &'tcx hir::Item<'tcx>, _generated: bool) {
    }

    fn function(&mut self, _cx: &mut Cx<'_, 'tcx>, _function: &Function<'_, 'tcx>) {}

    fn stmt(&mut self, _cx: &mut Cx<'_, 'tcx>, _stmt: &'tcx hir::Stmt<'tcx>) {}

    fn pat(&mut self, _cx: &mut Cx<'_, 'tcx>, _pat: &'tcx Pat<'tcx>) {}

    /// Every expression, except the `match` that `?` and `.await` desugar to.
    fn expr(&mut self, _cx: &mut Cx<'_, 'tcx>, _expr: &'tcx Expr<'tcx>) {}

    fn call(&mut self, _cx: &mut Cx<'_, 'tcx>, _call: &Call<'tcx>) {}

    fn reference(&mut self, _cx: &mut Cx<'_, 'tcx>, _reference: &Reference) {}

    /// Writes the collected facts. Collectors finish in the order they were added, so one can
    /// read the facts of those before it.
    fn finish(self: Box<Self>, facts: &mut CrateFacts);
}

pub struct Walker<'a, 'tcx> {
    tcx: TyCtxt<'tcx>,
    keys: &'a KeyBuilder<'a, 'tcx>,
    scan: &'a CrateScan,
    models: &'a ActiveModels,
    /// Whether the crate is test code as a whole (a test or bench target).
    test_target: bool,
    crate_scope: Scope<'tcx>,
    /// Scopes entered inside the crate scope, innermost last.
    scopes: Vec<Scope<'tcx>>,
    sites: Sites<'tcx>,
    queries: access::TypeQueries<'tcx>,
    collectors: Vec<Box<dyn Collector<'tcx> + 'a>>,
}

impl<'a, 'tcx> Walker<'a, 'tcx> {
    pub fn new(
        tcx: TyCtxt<'tcx>,
        keys: &'a KeyBuilder<'a, 'tcx>,
        scan: &'a CrateScan,
        models: &'a ActiveModels,
        test_target: bool,
        sites: Sites<'tcx>,
    ) -> Walker<'a, 'tcx> {
        let crate_scope = Scope {
            module: keys.root_path().into(),
            holder: None,
            test: test_target,
            in_async: false,
            in_drop: false,
            in_offload: false,
            in_io_pool: false,
            in_saturating: false,
            debug_only: false,
            cfg_features: Vec::new(),
            generated: false,
            typeck: None,
        };
        Walker {
            tcx,
            keys,
            scan,
            models,
            test_target,
            crate_scope,
            scopes: Vec::new(),
            sites,
            queries: access::TypeQueries::default(),
            collectors: Vec::new(),
        }
    }

    pub fn add(&mut self, collector: impl Collector<'tcx> + 'a) {
        self.collectors.push(Box::new(collector));
    }

    /// Walks every item of the crate, generated ones only when a collector reads them.
    pub fn walk_crate(&mut self) {
        let walk_generated = self
            .collectors
            .iter()
            .any(|collector| collector.generated());
        for item_id in self.tcx.hir_crate_items(()).free_items() {
            let item = self.tcx.hir_item(item_id);
            let def_id = item.owner_id.def_id;
            if self.scan.synthetic.contains(&def_id) {
                continue;
            }
            let top_level = self.keys.is_top_level_def(def_id.to_def_id());
            let generated = scan::is_generated(self.tcx, self.keys, item);
            if top_level {
                self.each(|collector, cx| collector.top_item(cx, item, generated));
            }
            if generated {
                if walk_generated {
                    let scope = Scope {
                        generated: true,
                        ..self.module_scope(def_id)
                    };
                    self.within(scope, |walker| walker.item(item));
                }
            } else if top_level
                && !matches!(
                    item.kind,
                    ItemKind::Use(..) | ItemKind::ExternCrate(..) | ItemKind::Mod(..)
                )
            {
                let scope = self.module_scope(def_id);
                self.within(scope, |walker| walker.item(item));
            }
        }
    }

    pub fn finish(self, facts: &mut CrateFacts) {
        for collector in self.collectors {
            collector.finish(facts);
        }
        facts.files.extend(self.sites.into_included());
    }

    /// The scope of the module an item is defined in.
    fn module_scope(&self, def_id: LocalDefId) -> Scope<'tcx> {
        Scope {
            module: self.keys.module_path(def_id.to_def_id()).into(),
            holder: None,
            test: self.test_target,
            in_async: false,
            in_drop: false,
            in_offload: false,
            in_io_pool: false,
            in_saturating: false,
            debug_only: false,
            cfg_features: Vec::new(),
            generated: self.scope().generated,
            typeck: None,
        }
    }

    fn scope(&self) -> &Scope<'tcx> {
        self.scopes.last().unwrap_or(&self.crate_scope)
    }

    fn within(&mut self, scope: Scope<'tcx>, walk: impl FnOnce(&mut Self)) {
        self.scopes.push(scope);
        walk(self);
        self.scopes.pop();
    }

    /// Hands an event to the collectors that read code of the current scope's kind.
    fn each(&mut self, mut hook: impl FnMut(&mut dyn Collector<'tcx>, &mut Cx<'_, 'tcx>)) {
        let scope = self.scopes.last().unwrap_or(&self.crate_scope);
        let mut cx = Cx {
            tcx: self.tcx,
            keys: self.keys,
            models: self.models,
            scope,
            sites: &mut self.sites,
        };
        for collector in &mut self.collectors {
            if collector.generated() == scope.generated {
                hook(collector.as_mut(), &mut cx);
            }
        }
    }

    fn key(&self, def_id: LocalDefId) -> Option<Rc<CanonicalKey>> {
        self.keys.key_for_def(def_id.to_def_id()).map(Rc::new)
    }

    /// An item, in the scope of the code around it. The body flags of that code do not carry
    /// into the item: a function nested in an `async fn` or a `drop` runs on its own.
    fn item(&mut self, item: &'tcx hir::Item<'tcx>) {
        let def_id = item.owner_id.def_id;
        let key = self.key(def_id);
        let mut scope = Scope {
            in_async: false,
            in_drop: false,
            in_offload: false,
            in_io_pool: false,
            in_saturating: false,
            typeck: None,
            ..self.scope().clone()
        };
        scope.debug_only |= panics::item_gated_on_debug(self.tcx, def_id);
        match &item.kind {
            // An impl holds nothing itself: its members do.
            ItemKind::Impl(_) => scope.in_drop = errors::is_drop_impl(self.tcx, def_id.to_def_id()),
            ItemKind::Fn { ident, sig, .. } => {
                scope.in_async = sig.header.is_async();
                scope.in_saturating = ident.as_str().starts_with("saturating_");
                scope.test |= scan::is_test_fn(self.tcx, self.scan, def_id);
                scope.holder = key.clone().or(scope.holder);
            }
            _ => scope.holder = key.clone().or(scope.holder),
        }
        self.within(scope, |walker| walker.item_contents(item, key.as_deref()));
    }

    fn item_contents(&mut self, item: &'tcx hir::Item<'tcx>, key: Option<&CanonicalKey>) {
        let def_id = item.owner_id.def_id;
        match &item.kind {
            ItemKind::Impl(imp) => {
                intravisit::walk_generics(self, imp.generics);
                if let Some(of_trait) = imp.of_trait {
                    self.visit_trait_ref(&of_trait.trait_ref);
                }
                self.visit_ty_unambig(imp.self_ty);
                for &impl_item in imp.items {
                    self.impl_item(self.tcx.hir_impl_item(impl_item), imp.of_trait.is_some());
                }
            }
            ItemKind::Trait {
                generics,
                bounds,
                items,
                ..
            } => {
                intravisit::walk_generics(self, generics);
                for bound in *bounds {
                    intravisit::walk_param_bound(self, bound);
                }
                for &trait_item in *items {
                    self.trait_item(self.tcx.hir_trait_item(trait_item));
                }
            }
            ItemKind::Fn {
                sig,
                generics,
                body,
                ..
            } => {
                self.function(def_id, key, FnOwner::Free, sig.decl, *body);
                intravisit::walk_generics(self, generics);
                intravisit::walk_fn_decl(self, sig.decl);
                self.body(def_id, *body);
            }
            ItemKind::Struct(_, generics, fields) | ItemKind::Union(_, generics, fields) => {
                intravisit::walk_generics(self, generics);
                self.fields(fields);
            }
            ItemKind::Enum(_, generics, enum_def) => {
                intravisit::walk_generics(self, generics);
                for variant in enum_def.variants {
                    let scope = Scope {
                        holder: self
                            .key(variant.def_id)
                            .or_else(|| self.scope().holder.clone()),
                        ..self.scope().clone()
                    };
                    self.within(scope, |walker| {
                        walker.fields(&variant.data);
                        if let Some(discriminant) = variant.disr_expr {
                            walker.body(discriminant.def_id, discriminant.body);
                        }
                    });
                }
            }
            ItemKind::TyAlias(_, generics, ty) => {
                intravisit::walk_generics(self, generics);
                self.visit_ty_unambig(ty);
            }
            ItemKind::Const(_, generics, ty, rhs) => {
                intravisit::walk_generics(self, generics);
                self.visit_ty_unambig(ty);
                self.const_rhs(def_id, *rhs);
            }
            ItemKind::Static(_, _, ty, body) => {
                self.visit_ty_unambig(ty);
                self.body(def_id, *body);
            }
            // Generated code is read through and through for the items it uses.
            ItemKind::Mod(_, module) if self.scope().generated => {
                for &child in module.item_ids {
                    self.visit_nested_item(child);
                }
            }
            _ if self.scope().generated => intravisit::walk_item(self, item),
            _ => {}
        }
    }

    fn impl_item(&mut self, impl_item: &'tcx hir::ImplItem<'tcx>, trait_impl: bool) {
        let def_id = impl_item.owner_id.def_id;
        let key = self.key(def_id);
        let (in_async, in_saturating) = match impl_item.kind {
            ImplItemKind::Fn(sig, _) => (
                sig.header.is_async(),
                impl_item.ident.as_str().starts_with("saturating_"),
            ),
            ImplItemKind::Const(..) | ImplItemKind::Type(_) => (false, false),
        };
        let scope = Scope {
            holder: key.clone().or_else(|| self.scope().holder.clone()),
            in_async,
            in_saturating,
            debug_only: self.scope().debug_only
                || panics::gated_on_debug(self.tcx, self.tcx.local_def_id_to_hir_id(def_id)),
            ..self.scope().clone()
        };
        self.within(scope, |walker| {
            intravisit::walk_generics(walker, impl_item.generics);
            match impl_item.kind {
                ImplItemKind::Fn(sig, body) => {
                    walker.function(
                        def_id,
                        key.as_deref(),
                        FnOwner::Impl { trait_impl },
                        sig.decl,
                        body,
                    );
                    intravisit::walk_fn_decl(walker, sig.decl);
                    walker.body(def_id, body);
                }
                ImplItemKind::Const(ty, rhs) => {
                    walker.visit_ty_unambig(ty);
                    walker.const_rhs(def_id, rhs);
                }
                ImplItemKind::Type(ty) => walker.visit_ty_unambig(ty),
            }
        });
    }

    fn trait_item(&mut self, trait_item: &'tcx hir::TraitItem<'tcx>) {
        let def_id = trait_item.owner_id.def_id;
        let key = self.key(def_id);
        let (in_async, in_saturating) = match trait_item.kind {
            TraitItemKind::Fn(sig, _) => (
                sig.header.is_async(),
                trait_item.ident.as_str().starts_with("saturating_"),
            ),
            TraitItemKind::Const(..) | TraitItemKind::Type(..) => (false, false),
        };
        let scope = Scope {
            holder: key.clone().or_else(|| self.scope().holder.clone()),
            in_async,
            in_saturating,
            debug_only: self.scope().debug_only
                || panics::gated_on_debug(self.tcx, self.tcx.local_def_id_to_hir_id(def_id)),
            ..self.scope().clone()
        };
        self.within(scope, |walker| {
            intravisit::walk_generics(walker, trait_item.generics);
            match trait_item.kind {
                TraitItemKind::Fn(sig, trait_fn) => {
                    intravisit::walk_fn_decl(walker, sig.decl);
                    if let hir::TraitFn::Provided(body) = trait_fn {
                        walker.function(def_id, key.as_deref(), FnOwner::Trait, sig.decl, body);
                        walker.body(def_id, body);
                    }
                }
                TraitItemKind::Const(ty, rhs) => {
                    walker.visit_ty_unambig(ty);
                    if let Some(rhs) = rhs {
                        walker.const_rhs(def_id, rhs);
                    }
                }
                TraitItemKind::Type(bounds, ty) => {
                    for bound in bounds {
                        intravisit::walk_param_bound(walker, bound);
                    }
                    if let Some(ty) = ty {
                        walker.visit_ty_unambig(ty);
                    }
                }
            }
        });
    }

    fn function(
        &mut self,
        def_id: LocalDefId,
        key: Option<&CanonicalKey>,
        owner: FnOwner,
        decl: &'tcx hir::FnDecl<'tcx>,
        body: BodyId,
    ) {
        let function = Function {
            def_id,
            key,
            owner,
            decl,
            body: self.tcx.hir_body(body),
        };
        self.each(|collector, cx| collector.function(cx, &function));
    }

    fn fields(&mut self, fields: &'tcx VariantData<'tcx>) {
        for field in fields.fields() {
            let scope = Scope {
                holder: self
                    .key(field.def_id)
                    .or_else(|| self.scope().holder.clone()),
                ..self.scope().clone()
            };
            self.within(scope, |walker| walker.visit_ty_unambig(field.ty));
        }
    }

    /// A body, with the type information of its owner when the compiler has it (an anonymous
    /// constant in a generic argument may have none).
    fn body(&mut self, owner: LocalDefId, body: BodyId) {
        let typeck = if self.tcx.has_typeck_results(owner) {
            Some(self.tcx.typeck(owner))
        } else {
            self.scope().typeck
        };
        let scope = Scope {
            typeck,
            ..self.scope().clone()
        };
        self.within(scope, |walker| {
            intravisit::walk_body(walker, walker.tcx.hir_body(body));
        });
    }

    fn const_rhs(&mut self, owner: LocalDefId, rhs: ConstItemRhs<'tcx>) {
        match rhs {
            ConstItemRhs::Body(body) => self.body(owner, body),
            ConstItemRhs::Direct(const_arg) => self.const_arg(const_arg),
        }
    }

    fn const_arg(&mut self, const_arg: &'tcx hir::ConstArg<'tcx>) {
        if let hir::ConstArgKind::Anon(anon) = const_arg.kind {
            self.body(anon.def_id, anon.body);
        }
    }

    fn reference(
        &mut self,
        span: Span,
        res: Res,
        naming: Naming,
        access: WireAccess,
        result: Option<WireAccess>,
    ) {
        let reference = Reference {
            span,
            res,
            naming,
            access,
            result,
        };
        self.each(|collector, cx| collector.reference(cx, &reference));
    }

    fn field_reference(&mut self, span: Span, field: DefId, access: WireAccess) {
        self.reference(
            span,
            Res::Def(DefKind::Field, field),
            Naming::Unnamed,
            access,
            None,
        );
    }

    fn resolve_qpath(&self, qpath: &QPath<'tcx>, hir_id: HirId) -> Res {
        if let Some(typeck) = self.scope().typeck_of(hir_id) {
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
                for segment in path.segments {
                    if let Some(args) = segment.args {
                        self.walk_args(args);
                    }
                }
            }
            QPath::TypeRelative(ty, segment) => {
                self.visit_ty_unambig(ty);
                if let Some(args) = segment.args {
                    self.walk_args(args);
                }
            }
        }
    }

    /// Generic arguments: types, anonymous constants and associated item constraints.
    fn walk_args(&mut self, args: &'tcx hir::GenericArgs<'tcx>) {
        for arg in args.args {
            match arg {
                GenericArg::Type(ty) => self.visit_ty(ty),
                GenericArg::Const(const_arg) => self.const_arg(const_arg.as_unambig_ct()),
                GenericArg::Lifetime(_) | GenericArg::Infer(_) => {}
            }
        }
        for constraint in args.constraints {
            match constraint.kind {
                hir::AssocItemConstraintKind::Equality { term } => match term {
                    hir::Term::Ty(ty) => self.visit_ty_unambig(ty),
                    hir::Term::Const(const_arg) => self.const_arg(const_arg),
                },
                hir::AssocItemConstraintKind::Bound { bounds } => {
                    for bound in bounds {
                        intravisit::walk_param_bound(self, bound);
                    }
                }
            }
        }
    }

    /// The field a struct expression or pattern names, through the variant or alias it uses.
    fn struct_field(&self, parent: Res, hir_id: HirId) -> Option<DefId> {
        let field_index = self.scope().typeck_of(hir_id)?.field_index(hir_id);
        let Res::Def(kind, def_id) = parent else {
            return None;
        };
        let adt = match kind {
            DefKind::Struct | DefKind::Union => self.tcx.adt_def(def_id),
            DefKind::Variant => {
                let adt = self.tcx.adt_def(self.tcx.parent(def_id));
                let variant = adt
                    .variants()
                    .iter()
                    .find(|variant| variant.def_id == def_id)?;
                return variant.fields.get(field_index).map(|field| field.did);
            }
            DefKind::TyAlias => {
                let ty = self
                    .tcx
                    .type_of(def_id)
                    .instantiate_identity()
                    .skip_normalization();
                match types::peel_refs(ty).kind() {
                    ty::Adt(adt, _) => adt,
                    _ => return None,
                }
            }
            _ => return None,
        };
        if adt.is_enum() {
            return None;
        }
        adt.non_enum_variant()
            .fields
            .get(field_index)
            .map(|field| field.did)
    }

    /// Arguments of a call; those of a call that offloads blocking work run off the executor.
    fn call_args(&mut self, args: &'tcx [Expr<'tcx>], offload: Offload) {
        if offload == Offload::None {
            for arg in args {
                self.visit_expr(arg);
            }
        } else {
            let scope = Scope {
                in_offload: true,
                in_io_pool: offload == Offload::IoPool,
                ..self.scope().clone()
            };
            self.within(scope, |walker| {
                for arg in args {
                    walker.visit_expr(arg);
                }
            });
        }
    }

    fn call_expr(
        &mut self,
        expr: &'tcx Expr<'tcx>,
        callee: &'tcx Expr<'tcx>,
        args: &'tcx [Expr<'tcx>],
    ) {
        let mut offload = Offload::None;
        if let ExprKind::Path(qpath) = &callee.kind {
            let res = self.resolve_qpath(qpath, callee.hir_id);
            if let Res::Def(DefKind::Fn | DefKind::AssocFn, def_id) = res {
                let call = Call {
                    span: callee.span,
                    expr,
                    def_id,
                    args,
                    receiver: None,
                };
                self.each(|collector, cx| collector.call(cx, &call));
                if blocking::is_blocking_offload(self.tcx, def_id, self.models) {
                    offload = Offload::Thread;
                }
            }
            let result = access::result(self.tcx, self.scope().typeck_of(expr.hir_id), expr.hir_id);
            self.reference(
                callee.span,
                res,
                Naming::Named,
                WireAccess::Work,
                Some(result),
            );
            self.walk_qpath_args(qpath);
        } else {
            self.visit_expr(callee);
        }
        self.call_args(args, offload);
    }

    fn method_call_expr(
        &mut self,
        expr: &'tcx Expr<'tcx>,
        segment: &'tcx hir::PathSegment<'tcx>,
        receiver: &'tcx Expr<'tcx>,
        args: &'tcx [Expr<'tcx>],
        span: Span,
    ) {
        let mut offload = Offload::None;
        if let Some(typeck) = self.scope().typeck_of(expr.hir_id)
            && let Some(def_id) = typeck.type_dependent_def_id(expr.hir_id)
        {
            let call = Call {
                span,
                expr,
                def_id,
                args,
                receiver: Some(typeck.expr_ty_adjusted(receiver)),
            };
            self.each(|collector, cx| collector.call(cx, &call));
            if blocking::is_blocking_offload(self.tcx, def_id, self.models) {
                offload = Offload::Thread;
            } else if blocking::is_io_pool_spawn(self.tcx, def_id, typeck.expr_ty(receiver)) {
                offload = Offload::IoPool;
            }
            let access =
                access::method_call(self.tcx, Some(def_id), segment.ident.as_str(), args.len());
            let mut result = access::result(self.tcx, Some(typeck), expr.hir_id);
            let returned = types::peel_refs(typeck.expr_ty(expr));
            if matches!(result, WireAccess::SharedBorrow | WireAccess::MethodCall)
                && self.queries.reached_shared(self.tcx, typeck, receiver)
                && !self.queries.has_interior_mutability(
                    self.tcx,
                    typeck.hir_owner.def_id.to_def_id(),
                    returned,
                )
            {
                result = WireAccess::CopyOrRead;
            }
            let res = Res::Def(self.tcx.def_kind(def_id), def_id);
            self.reference(span, res, Naming::Named, access, Some(result));
        }
        if let Some(args) = segment.args {
            self.walk_args(args);
        }
        self.visit_expr(receiver);
        self.call_args(args, offload);
    }
}

/// Where the arguments of a call run.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Offload {
    None,
    Thread,
    IoPool,
}

impl<'tcx> Visitor<'tcx> for Walker<'_, 'tcx> {
    /// An item nested in a body. Outside generated code only those with code of their own
    /// are walked; they run in the scope of the body around them (see [`Walker::item`]).
    fn visit_nested_item(&mut self, id: hir::ItemId) {
        let item = self.tcx.hir_item(id);
        if self.scan.synthetic.contains(&item.owner_id.def_id) {
            return;
        }
        if self.scope().generated
            || matches!(
                item.kind,
                ItemKind::Fn { .. }
                    | ItemKind::Const(..)
                    | ItemKind::Static(..)
                    | ItemKind::Impl(_)
            )
        {
            self.item(item);
        }
    }

    fn visit_nested_body(&mut self, id: BodyId) {
        self.body(self.tcx.hir_body_owner_def_id(id), id);
    }

    fn visit_ty(&mut self, ty: &'tcx hir::Ty<'tcx, hir::AmbigArg>) {
        if let TyKind::Path(qpath) = &ty.kind {
            let res = self.resolve_qpath(qpath, ty.hir_id);
            self.reference(ty.span, res, Naming::Named, WireAccess::CopyOrRead, None);
            self.walk_qpath_args(qpath);
            return;
        }
        intravisit::walk_ty(self, ty);
    }

    fn visit_trait_ref(&mut self, trait_ref: &'tcx TraitRef<'tcx>) {
        let path = trait_ref.path;
        self.reference(
            path.span,
            path.res,
            Naming::Unnamed,
            WireAccess::CopyOrRead,
            None,
        );
        for segment in path.segments {
            if let Some(args) = segment.args {
                self.walk_args(args);
            }
        }
    }

    fn visit_pat(&mut self, pat: &'tcx Pat<'tcx>) {
        self.each(|collector, cx| collector.pat(cx, pat));
        match &pat.kind {
            PatKind::Expr(pat_expr) => {
                if let PatExprKind::Path(qpath) = &pat_expr.kind {
                    let res = self.resolve_qpath(qpath, pat_expr.hir_id);
                    self.reference(
                        pat_expr.span,
                        res,
                        Naming::Unnamed,
                        WireAccess::CopyOrRead,
                        None,
                    );
                    self.walk_qpath_args(qpath);
                    return;
                }
            }
            PatKind::TupleStruct(qpath, subpats, _) => {
                let res = self.resolve_qpath(qpath, pat.hir_id);
                self.reference(pat.span, res, Naming::Named, WireAccess::CopyOrRead, None);
                self.walk_qpath_args(qpath);
                for subpat in *subpats {
                    self.visit_pat(subpat);
                }
                return;
            }
            PatKind::Struct(qpath, fields, _) => {
                let res = self.resolve_qpath(qpath, pat.hir_id);
                self.reference(pat.span, res, Naming::Named, WireAccess::CopyOrRead, None);
                self.walk_qpath_args(qpath);
                for field in *fields {
                    if let Some(field_did) = self.struct_field(res, field.hir_id) {
                        let access = access::pattern_field(field.pat);
                        self.field_reference(field.ident.span, field_did, access);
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
        match stmt.kind {
            hir::StmtKind::Let(local) => {
                let (gated, cfg_features) = scan::hir_cfg_gate(self.tcx, local.hir_id);
                self.gated_scope(gated, cfg_features, |walker| {
                    walker.each(|collector, cx| collector.stmt(cx, stmt));
                    intravisit::walk_stmt(walker, stmt);
                });
            }
            hir::StmtKind::Expr(expr) | hir::StmtKind::Semi(expr) => {
                let (stmt_gated, mut features) = scan::hir_cfg_gate(self.tcx, stmt.hir_id);
                let (expr_gated, expr_features) = scan::hir_cfg_gate(self.tcx, expr.hir_id);
                if !expr_features.is_empty() {
                    features.extend(expr_features);
                    features.sort();
                    features.dedup();
                }
                self.gated_scope(stmt_gated || expr_gated, features, |walker| {
                    walker.each(|collector, cx| collector.stmt(cx, stmt));
                    if let Some(inner) = access::peel_try_or_await(expr) {
                        walker.visit_expr(inner);
                    } else {
                        walker.visit_expr_inner(expr);
                    }
                });
            }
            hir::StmtKind::Item(_) => {
                let (gated, cfg_features) = scan::hir_cfg_gate(self.tcx, stmt.hir_id);
                self.gated_scope(gated, cfg_features, |walker| {
                    walker.each(|collector, cx| collector.stmt(cx, stmt));
                    intravisit::walk_stmt(walker, stmt);
                });
            }
        }
    }

    fn visit_arm(&mut self, arm: &'tcx hir::Arm<'tcx>) {
        let (gated, cfg_features) = scan::hir_cfg_gate(self.tcx, arm.hir_id);
        self.gated_scope(gated, cfg_features, |walker| {
            intravisit::walk_arm(walker, arm);
        });
    }

    fn visit_expr(&mut self, expr: &'tcx Expr<'tcx>) {
        // `x?` and `x.await` are walked as `x`: the calls they desugar to are not the user's.
        if let Some(inner) = access::peel_try_or_await(expr) {
            self.visit_expr(inner);
            return;
        }
        let (gated, cfg_features) = scan::hir_cfg_gate(self.tcx, expr.hir_id);
        self.gated_scope(gated, cfg_features, |walker| walker.visit_expr_inner(expr));
    }
}

impl<'tcx> Walker<'_, 'tcx> {
    fn gated_scope(
        &mut self,
        debug_only: bool,
        cfg_features: Vec<String>,
        walk: impl FnOnce(&mut Self),
    ) {
        let need_debug = debug_only && !self.scope().debug_only;
        let has_new_feature = cfg_features
            .iter()
            .any(|feature| !self.scope().cfg_features.contains(feature));
        if !need_debug && !has_new_feature {
            walk(self);
            return;
        }
        let mut merged = self.scope().cfg_features.clone();
        if has_new_feature {
            merged.extend(cfg_features);
            merged.sort();
            merged.dedup();
        }
        let scope = Scope {
            debug_only: self.scope().debug_only || debug_only,
            cfg_features: merged,
            ..self.scope().clone()
        };
        self.within(scope, walk);
    }

    fn debug_scope(&mut self, walk: impl FnOnce(&mut Self)) {
        if self.scope().debug_only {
            walk(self);
        } else {
            let scope = Scope {
                debug_only: true,
                ..self.scope().clone()
            };
            self.within(scope, walk);
        }
    }

    fn visit_expr_inner(&mut self, expr: &'tcx Expr<'tcx>) {
        self.each(|collector, cx| collector.expr(cx, expr));
        match &expr.kind {
            ExprKind::If(cond, then, otherwise)
                if panics::is_debug_condition(self.tcx, cond) || panics::is_literal_false(cond) =>
            {
                self.visit_expr(cond);
                self.debug_scope(|walker| walker.visit_expr(then));
                if let Some(otherwise) = otherwise {
                    self.visit_expr(otherwise);
                }
            }
            ExprKind::Closure(closure) if blocking::is_async_closure(closure.kind) => {
                let scope = Scope {
                    in_async: !self.scope().in_io_pool,
                    in_offload: self.scope().in_io_pool,
                    in_io_pool: false,
                    ..self.scope().clone()
                };
                self.within(scope, |walker| intravisit::walk_expr(walker, expr));
            }
            ExprKind::Call(callee, args) => self.call_expr(expr, callee, args),
            ExprKind::MethodCall(segment, receiver, args, span) => {
                self.method_call_expr(expr, segment, receiver, args, *span);
            }
            ExprKind::Path(qpath) => {
                let res = self.resolve_qpath(qpath, expr.hir_id);
                self.reference(expr.span, res, Naming::Named, WireAccess::CopyOrRead, None);
                self.walk_qpath_args(qpath);
            }
            ExprKind::Field(base, ident) => {
                if let Some(typeck) = self.scope().typeck_of(expr.hir_id)
                    && let ty::Adt(adt, _) = types::peel_refs(typeck.expr_ty_adjusted(base)).kind()
                    && !adt.is_enum()
                    && let Some(field) = adt
                        .non_enum_variant()
                        .fields
                        .get(typeck.field_index(expr.hir_id))
                {
                    let mut access = access::place(self.tcx, Some(typeck), expr.hir_id)
                        .unwrap_or(WireAccess::CopyOrRead);
                    let owner = typeck.hir_owner.def_id.to_def_id();
                    let field_ty = typeck.expr_ty(expr);
                    let reached_shared = self.queries.reached_shared(self.tcx, typeck, base);
                    let read_only = match access {
                        WireAccess::SharedBorrow => true,
                        WireAccess::MethodCall => {
                            reached_shared
                                || access::place_method_takes_shared_self(
                                    self.tcx,
                                    typeck,
                                    expr.hir_id,
                                )
                        }
                        WireAccess::CopyOrRead | WireAccess::Work => false,
                    };
                    let via_shared_or_copy = reached_shared
                        || matches!(base.kind, ExprKind::Field(..))
                        || self
                            .queries
                            .is_copy_or_shared_ref(self.tcx, owner, field_ty);
                    if read_only
                        && via_shared_or_copy
                        && !self
                            .queries
                            .has_interior_mutability(self.tcx, owner, field_ty)
                    {
                        access = WireAccess::CopyOrRead;
                    }
                    self.field_reference(ident.span, field.did, access);
                }
                self.visit_expr(base);
            }
            ExprKind::Struct(qpath, fields, tail) => {
                let res = self.resolve_qpath(qpath, expr.hir_id);
                self.reference(expr.span, res, Naming::Named, WireAccess::CopyOrRead, None);
                self.walk_qpath_args(qpath);
                for field in *fields {
                    if let Some(field_did) = self.struct_field(res, field.hir_id) {
                        self.field_reference(field.ident.span, field_did, WireAccess::CopyOrRead);
                    }
                    self.visit_expr(field.expr);
                }
                if let hir::StructTailExpr::Base(base) = tail {
                    self.visit_expr(base);
                }
            }
            _ => intravisit::walk_expr(self, expr),
        }
    }
}
