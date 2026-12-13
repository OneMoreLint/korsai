//! Facts for `pass-through-layer`: every production inherent method and free function, its
//! visibility, and the workspace function its body only forwards to.
//!
//! The forwarder facts of `body.rs` stop at `async fn`, `?` and `.await`; the service and
//! repository layers this rule looks for are mostly written that way, so this module reads
//! bodies itself.

use std::collections::{BTreeMap, HashSet};
use std::path::Path;

use rustc_attr_ir::LangItem;
use rustc_hir::def::{CtorKind, CtorOf, DefKind, Res};
use rustc_hir::def_id::{DefId, LocalDefId};
use rustc_hir::{
    self as hir, Body, ClosureKind, CoroutineDesugaring, CoroutineKind, Expr, ExprKind, ItemKind,
    MatchSource, PatKind, QPath, StmtKind, UnOp,
};
use rustc_middle::ty::{self, TyCtxt, TypeckResults};
use rustc_span::Span;

use korsai::wire::{
    CanonicalKey, CrateFacts, RawLayerFn, RawLayerType, Role, TargetInfo, WireLayer, WorkspacePlan,
};

use crate::errors;
use crate::files::{file_name_to_path, relative_path};
use crate::keys::KeyBuilder;
use crate::paths;

/// Lock methods whose guard a forwarder may call through: `self.repo.lock().await.get(id)`.
const LOCKS: [&str; 13] = [
    "std::sync::Mutex::lock",
    "std::sync::RwLock::read",
    "std::sync::RwLock::write",
    "tokio::sync::Mutex::lock",
    "tokio::sync::RwLock::read",
    "tokio::sync::RwLock::write",
    "lock_api::Mutex::lock",
    "lock_api::RwLock::read",
    "lock_api::RwLock::write",
    "futures_util::lock::Mutex::lock",
    "async_lock::Mutex::lock",
    "async_lock::RwLock::read",
    "async_lock::RwLock::write",
];

/// Adds this unit's layer functions and their types to `facts` (production units only).
pub fn extract(
    tcx: TyCtxt<'_>,
    plan: &WorkspacePlan,
    target: &TargetInfo,
    is_test_harness: bool,
    facts: &mut CrateFacts,
) {
    if target.role != Role::Normal || is_test_harness {
        return;
    }
    let keys = KeyBuilder::new(tcx, plan, target);
    let ws_root = Path::new(&plan.workspace_root);
    let derefs = deref_types(tcx);
    let mut types: BTreeMap<CanonicalKey, RawLayerType> = BTreeMap::new();
    for owner in tcx.hir_crate_items(()).body_owners() {
        let Some((layer, adt)) = own_layer(tcx, &keys, owner) else {
            continue;
        };
        let span = tcx
            .def_ident_span(owner)
            .unwrap_or_else(|| tcx.def_span(owner));
        if span.from_expansion() || tcx.def_span(owner).from_expansion() || is_ffi(tcx, owner, span)
        {
            continue;
        }
        let Some(item) = keys.key_for_def(owner.to_def_id()) else {
            continue;
        };
        if let (WireLayer::Type(key), Some(adt)) = (&layer, adt)
            && !types.contains_key(key)
        {
            let at = tcx.def_ident_span(adt).unwrap_or_else(|| tcx.def_span(adt));
            let (file, line, column) = span_location(tcx, ws_root, at);
            let def = tcx.adt_def(adt);
            types.insert(
                key.clone(),
                RawLayerType {
                    key: key.clone(),
                    file,
                    line,
                    column,
                    newtype: def.is_struct()
                        && def.non_enum_variant().ctor_kind() == Some(CtorKind::Fn)
                        && def.non_enum_variant().fields.len() == 1,
                    deref: derefs.contains(&adt),
                },
            );
        }
        let (file, line, column) = span_location(tcx, ws_root, span);
        let reader = Reader {
            tcx,
            keys: &keys,
            typeck: tcx.typeck(owner),
            params: Vec::new(),
        };
        let target = reader
            .forwards_to(tcx.hir_body_owned_by(owner))
            .filter(|&callee| callee != owner.to_def_id())
            .and_then(|callee| Some((keys.key_for_def(callee)?, target_layer(tcx, &keys, callee)?)))
            .filter(|(_, target)| *target != layer);
        facts.layer_fns.push(RawLayerFn {
            item,
            layer,
            visible: visible(tcx, owner),
            exported: tcx.effective_visibilities(()).is_reachable(owner),
            constructor: adt.is_some_and(|adt| is_constructor(tcx, owner, adt)),
            target,
            file,
            line,
            column,
        });
    }
    facts.layer_types = types.into_values().collect();
}

