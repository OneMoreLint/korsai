//! Facts for `inert-config-field`: fields that a derived `serde::Deserialize` or clap parser
//! fills in, every read of a workspace field outside derive-generated code, and the types that
//! production code deserializes or serializes.

use std::collections::btree_map::Entry;
use std::collections::{BTreeMap, BTreeSet, HashMap};

use rustc_ast::tokenstream::TokenTree;
use rustc_attr_ir::{AttrArgs, Attribute, AttributeKind};
use rustc_hir::def::{CtorKind, DefKind, Res};
use rustc_hir::def_id::{DefId, LocalDefId};
use rustc_hir::intravisit::{self, Visitor};
use rustc_hir::{Expr, ExprKind, ItemKind, Node, Param, Pat, PatKind};
use rustc_middle::ty::{self, Ty, TyCtxt, TypeckResults};
use rustc_span::{ExpnKind, MacroKind, Span};

use korsai::models::schema::ActiveModels;
use korsai::wire::{
    CanonicalKey, ConfigFieldFlags, ConfigSource, CrateFacts, RawConfigField, RawConfigUse,
    RawFieldRead,
};

use crate::attrs::{self, DeadCodeSuppression};
use crate::files::FilePathCache;
use crate::keys::KeyBuilder;
use crate::paths;

/// Adds this unit's config fields, field reads and config uses to `facts`.
pub fn extract<'tcx>(
    tcx: TyCtxt<'tcx>,
    keys: &KeyBuilder<'_, 'tcx>,
    models: &ActiveModels,
    paths: &FilePathCache,
    production: bool,
    facts: &mut CrateFacts,
) {
    if production {
        facts.config_fields = config_fields(tcx, keys, models, paths);
    }
    let mut state = State {
        tcx,
        keys,
        models,
        paths,
        production,
        reads: BTreeMap::new(),
        uses: BTreeSet::new(),
        callee_has_config_bound: HashMap::new(),
    };
    for owner in tcx.hir_body_owners() {
        if in_derived_code(tcx, owner) || !tcx.has_typeck_results(owner) {
            continue;
        }
        let body = tcx.hir_body_owned_by(owner);
        let mut walker = BodyWalker {
            state: &mut state,
            typeck: tcx.typeck(owner),
        };
        walker.visit_body(body);
    }
    facts.field_reads = state
        .reads
        .into_iter()
        .map(|(field, (file, line, column))| RawFieldRead {
            field,
            file,
            line,
            column,
            test: !production,
        })
        .collect();
    facts.config_uses = state.uses.into_iter().collect();
}

/// Crates whose deserializing functions read configuration (files, the environment), as
/// opposed to `serde_json`/`reqwest`, which mostly read protocol messages.
const DEFAULT_CONFIG_CRATES: [&str; 9] = [
    "config",
    "confy",
    "envy",
    "figment",
    "json5",
    "ron",
    "serde_env",
    "serde_ini",
    "twelf",
];

/// Fallback handler parameter types not covered by a dedicated crate preset.
const DEFAULT_EXTRACTORS: [&str; 2] = [
    "rmcp::handler::server::wrapper::Parameters",
    "rmcp::handler::server::tool::Parameters",
];

#[derive(Clone, Copy, PartialEq, Eq)]
enum BoundDirection {
    Load,
    Output,
}

/// The config trait a derive implements, read off the trait's crate and name (or modeled CLI traits).
fn config_trait(tcx: TyCtxt<'_>, trait_did: DefId, models: &ActiveModels) -> Option<ConfigSource> {
    let krate = tcx.crate_name(trait_did.krate);
    let name = tcx.item_name(trait_did);
    if matches!(
        (krate.as_str(), name.as_str()),
        ("serde" | "serde_core", "Deserialize")
    ) {
        return Some(ConfigSource::Deserialize);
    }
    if paths::lookup_set(tcx, trait_did, &models.config.cli_traits).is_some() {
        return Some(ConfigSource::Clap);
    }
    None
}

/// Whether a bound on `trait_did` deserializes ([`BoundDirection::Load`]) or serializes
/// ([`BoundDirection::Output`]).
fn bound_direction(
    tcx: TyCtxt<'_>,
    trait_did: DefId,
    models: &ActiveModels,
) -> Option<BoundDirection> {
    if config_trait(tcx, trait_did, models).is_some() {
        return Some(BoundDirection::Load);
    }
    let krate = tcx.crate_name(trait_did.krate);
    let name = tcx.item_name(trait_did);
    match (krate.as_str(), name.as_str()) {
        ("serde" | "serde_core", "DeserializeOwned") => Some(BoundDirection::Load),
        ("serde" | "serde_core", "Serialize") => Some(BoundDirection::Output),
        _ => None,
    }
}

