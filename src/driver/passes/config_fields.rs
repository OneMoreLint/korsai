//! Facts for `inert-config-field`: fields that a derived `serde::Deserialize` or clap parser
//! fills in, every read of a workspace field outside derive-generated code, and the types that
//! production code deserializes or serializes.

use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

use rustc_ast::tokenstream::TokenTree;
use rustc_attr_ir::{AttrArgs, Attribute, AttributeKind};
use rustc_hir::def::{DefKind, Res};
use rustc_hir::def_id::{DefId, LocalDefId};
use rustc_hir::intravisit::{self, Visitor};
use rustc_hir::{Expr, ExprKind, ItemKind, Node, Param, Pat, PatKind};
use rustc_middle::ty::{self, Ty, TyCtxt, TypeckResults};
use rustc_span::{ExpnKind, MacroKind, Span};

use korsai::wire::{
    CanonicalKey, ConfigSource, CrateFacts, RawConfigField, RawConfigUse, RawFieldRead, Role,
    TargetInfo, WorkspacePlan,
};

use crate::errors::{self, DeadCodeSuppression};
use crate::files::{file_name_to_path, relative_path};
use crate::keys::KeyBuilder;
use crate::{paths, types};

/// Adds this unit's config fields, field reads and config uses to `facts`.
pub fn extract(
    tcx: TyCtxt<'_>,
    plan: &WorkspacePlan,
    target: &TargetInfo,
    is_test_harness: bool,
    facts: &mut CrateFacts,
) {
    let keys = KeyBuilder::new(tcx, plan, target);
    let ws_root = Path::new(&plan.workspace_root);
    let production = target.role == Role::Normal && !is_test_harness;
    if production {
        facts.config_fields = config_fields(tcx, &keys, ws_root);
    }
    let mut walker = Walker {
        tcx,
        keys: &keys,
        ws_root,
        production,
        typeck: None,
        reads: BTreeMap::new(),
        uses: BTreeSet::new(),
    };
    for owner in tcx.hir_crate_items(()).body_owners() {
        if in_derived_code(tcx, owner) {
            continue;
        }
        let body = tcx.hir_body_owned_by(owner);
        walker.typeck = Some(tcx.typeck(owner));
        walker.visit_body(body);
    }
    facts.field_reads = walker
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
    facts.config_uses = walker.uses.into_iter().collect();
}

/// Crates whose deserializing functions read configuration (files, the environment), as
/// opposed to `serde_json`/`reqwest`, which mostly read protocol messages.
const CONFIG_CRATES: [&str; 13] = [
    "config", "confy", "envy", "figment", "json5", "ron", "serde_env", "serde_ini", "serde_yaml",
    "serde_yml", "toml", "toml_edit", "twelf",
];

/// Handler parameter types whose framework deserializes the request into their type argument:
/// axum's body, query and form extractors and rmcp's tool parameters.
const EXTRACTORS: [&str; 5] = [
    "axum::Json",
    "axum::Form",
    "axum::extract::Query",
    "rmcp::handler::server::wrapper::Parameters",
    "rmcp::handler::server::tool::Parameters",
];

/// The config trait a derive implements, read off the trait's crate and name.
fn config_trait(tcx: TyCtxt<'_>, trait_did: DefId) -> Option<ConfigSource> {
    let krate = tcx.crate_name(trait_did.krate);
    let name = tcx.item_name(trait_did);
    match (krate.as_str(), name.as_str()) {
        ("serde" | "serde_core", "Deserialize") => Some(ConfigSource::Deserialize),
        ("clap" | "clap_builder", "Parser" | "Args" | "Subcommand" | "FromArgMatches") => {
            Some(ConfigSource::Clap)
        }
        _ => None,
    }
}