/// The layer of a function defined here: its inherent impl's self type, or its module.
fn own_layer(
    tcx: TyCtxt<'_>,
    keys: &KeyBuilder<'_, '_>,
    owner: LocalDefId,
) -> Option<(WireLayer, Option<DefId>)> {
    let parent = tcx.opt_local_parent(owner)?;
    match tcx.def_kind(owner) {
        DefKind::Fn if tcx.def_kind(parent) == DefKind::Mod => {
            let did = owner.to_def_id();
            let package = keys.package_for_def(did)?;
            Some((
                WireLayer::Module {
                    package,
                    path: keys.module_path(did),
                },
                None,
            ))
        }
        DefKind::AssocFn if matches!(tcx.def_kind(parent), DefKind::Impl { of_trait: false }) => {
            let self_ty = tcx
                .type_of(parent.to_def_id())
                .instantiate_identity()
                .skip_normalization();
            let ty::Adt(adt, _) = self_ty.kind() else {
                return None;
            };
            Some((
                WireLayer::Type(keys.key_for_def(adt.did())?),
                Some(adt.did()),
            ))
        }
        _ => None,
    }
}

/// The layer a forwarding target belongs to: its trait, its inherent impl's type, or its module.
fn target_layer(tcx: TyCtxt<'_>, keys: &KeyBuilder<'_, '_>, callee: DefId) -> Option<WireLayer> {
    if !keys.is_workspace_def(callee) {
        return None;
    }
    let parent = tcx.opt_parent(callee)?;
    match (tcx.def_kind(callee), tcx.def_kind(parent)) {
        (DefKind::Fn, DefKind::Mod) => Some(WireLayer::Module {
            package: keys.package_for_def(callee)?,
            path: keys.module_path(callee),
        }),
        (DefKind::AssocFn, DefKind::Trait) => Some(WireLayer::Trait(keys.key_for_def(parent)?)),
        (DefKind::AssocFn, DefKind::Impl { .. }) => {
            let self_ty = tcx
                .type_of(parent)
                .instantiate_identity()
                .skip_normalization();
            match self_ty.kind() {
                ty::Adt(adt, _) => Some(WireLayer::Type(keys.key_for_def(adt.did())?)),
                _ => None,
            }
        }
        _ => None,
    }
}

/// An associated function without `self` that returns `Self`, `Result<Self, _>` or
/// `Option<Self>`: it builds the layer rather than forwarding through it.
fn is_constructor(tcx: TyCtxt<'_>, owner: LocalDefId, adt: DefId) -> bool {
    if tcx.associated_item(owner.to_def_id()).is_method() {
        return false;
    }
    let sig = tcx
        .fn_sig(owner)
        .instantiate_identity()
        .skip_normalization()
        .skip_binder();
    let mut output = sig.output();
    loop {
        let ty::Adt(def, args) = output.kind() else {
            return false;
        };
        if def.did() == adt {
            return true;
        }
        let wrapper = [rustc_span::sym::Result, rustc_span::sym::Option]
            .into_iter()
            .any(|name| tcx.is_diagnostic_item(name, def.did()));
        match args.types().next() {
            Some(inner) if wrapper => output = inner,
            _ => return false,
        }
    }
}