fn is_derive_span(span: Span) -> bool {
    span.from_expansion()
        && matches!(
            span.ctxt().outer_expn_data().kind,
            ExpnKind::Macro(MacroKind::Derive, _)
        )
}

fn is_derived(tcx: TyCtxt<'_>, def_id: LocalDefId) -> bool {
    is_derive_span(tcx.def_span(def_id))
        || tcx
            .hir_attrs(tcx.local_def_id_to_hir_id(def_id))
            .iter()
            .any(|attr| matches!(attr, Attribute::Parsed(AttributeKind::AutomaticallyDerived)))
}

/// Whether `owner` is (inside) a derive-generated item, such as serde's `impl Deserialize`.
fn in_derived_code(tcx: TyCtxt<'_>, owner: LocalDefId) -> bool {
    std::iter::successors(Some(owner), |&def_id| tcx.opt_local_parent(def_id))
        .any(|def_id| is_derived(tcx, def_id))
}

/// Workspace types whose config trait impl is derived in this crate.
fn derived_configs(tcx: TyCtxt<'_>, models: &ActiveModels) -> Vec<(LocalDefId, ConfigSource)> {
    let mut configs: Vec<(LocalDefId, ConfigSource)> = Vec::new();
    let mut index: HashMap<LocalDefId, usize> = HashMap::new();
    for item_id in tcx.hir_crate_items(()).free_items() {
        let item = tcx.hir_item(item_id);
        let ItemKind::Impl(imp) = &item.kind else {
            continue;
        };
        let impl_did = item.owner_id.def_id;
        if imp.of_trait.is_none() || !is_derived(tcx, impl_did) {
            continue;
        }
        let Some(trait_ref) = tcx.impl_opt_trait_ref(impl_did.to_def_id()) else {
            continue;
        };
        let trait_did = trait_ref.instantiate_identity().skip_normalization().def_id;
        let Some(source) = config_trait(tcx, trait_did, models) else {
            continue;
        };
        let self_ty = tcx
            .type_of(impl_did.to_def_id())
            .instantiate_identity()
            .skip_normalization();
        if let ty::Adt(adt, _) = self_ty.kind()
            && let Some(local) = adt.did().as_local()
        {
            if let Some(idx) = index.get(&local).copied() {
                configs[idx].1 = configs[idx].1.min(source);
            } else {
                index.insert(local, configs.len());
                configs.push((local, source));
            }
        }
    }
    configs
}

fn config_fields(
    tcx: TyCtxt<'_>,
    keys: &KeyBuilder<'_, '_>,
    models: &ActiveModels,
    paths: &FilePathCache,
) -> Vec<RawConfigField> {
    let mut fields = Vec::new();
    for (adt_local, source) in derived_configs(tcx, models) {
        let adt_did = adt_local.to_def_id();
        if tcx.def_span(adt_did).from_expansion() {
            continue;
        }
        let Some(owner) = keys.key_for_def(adt_did) else {
            continue;
        };
        let adt = tcx.adt_def(adt_did);
        let exported = tcx.effective_visibilities(()).is_reachable(adt_local);
        for variant in adt.variants() {
            if variant.ctor_kind() == Some(CtorKind::Fn) {
                continue;
            }
            let owner_name = if adt.is_enum() {
                format!("{}::{}", tcx.item_name(adt_did), variant.name)
            } else {
                tcx.item_name(adt_did).to_string()
            };
            for field in &variant.fields {
                let Some(field_local) = field.did.as_local() else {
                    continue;
                };
                let Some(key) = keys.key_for_def(field.did) else {
                    continue;
                };
                let Node::Field(def) = tcx.hir_node_by_def_id(field_local) else {
                    continue;
                };
                let (file, line, column) = paths.span_location(tcx, def.ident.span);
                let attrs = tcx.hir_attrs(def.hir_id);
                let ty = tcx
                    .type_of(field.did)
                    .instantiate_identity()
                    .skip_normalization();
                let mut flags = ConfigFieldFlags::EMPTY;
                flags.set(
                    ConfigFieldFlags::SKIPPED,
                    helper_flag(
                        attrs,
                        &["serde", "arg", "clap"],
                        &["skip", "skip_deserializing"],
                    ),
                );
                flags.set(
                    ConfigFieldFlags::FLATTEN,
                    helper_flag(attrs, &["serde", "command", "clap"], &["flatten"]),
                );
                flags.set(
                    ConfigFieldFlags::JUSTIFIED,
                    attrs::dead_code_suppression(tcx, field_local)
                        == DeadCodeSuppression::Justified,
                );
                flags.set(ConfigFieldFlags::EXPORTED, exported);
                fields.push(RawConfigField {
                    field: key,
                    owner: owner.clone(),
                    owner_name: owner_name.clone(),
                    source,
                    file,
                    line,
                    column,
                    flags,
                    nested: workspace_types(keys, ty),
                });
            }
        }
    }
    fields
}