/// Whether a bound on `trait_did` deserializes (`Some(false)`) or serializes (`Some(true)`).
fn bound_use(tcx: TyCtxt<'_>, trait_did: DefId) -> Option<bool> {
    if config_trait(tcx, trait_did).is_some() {
        return Some(false);
    }
    let krate = tcx.crate_name(trait_did.krate);
    let name = tcx.item_name(trait_did);
    match (krate.as_str(), name.as_str()) {
        ("serde" | "serde_core", "DeserializeOwned") => Some(false),
        ("serde" | "serde_core", "Serialize") => Some(true),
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
    let mut at = Some(owner);
    while let Some(def_id) = at {
        if is_derived(tcx, def_id) {
            return true;
        }
        at = tcx.opt_local_parent(def_id);
    }
    false
}

/// Workspace types whose config trait impl is derived in this crate.
fn derived_configs(tcx: TyCtxt<'_>) -> Vec<(LocalDefId, ConfigSource)> {
    let mut configs: Vec<(LocalDefId, ConfigSource)> = Vec::new();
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
        let Some(source) = config_trait(tcx, trait_did) else {
            continue;
        };
        let self_ty = tcx
            .type_of(impl_did.to_def_id())
            .instantiate_identity()
            .skip_normalization();
        if let ty::Adt(adt, _) = self_ty.kind()
            && let Some(local) = adt.did().as_local()
        {
            match configs.iter_mut().find(|(known, _)| *known == local) {
                Some((_, known)) => *known = (*known).min(source),
                None => configs.push((local, source)),
            }
        }
    }
    configs
}