/// Local types with a `Deref` or `DerefMut` impl.
fn deref_types(tcx: TyCtxt<'_>) -> HashSet<DefId> {
    let lang = tcx.lang_items();
    let wanted = [lang.deref_trait(), lang.deref_mut_trait()];
    let mut found = HashSet::new();
    for item_id in tcx.hir_crate_items(()).free_items() {
        let item = tcx.hir_item(item_id);
        if !matches!(
            item.kind,
            ItemKind::Impl(hir::Impl {
                of_trait: Some(_),
                ..
            })
        ) {
            continue;
        }
        let impl_did = item.owner_id.def_id.to_def_id();
        let Some(trait_ref) = tcx.impl_opt_trait_ref(impl_did) else {
            continue;
        };
        let trait_did = trait_ref.instantiate_identity().skip_normalization().def_id;
        if !wanted.contains(&Some(trait_did)) {
            continue;
        }
        let self_ty = tcx
            .type_of(impl_did)
            .instantiate_identity()
            .skip_normalization();
        if let ty::Adt(adt, _) = self_ty.kind() {
            found.insert(adt.did());
        }
    }
    found
}

/// Whether the function can be named outside the module that defines it.
fn visible(tcx: TyCtxt<'_>, owner: LocalDefId) -> bool {
    match tcx.visibility(owner.to_def_id()) {
        ty::Visibility::Public => true,
        ty::Visibility::Restricted(module) => {
            module.to_def_id() != tcx.parent_module_from_def_id(owner).to_def_id()
        }
    }
}

fn is_ffi(tcx: TyCtxt<'_>, owner: LocalDefId, span: Span) -> bool {
    let extern_abi = tcx
        .hir_node_by_def_id(owner)
        .fn_sig()
        .is_some_and(|sig| sig.header.abi != rustc_abi::ExternAbi::Rust);
    errors::is_entry_or_ffi(
        tcx,
        owner,
        extern_abi,
        tcx.item_name(owner.to_def_id()).as_str(),
        span,
    )
}

fn span_location(tcx: TyCtxt<'_>, ws_root: &Path, span: Span) -> (Option<String>, u32, u32) {
    let span = if span.from_expansion() {
        span.source_callsite()
    } else {
        span
    };
    let loc = tcx.sess.source_map().lookup_char_pos(span.lo());
    let file = file_name_to_path(&loc.file.name).and_then(|abs| relative_path(ws_root, &abs));
    let line = u32::try_from(loc.line).unwrap_or(u32::MAX).max(1);
    let column = u32::try_from(loc.col_display + 1).unwrap_or(u32::MAX);
    (file, line, column)
}

struct Reader<'a, 'tcx> {
    tcx: TyCtxt<'tcx>,
    keys: &'a KeyBuilder<'a, 'tcx>,
    typeck: &'tcx TypeckResults<'tcx>,
    params: Vec<String>,
}