/// Whether a derive helper attribute such as `#[serde(skip)]` names one of `flags` at its top level.
fn helper_flag(attrs: &[Attribute], helpers: &[&str], flags: &[&str]) -> bool {
    attrs.iter().any(|attr| {
        let Attribute::DeriveHelper(item) = attr else {
            return false;
        };
        let AttrArgs::Delimited(args) = &item.args else {
            return false;
        };
        matches!(&*item.path.segments, [helper] if helpers.contains(&helper.as_str()))
            && args.tokens.iter().any(|tree| match tree {
                TokenTree::Token(token, _) => token
                    .ident()
                    .is_some_and(|(ident, _)| flags.contains(&ident.as_str())),
                TokenTree::Delimited(..) => false,
            })
    })
}

/// Workspace structs and enums named anywhere in `ty`.
fn workspace_types(keys: &KeyBuilder<'_, '_>, ty: Ty<'_>) -> Vec<CanonicalKey> {
    let mut found = BTreeSet::new();
    for arg in ty.walk() {
        if let ty::GenericArgKind::Type(inner) = arg.kind()
            && let ty::Adt(adt, _) = inner.kind()
            && let Some(key) = keys.key_for_def(adt.did())
        {
            found.insert(key);
        }
    }
    found.into_iter().collect()
}

struct State<'a, 'tcx> {
    tcx: TyCtxt<'tcx>,
    keys: &'a KeyBuilder<'a, 'tcx>,
    models: &'a ActiveModels,
    paths: &'a FilePathCache,
    production: bool,
    reads: BTreeMap<CanonicalKey, (String, u32, u32)>,
    uses: BTreeSet<RawConfigUse>,
    callee_has_config_bound: HashMap<DefId, bool>,
}

impl State<'_, '_> {
    fn read(&mut self, field: DefId, span: Span) {
        if is_derive_span(span) {
            return;
        }
        let Some(key) = self.keys.key_for_def(field) else {
            return;
        };
        let (Some(file), line, column) = self.paths.span_location(self.tcx, span) else {
            return;
        };
        let at = (file, line, column);
        match self.reads.entry(key) {
            Entry::Occupied(mut entry) => {
                if at < *entry.get() {
                    *entry.get_mut() = at;
                }
            }
            Entry::Vacant(entry) => {
                entry.insert(at);
            }
        }
    }

    fn has_config_bound(&mut self, callee: DefId) -> bool {
        if let Some(&cached) = self.callee_has_config_bound.get(&callee) {
            return cached;
        }
        let preds = self.tcx.clauses_of(callee);
        let found = preds.clauses.iter().any(|&(clause, _)| {
            clause.as_trait_clause().is_some_and(|bound| {
                bound_direction(self.tcx, bound.skip_binder().def_id(), self.models).is_some()
            })
        }) || preds
            .parent
            .is_some_and(|parent| self.has_config_bound(parent));
        self.callee_has_config_bound.insert(callee, found);
        found
    }
}

struct BodyWalker<'a, 'b, 'tcx> {
    state: &'a mut State<'b, 'tcx>,
    typeck: &'tcx TypeckResults<'tcx>,
}

impl<'tcx> BodyWalker<'_, '_, 'tcx> {
    fn projection(&mut self, expr: &'tcx Expr<'tcx>, base: &'tcx Expr<'tcx>) {
        if matches!(
            self.state.tcx.parent_hir_node(expr.hir_id),
            Node::Expr(Expr {
                kind: ExprKind::Assign(lhs, ..),
                ..
            }) if lhs.hir_id == expr.hir_id
        ) {
            return;
        }
        let ty::Adt(adt, _) = self.typeck.expr_ty_adjusted(base).peel_refs().kind() else {
            return;
        };
        if adt.is_enum() {
            return;
        }
        let index = self.typeck.field_index(expr.hir_id);
        if let Some(field) = adt.non_enum_variant().fields.get(index) {
            self.state.read(field.did, expr.span);
        }
    }