fn config_fields(
    tcx: TyCtxt<'_>,
    keys: &KeyBuilder<'_, '_>,
    ws_root: &Path,
) -> Vec<RawConfigField> {
    let mut fields = Vec::new();
    for (adt_local, source) in derived_configs(tcx) {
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
            let owner_name = if adt.is_enum() {
                format!("{}::{}", tcx.item_name(adt_did), variant.name)
            } else {
                tcx.item_name(adt_did).to_string()
            };
            for field in &variant.fields {
                let Some(field_local) = field.did.as_local() else {
                    continue;
                };
                if field.name.as_str().parse::<usize>().is_ok() {
                    continue;
                }
                let Some(key) = keys.key_for_def(field.did) else {
                    continue;
                };
                let Node::Field(def) = tcx.hir_node_by_def_id(field_local) else {
                    continue;
                };
                let (file, line, column) = span_location(tcx, ws_root, def.ident.span);
                let attrs = tcx.hir_attrs(def.hir_id);
                let ty = tcx
                    .type_of(field.did)
                    .instantiate_identity()
                    .skip_normalization();
                fields.push(RawConfigField {
                    field: key,
                    owner: owner.clone(),
                    owner_name: owner_name.clone(),
                    source,
                    file,
                    line,
                    column,
                    skipped: helper_flag(
                        attrs,
                        &["serde", "arg", "clap"],
                        &["skip", "skip_deserializing"],
                    ),
                    flatten: helper_flag(attrs, &["serde", "command", "clap"], &["flatten"]),
                    justified: errors::dead_code_suppression(tcx, field_local)
                        == DeadCodeSuppression::Justified,
                    exported,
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
            && keys.is_workspace_def(adt.did())
            && let Some(key) = keys.key_for_def(adt.did())
        {
            found.insert(key);
        }
    }
    found.into_iter().collect()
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

struct Walker<'a, 'tcx> {
    tcx: TyCtxt<'tcx>,
    keys: &'a KeyBuilder<'a, 'tcx>,
    ws_root: &'a Path,
    production: bool,
    typeck: Option<&'tcx TypeckResults<'tcx>>,
    reads: BTreeMap<CanonicalKey, (String, u32, u32)>,
    uses: BTreeSet<RawConfigUse>,
}

impl<'tcx> Walker<'_, 'tcx> {
    fn read(&mut self, field: DefId, span: Span) {
        if !self.keys.is_workspace_def(field) || is_derive_span(span) {
            return;
        }
        let Some(key) = self.keys.key_for_def(field) else {
            return;
        };
        let (Some(file), line, column) = span_location(self.tcx, self.ws_root, span) else {
            return;
        };
        let at = (file, line, column);
        self.reads
            .entry(key)
            .and_modify(|first| {
                if at < *first {
                    first.clone_from(&at);
                }
            })
            .or_insert(at);
    }

    fn projection(
        &mut self,
        typeck: &'tcx TypeckResults<'tcx>,
        expr: &'tcx Expr<'tcx>,
        base: &'tcx Expr<'tcx>,
    ) {
        let assigned = matches!(
            self.tcx.parent_hir_node(expr.hir_id),
            Node::Expr(parent) if matches!(parent.kind, ExprKind::Assign(lhs, ..) if lhs.hir_id == expr.hir_id)
        );
        if assigned {
            return;
        }
        let ty::Adt(adt, _) = types::peel_refs(typeck.expr_ty_adjusted(base)).kind() else {
            return;
        };
        if adt.is_enum() {
            return;
        }
        let index = typeck.field_index(expr.hir_id);
        if let Some(field) = adt.non_enum_variant().fields.get(index) {
            self.read(field.did, expr.span);
        }
    }

    fn pattern(&mut self, typeck: &'tcx TypeckResults<'tcx>, pat: &'tcx Pat<'tcx>) {
        let PatKind::Struct(qpath, fields, _) = &pat.kind else {
            return;
        };
        let ty::Adt(adt, _) = types::peel_refs(typeck.pat_ty(pat)).kind() else {
            return;
        };
        let res = typeck.qpath_res(qpath, pat.hir_id);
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
            let index = typeck.field_index(field.hir_id);
            if let Some(def) = variant.fields.get(index) {
                self.read(def.did, field.span);
            }
        }
    }

    /// Records a production call whose callee is bounded by a config or `Serialize` trait.
    fn call(&mut self, typeck: &'tcx TypeckResults<'tcx>, expr: &'tcx Expr<'tcx>) {
        let (callee, args_at) = match expr.kind {
            ExprKind::MethodCall(..) => (typeck.type_dependent_def_id(expr.hir_id), expr.hir_id),
            ExprKind::Call(func, _) => match func.kind {
                ExprKind::Path(ref qpath) => match typeck.qpath_res(qpath, func.hir_id) {
                    Res::Def(DefKind::Fn | DefKind::AssocFn, did) => (Some(did), func.hir_id),
                    _ => (None, func.hir_id),
                },
                _ => (None, func.hir_id),
            },
            _ => return,
        };
        let Some(callee) = callee else {
            return;
        };
        let Some(args) = typeck.node_args_opt(args_at) else {
            return;
        };
        if args.len() != self.tcx.generics_of(callee).count() {
            return;
        }
        let clauses = self.tcx.clauses_of(callee).instantiate(self.tcx, args);
        for clause in clauses.clauses {
            let Some(bound) = clause.skip_normalization().as_trait_clause() else {
                continue;
            };
            let bound = bound.skip_binder();
            let Some(output) = bound_use(self.tcx, bound.def_id()) else {
                continue;
            };
            let config_crate = CONFIG_CRATES.contains(&self.tcx.crate_name(callee.krate).as_str());
            for owner in workspace_types(self.keys, bound.self_ty()) {
                self.uses.insert(RawConfigUse {
                    owner,
                    output,
                    config_crate,
                });
            }
        }
    }

    /// Records the types a handler parameter such as `Json<GlobalSettings>` or
    /// `Parameters<PulseArgs>` makes its framework deserialize.
    fn extractor(&mut self, typeck: &'tcx TypeckResults<'tcx>, param: &'tcx Param<'tcx>) {
        for arg in typeck.pat_ty(param.pat).walk() {
            if let ty::GenericArgKind::Type(inner) = arg.kind()
                && let ty::Adt(adt, args) = inner.kind()
                && paths::lookup(self.tcx, adt.did(), &EXTRACTORS, |path| path).is_some()
            {
                for loaded in args.types().flat_map(|ty| workspace_types(self.keys, ty)) {
                    self.uses.insert(RawConfigUse {
                        owner: loaded,
                        output: false,
                        config_crate: false,
                    });
                }
            }
        }
    }
}

impl<'tcx> Visitor<'tcx> for Walker<'_, 'tcx> {
    fn visit_param(&mut self, param: &'tcx Param<'tcx>) {
        if self.production
            && let Some(typeck) = self.typeck.filter(|t| t.hir_owner == param.hir_id.owner)
        {
            self.extractor(typeck, param);
        }
        intravisit::walk_param(self, param);
    }

    fn visit_expr(&mut self, expr: &'tcx Expr<'tcx>) {
        if let Some(typeck) = self.typeck.filter(|t| t.hir_owner == expr.hir_id.owner) {
            if let ExprKind::Field(base, _) = expr.kind {
                self.projection(typeck, expr, base);
            }
            if self.production {
                self.call(typeck, expr);
            }
        }
        intravisit::walk_expr(self, expr);
    }

    fn visit_pat(&mut self, pat: &'tcx Pat<'tcx>) {
        if let Some(typeck) = self.typeck.filter(|t| t.hir_owner == pat.hir_id.owner) {
            self.pattern(typeck, pat);
        }
        intravisit::walk_pat(self, pat);
    }
}