impl<'tcx> Reader<'_, 'tcx> {
    /// The function a body only forwards to, passing its parameters (or `self`) unchanged:
    /// `self.repo.get_user(id)`, `self.repo.get_user(id).await?`, `Ok(store::load(path)?)`.
    fn forwards_to(mut self, body: &'tcx Body<'tcx>) -> Option<DefId> {
        self.params = body
            .params
            .iter()
            .filter_map(|param| match param.pat.kind {
                PatKind::Binding(_, _, ident, None) => Some(ident.as_str().to_owned()),
                _ => None,
            })
            .collect();
        let mut value = body.value;
        if let ExprKind::Closure(closure) = value.kind
            && matches!(
                closure.kind,
                ClosureKind::Coroutine(CoroutineKind::Desugared(CoroutineDesugaring::Async, _))
            )
        {
            // `async fn`: the coroutine re-binds every parameter, then runs the written block.
            value = self.tcx.hir_body(closure.body).value;
            let ExprKind::Block(block, _) = value.kind else {
                return None;
            };
            value = peel_drop_temps(block.expr?);
        }
        let call = self.returned_call(self.returned(value)?)?;
        self.callee(call)
    }

    /// The one expression a block returns; `let x = <expr>; Ok(x)` returns `<expr>`.
    fn returned(&self, expr: &'tcx Expr<'tcx>) -> Option<&'tcx Expr<'tcx>> {
        let ExprKind::Block(block, _) = expr.kind else {
            return Some(expr);
        };
        match (block.stmts, block.expr) {
            ([], Some(tail)) => self.returned(tail),
            ([stmt], None) => match stmt.kind {
                StmtKind::Expr(inner) | StmtKind::Semi(inner) => self.returned(inner),
                StmtKind::Let(_) | StmtKind::Item(_) => None,
            },
            ([stmt], Some(tail)) => {
                let StmtKind::Let(local) = stmt.kind else {
                    return None;
                };
                let PatKind::Binding(_, _, ident, None) = local.pat.kind else {
                    return None;
                };
                let init = local.init?;
                let mut tail = tail;
                loop {
                    tail = peel_drop_temps(tail);
                    match tail.kind {
                        ExprKind::Call(callee, [inner]) if self.is_wrapping_ctor(callee) => {
                            tail = inner;
                        }
                        ExprKind::MethodCall(_, receiver, [], _)
                            if self.is_std_method(tail, &["into"]) =>
                        {
                            tail = receiver;
                        }
                        _ => break,
                    }
                }
                (single_name(tail) == Some(ident.as_str())).then_some(init)
            }
            _ => None,
        }
    }

    /// Peels what only passes the call's result back: `?`, `.await`, `Ok(..)`, `Some(..)`,
    /// `.into()` and `.map_err(path)`.
    fn returned_call(&self, mut expr: &'tcx Expr<'tcx>) -> Option<&'tcx Expr<'tcx>> {
        loop {
            expr = peel_drop_temps(expr);
            if let ExprKind::Ret(Some(inner)) = expr.kind {
                expr = inner;
                continue;
            }
            if let Some(inner) = peel_try_or_await(expr) {
                expr = inner;
                continue;
            }
            match expr.kind {
                ExprKind::Call(callee, [inner]) if self.is_wrapping_ctor(callee) => expr = inner,
                ExprKind::MethodCall(_, receiver, [], _) if self.is_std_method(expr, &["into"]) => {
                    expr = receiver;
                }
                ExprKind::MethodCall(_, receiver, [arg], _)
                    if self.is_std_method(expr, &["map_err"])
                        && matches!(arg.kind, ExprKind::Path(_)) =>
                {
                    expr = receiver;
                }
                ExprKind::Call(..) | ExprKind::MethodCall(..) => return Some(expr),
                _ => return None,
            }
        }
    }

    fn callee(&self, call: &'tcx Expr<'tcx>) -> Option<DefId> {
        match call.kind {
            ExprKind::MethodCall(_, receiver, args, _) => {
                let receiver = self.peel_guard(receiver);
                if !self.is_self_path(receiver) && !self.is_param(receiver) {
                    return None;
                }
                if !args.iter().all(|arg| self.is_passed(arg)) {
                    return None;
                }
                self.typeck.type_dependent_def_id(call.hir_id)
            }
            ExprKind::Call(callee, args) => {
                if !args.iter().all(|arg| self.is_passed(arg)) {
                    return None;
                }
                let ExprKind::Path(ref qpath) = callee.kind else {
                    return None;
                };
                match self.typeck.qpath_res(qpath, callee.hir_id) {
                    Res::Def(DefKind::Fn | DefKind::AssocFn, did) => Some(did),
                    _ => None,
                }
            }
            _ => None,
        }
    }

    /// The lock a receiver goes through, peeled: `self.repo.lock().await`,
    /// `self.repo.read().unwrap()` and `self.repo.write().expect("..")` give `self.repo`.
    fn peel_guard(&self, receiver: &'tcx Expr<'tcx>) -> &'tcx Expr<'tcx> {
        let mut expr = peel_drop_temps(receiver);
        loop {
            if let Some(inner) = peel_try_or_await(expr) {
                expr = peel_drop_temps(inner);
                continue;
            }
            match expr.kind {
                ExprKind::MethodCall(_, inner, args, _)
                    if args.len() <= 1 && self.is_std_method(expr, &["unwrap", "expect"]) =>
                {
                    expr = peel_drop_temps(inner);
                }
                ExprKind::MethodCall(_, lock, [], _) if self.is_lock(expr) => return lock,
                _ => return receiver,
            }
        }
    }

    fn is_lock(&self, call: &Expr<'_>) -> bool {
        self.typeck
            .type_dependent_def_id(call.hir_id)
            .is_some_and(|did| paths::lookup(self.tcx, did, &LOCKS, |path| path).is_some())
    }

    /// An argument that hands on a parameter, `self`, or a field of either unchanged.
    fn is_passed(&self, expr: &'tcx Expr<'tcx>) -> bool {
        let mut expr = self.peel_arg(expr);
        while let ExprKind::Field(base, _) = expr.kind {
            expr = self.peel_arg(base);
        }
        self.is_param(expr) || single_name(expr) == Some("self")
    }

    fn peel_arg(&self, mut expr: &'tcx Expr<'tcx>) -> &'tcx Expr<'tcx> {
        loop {
            match expr.kind {
                ExprKind::AddrOf(_, _, inner) | ExprKind::Unary(UnOp::Deref, inner) => expr = inner,
                ExprKind::MethodCall(_, receiver, [], _)
                    if self.is_std_method(
                        expr,
                        &["clone", "into", "as_ref", "as_str", "as_deref", "to_owned"],
                    ) =>
                {
                    expr = receiver;
                }
                _ => return expr,
            }
        }
    }

    /// `self`, or a chain of field projections on it (`self.repo`, `self.inner.store`).
    fn is_self_path(&self, expr: &'tcx Expr<'tcx>) -> bool {
        let mut expr = self.peel_arg(expr);
        while let ExprKind::Field(base, _) = expr.kind {
            expr = self.peel_arg(base);
        }
        single_name(expr) == Some("self")
    }

    fn is_param(&self, expr: &Expr<'_>) -> bool {
        single_name(expr)
            .is_some_and(|name| name != "self" && self.params.iter().any(|p| p == name))
    }

    fn is_std_method(&self, call: &Expr<'_>, names: &[&str]) -> bool {
        self.typeck
            .type_dependent_def_id(call.hir_id)
            .is_some_and(|did| {
                matches!(
                    self.tcx.crate_name(did.krate).as_str(),
                    "core" | "alloc" | "std"
                ) && names.contains(&self.tcx.item_name(did).as_str())
            })
    }

    fn is_wrapping_ctor(&self, callee: &Expr<'_>) -> bool {
        let ExprKind::Path(ref qpath) = callee.kind else {
            return false;
        };
        let Res::Def(DefKind::Ctor(CtorOf::Variant, _), ctor) =
            self.typeck.qpath_res(qpath, callee.hir_id)
        else {
            return false;
        };
        let variant = self.tcx.parent(ctor);
        [LangItem::ResultOk, LangItem::OptionSome]
            .into_iter()
            .any(|item| self.tcx.is_lang_item(variant, item) || self.tcx.is_lang_item(ctor, item))
            && self.keys.package_for_def(ctor).is_none()
    }
}

fn peel_drop_temps<'tcx>(mut expr: &'tcx Expr<'tcx>) -> &'tcx Expr<'tcx> {
    while let ExprKind::DropTemps(inner) = expr.kind {
        expr = inner;
    }
    expr
}

fn peel_try_or_await<'tcx>(expr: &'tcx Expr<'tcx>) -> Option<&'tcx Expr<'tcx>> {
    let ExprKind::Match(scrutinee, _, MatchSource::TryDesugar(_) | MatchSource::AwaitDesugar) =
        expr.kind
    else {
        return None;
    };
    match scrutinee.kind {
        ExprKind::Call(_, [arg]) => Some(arg),
        _ => Some(scrutinee),
    }
}

fn single_name<'a>(expr: &'a Expr<'a>) -> Option<&'a str> {
    let ExprKind::Path(QPath::Resolved(None, path)) = expr.kind else {
        return None;
    };
    match path.segments {
        [only] => Some(only.ident.as_str()),
        _ => None,
    }
}