    fn pattern(&mut self, pat: &'tcx Pat<'tcx>) {
        let PatKind::Struct(qpath, fields, _) = &pat.kind else {
            return;
        };
        let ty::Adt(adt, _) = self.typeck.pat_ty(pat).peel_refs().kind() else {
            return;
        };
        let res = self.typeck.qpath_res(qpath, pat.hir_id);
        if !matches!(
            res,
            Res::Def(
                DefKind::Struct | DefKind::Variant | DefKind::TyAlias | DefKind::Union,
                _
            ) | Res::SelfTyAlias { .. }
        ) {
            return;
        }
        let variant = adt.variant_of_res(res);
        for field in *fields {
            if matches!(field.pat.kind, PatKind::Wild) {
                continue;
            }
            let index = self.typeck.field_index(field.hir_id);
            if let Some(def) = variant.fields.get(index) {
                self.state.read(def.did, field.span);
            }
        }
    }

    /// Records a production call whose callee is bounded by a config or `Serialize` trait.
    fn call(&mut self, expr: &'tcx Expr<'tcx>) {
        let (callee, args_at) = match expr.kind {
            ExprKind::MethodCall(..) => {
                let Some(did) = self.typeck.type_dependent_def_id(expr.hir_id) else {
                    return;
                };
                (did, expr.hir_id)
            }
            ExprKind::Call(func, _) => {
                let ExprKind::Path(ref qpath) = func.kind else {
                    return;
                };
                let Res::Def(DefKind::Fn | DefKind::AssocFn, did) =
                    self.typeck.qpath_res(qpath, func.hir_id)
                else {
                    return;
                };
                (did, func.hir_id)
            }
            _ => return,
        };
        if !self.state.has_config_bound(callee) {
            return;
        }
        let Some(args) = self.typeck.node_args_opt(args_at) else {
            return;
        };
        let tcx = self.state.tcx;
        if args.len() != tcx.generics_of(callee).count() {
            return;
        }
        let callee_krate = tcx.crate_name(callee.krate);
        let config_crate = DEFAULT_CONFIG_CRATES.contains(&callee_krate.as_str())
            || self
                .state
                .models
                .config
                .config_crates
                .contains(callee_krate.as_str());
        let clauses = tcx.clauses_of(callee).instantiate(tcx, args);
        for clause in clauses.clauses {
            let Some(bound) = clause.skip_normalization().as_trait_clause() else {
                continue;
            };
            let bound = bound.skip_binder();
            let Some(direction) = bound_direction(tcx, bound.def_id(), self.state.models) else {
                continue;
            };
            for owner in workspace_types(self.state.keys, bound.self_ty()) {
                self.state.uses.insert(RawConfigUse {
                    owner,
                    output: direction == BoundDirection::Output,
                    config_crate,
                });
            }
        }
    }

    /// Records the types a handler parameter such as `Json<GlobalSettings>` or
    /// `Parameters<PulseArgs>` makes its framework deserialize.
    fn extractor(&mut self, param: &'tcx Param<'tcx>) {
        let tcx = self.state.tcx;
        for arg in self.typeck.pat_ty(param.pat).walk() {
            if let ty::GenericArgKind::Type(inner) = arg.kind()
                && let ty::Adt(adt, args) = inner.kind()
                && (paths::lookup(tcx, adt.did(), &DEFAULT_EXTRACTORS, |path| path).is_some()
                    || paths::lookup_set(tcx, adt.did(), &self.state.models.config.extractors)
                        .is_some())
            {
                for loaded in args
                    .types()
                    .flat_map(|ty| workspace_types(self.state.keys, ty))
                {
                    self.state.uses.insert(RawConfigUse {
                        owner: loaded,
                        output: false,
                        config_crate: false,
                    });
                }
            }
        }
    }
}

impl<'tcx> Visitor<'tcx> for BodyWalker<'_, '_, 'tcx> {
    fn visit_param(&mut self, param: &'tcx Param<'tcx>) {
        if self.state.production && self.typeck.hir_owner == param.hir_id.owner {
            self.extractor(param);
        }
        intravisit::walk_param(self, param);
    }

    fn visit_expr(&mut self, expr: &'tcx Expr<'tcx>) {
        if self.typeck.hir_owner == expr.hir_id.owner {
            if let ExprKind::Field(base, _) = expr.kind {
                self.projection(expr, base);
            }
            if self.state.production {
                self.call(expr);
            }
        }
        intravisit::walk_expr(self, expr);
    }

    fn visit_pat(&mut self, pat: &'tcx Pat<'tcx>) {
        if self.typeck.hir_owner == pat.hir_id.owner {
            self.pattern(pat);
        }
        intravisit::walk_pat(self, pat);
    }
}
