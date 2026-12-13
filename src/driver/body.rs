use std::collections::BTreeMap;

use rustc_hir::def::{DefKind, Res};
use rustc_hir::def_id::{DefId, LocalDefId};
use rustc_hir::intravisit::{self, Visitor};
use rustc_hir::{
    self as hir, Block, Body, Expr, ExprKind, FnDecl, ImplicitSelfKind, MatchSource, PatKind,
    QPath, StmtKind, UnOp,
};
use rustc_middle::ty::{self, TyCtxt, TypeckResults};

use korsai::wire::{
    CanonicalKey, CrateFacts, RawAccessor, RawForwarder, WireAccess, WireItemKind, WireShape,
};

use super::access::{self, Assignment};
use super::keys::KeyBuilder;
use super::types;
use super::walk::{self, Collector, Cx, FnOwner};

const PASSES: [&str; 32] = [
    "Ok",
    "Some",
    "as_deref",
    "as_deref_mut",
    "as_mut",
    "as_mut_slice",
    "as_path",
    "as_ref",
    "as_slice",
    "as_str",
    "borrow",
    "borrow_mut",
    "clone",
    "cloned",
    "copied",
    "deref",
    "deref_mut",
    "expect",
    "get",
    "get_mut",
    "into_inner",
    "load",
    "lock",
    "read",
    "replace",
    "set",
    "store",
    "swap",
    "take",
    "to_owned",
    "unwrap",
    "write",
];

const OVERWRITES: [&str; 5] = ["replace", "set", "store", "swap", "take"];

pub struct Wrappers {
    pub forwarder: Option<RawForwarder>,
    pub accessor: Option<RawAccessor>,
}

#[derive(Default)]
struct Op {
    field: Option<CanonicalKey>,
    def_id: Option<DefId>,
    lent: bool,
    shared_borrow: bool,
    write: bool,
}

#[derive(Default)]
struct Effects {
    ops: BTreeMap<String, Op>,
    lends_to_write: bool,
    computes: bool,
    disqualified: bool,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Passing {
    Owned,
    Shared,
    Exclusive,
}

struct Function<'a, 'tcx> {
    tcx: TyCtxt<'tcx>,
    typeck: &'tcx TypeckResults<'tcx>,
    keys: &'a KeyBuilder<'a, 'tcx>,
    def_id: LocalDefId,
    item_key: &'a CanonicalKey,
    parent_key: Option<&'a CanonicalKey>,
    params: Vec<String>,
    receiver: bool,
    passing: Option<Passing>,
}

pub fn wrappers<'tcx>(
    tcx: TyCtxt<'tcx>,
    keys: &KeyBuilder<'_, 'tcx>,
    def_id: LocalDefId,
    fn_decl: &FnDecl<'tcx>,
    body: &'tcx Body<'tcx>,
    item_key: &CanonicalKey,
    parent_key: Option<&CanonicalKey>,
) -> Wrappers {
    let typeck = tcx.typeck(def_id);
    let receiver = fn_decl.implicit_self().has_implicit_self();
    let passing = passing_of(tcx, def_id, fn_decl);
    let skip_self = usize::from(receiver);
    let params: Vec<String> = body
        .params
        .iter()
        .skip(skip_self)
        .filter_map(|param| match param.pat.kind {
            PatKind::Binding(_, _, ident, _) => Some(ident.as_str().to_owned()),
            _ => None,
        })
        .collect();

    let reader = Function {
        tcx,
        typeck,
        keys,
        def_id,
        item_key,
        parent_key,
        params,
        receiver,
        passing,
    };

    let mut effects = Effects::default();
    let mut visitor = EffectsVisitor {
        func: &reader,
        effects: &mut effects,
    };
    visitor.visit_expr(body.value);

    let forwarder = reader
        .forwarding(body.value)
        .and_then(|(call, fields)| reader.forwarder(call, &fields));
    let accessor = (!effects.computes && !effects.disqualified && !effects.ops.is_empty())
        .then(|| reader.accessor(&effects))
        .flatten();

    Wrappers {
        forwarder,
        accessor,
    }
}

fn passing_of<'tcx>(
    tcx: TyCtxt<'tcx>,
    def_id: LocalDefId,
    fn_decl: &FnDecl<'tcx>,
) -> Option<Passing> {
    match fn_decl.implicit_self() {
        ImplicitSelfKind::None => None,
        ImplicitSelfKind::RefImm => Some(Passing::Shared),
        ImplicitSelfKind::RefMut => Some(Passing::Exclusive),
        ImplicitSelfKind::Imm | ImplicitSelfKind::Mut => {
            let sig = tcx
                .fn_sig(def_id)
                .instantiate_identity()
                .skip_normalization()
                .skip_binder();
            let first = sig.inputs().first().copied()?;
            match first.kind() {
                ty::Ref(_, _, mutbl) if mutbl.is_mut() => Some(Passing::Exclusive),
                ty::Ref(..) => Some(Passing::Shared),
                _ => Some(Passing::Owned),
            }
        }
    }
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

fn unwrapped<'tcx>(mut expr: &'tcx Expr<'tcx>) -> &'tcx Expr<'tcx> {
    loop {
        if let Some(inner) = peel_try_or_await(expr) {
            expr = inner;
            continue;
        }
        match expr.kind {
            ExprKind::AddrOf(_, _, inner)
            | ExprKind::Unary(UnOp::Deref, inner)
            | ExprKind::DropTemps(inner) => expr = inner,
            _ => return expr,
        }
    }
}

fn single_name<'a>(expr: &'a Expr<'a>) -> Option<&'a str> {
    let ExprKind::Path(QPath::Resolved(None, path)) = expr.kind else {
        return None;
    };
    if path.segments.len() != 1 {
        return None;
    }
    Some(path.segments[0].ident.as_str())
}

fn last_name<'a>(expr: &'a Expr<'a>) -> &'a str {
    match expr.kind {
        ExprKind::Path(QPath::Resolved(_, path)) => {
            path.segments.last().map_or("", |s| s.ident.as_str())
        }
        ExprKind::Path(QPath::TypeRelative(_, seg)) => seg.ident.as_str(),
        _ => "",
    }
}

fn is_vec_macro_expansion(tcx: TyCtxt<'_>, span: rustc_span::Span) -> bool {
    if !span.from_expansion() {
        return false;
    }
    let expn = span.ctxt().outer_expn_data();
    expn.macro_def_id
        .is_some_and(|did| tcx.item_name(did).as_str() == "vec")
}

struct EffectsVisitor<'a, 'tcx> {
    func: &'a Function<'a, 'tcx>,
    effects: &'a mut Effects,
}

impl<'tcx> Visitor<'tcx> for EffectsVisitor<'_, 'tcx> {
    fn visit_item(&mut self, _item: &'tcx hir::Item<'tcx>) {
        // Do not walk nested items inside function bodies.
    }

    fn visit_expr(&mut self, expr: &'tcx Expr<'tcx>) {
        // Unwrap `?` and `.await` desugarings without walking synthetic Match/Branch calls.
        if let Some(inner) = peel_try_or_await(expr) {
            self.visit_expr(inner);
            return;
        }

        // Check non-vec macro expansions (excluding compiler desugarings).
        if expr.span.from_expansion() {
            let macro_data = expr.span.ctxt().outer_expn_data();
            if let Some(macro_did) = macro_data.macro_def_id
                && self.func.tcx.item_name(macro_did).as_str() != "vec"
            {
                self.effects.computes = true;
            }
        }

        let from_vec = is_vec_macro_expansion(self.func.tcx, expr.span);

        match expr.kind {
            ExprKind::Binary(..)
            | ExprKind::AssignOp(..)
            | ExprKind::If(..)
            | ExprKind::Loop(..) => {
                self.effects.computes = true;
            }
            ExprKind::Unary(op, _) if op != UnOp::Deref => {
                self.effects.computes = true;
            }
            ExprKind::Match(_, _, source) => {
                if !matches!(
                    source,
                    MatchSource::TryDesugar(_) | MatchSource::AwaitDesugar
                ) {
                    self.effects.computes = true;
                }
            }
            ExprKind::Call(callee, _) if !from_vec => {
                let parameter = self.func.is_param(callee);
                let name = last_name(callee);
                self.effects.computes |= !parameter && !PASSES.contains(&name);
                self.effects.lends_to_write |= parameter;
            }
            ExprKind::MethodCall(segment, receiver, args, _) if !from_vec => {
                self.func.method(segment.ident.as_str(), receiver, args, self.effects);
            }
            ExprKind::Field(..) => {
                self.func.field(expr, self.effects);
            }
            _ => {}
        }

        intravisit::walk_expr(self, expr);
    }
}

impl<'tcx> Function<'_, 'tcx> {
    fn is_param(&self, expr: &Expr<'_>) -> bool {
        single_name(expr).is_some_and(|name| self.params.iter().any(|p| p == name))
    }

    fn is_self(&self, expr: &Expr<'_>) -> bool {
        self.receiver && single_name(expr) == Some("self")
    }

    fn self_field<'e>(&self, expr: &'e Expr<'e>) -> Option<&'e Expr<'e>> {
        let ExprKind::Field(base, _) = expr.kind else {
            return None;
        };
        let base = unwrapped(base);
        self.is_self(base).then_some(expr)
    }

    fn method(&self, name: &str, receiver: &'tcx Expr<'tcx>, args: &'tcx [Expr<'tcx>], effects: &mut Effects) {
        effects.computes |= !PASSES.contains(&name);
        if !OVERWRITES.contains(&name) {
            return;
        }
        let receiver = unwrapped(receiver);
        let Some(field_expr) = self.self_field(receiver) else {
            return;
        };
        if args.is_empty() || args.iter().any(|arg| self.stores_param(arg)) {
            effects.lends_to_write = true;
            let op = self.op(effects, field_expr);
            op.write = true;
        } else {
            effects.disqualified = true;
        }
    }

    fn field(&self, expr: &'tcx Expr<'tcx>, effects: &mut Effects) {
        if self.self_field(expr).is_none() {
            return;
        }
        let called = matches!(
            self.tcx.parent_hir_node(expr.hir_id),
            hir::Node::Expr(parent) if matches!(parent.kind, ExprKind::Call(callee, _) if callee.hir_id == expr.hir_id)
        );
        if called {
            return;
        }
        if access::reaches_inside(self.tcx, expr.hir_id) {
            effects.disqualified = true;
        } else if let Some(assignment) = access::assignment(self.tcx, expr.hir_id) {
            match assignment {
                Assignment::Plain(rhs) if self.stores_param(rhs) => {
                    let op = self.op(effects, expr);
                    op.write = true;
                }
                Assignment::Plain(_) | Assignment::Compound => {
                    effects.disqualified = true;
                }
            }
        } else {
            let mode = access::place(self.tcx, Some(self.typeck), expr.hir_id)
                .unwrap_or(WireAccess::CopyOrRead);
            let op = self.op(effects, expr);
            op.shared_borrow |= mode == WireAccess::SharedBorrow;
            op.lent |= matches!(mode, WireAccess::MethodCall | WireAccess::Work);
        }
    }

    fn op<'e>(&self, effects: &'e mut Effects, field_expr: &'tcx Expr<'tcx>) -> &'e mut Op {
        let field_name = match field_expr.kind {
            ExprKind::Field(_, ident) => ident.as_str().to_owned(),
            _ => String::new(),
        };
        let resolved_def = self.resolve_field_def(field_expr);
        let resolved_key = resolved_def.and_then(|did| self.keys.key_for_def(did));
        let op = effects.ops.entry(field_name).or_default();
        if op.field.is_none() {
            op.field = resolved_key;
            op.def_id = resolved_def;
        }
        op
    }

    fn resolve_field_def(&self, field_expr: &'tcx Expr<'tcx>) -> Option<DefId> {
        let ExprKind::Field(base, _) = field_expr.kind else {
            return None;
        };
        let base_ty = types::peel_refs(self.typeck.expr_ty_adjusted(base));
        let ty::Adt(adt_def, _) = base_ty.kind() else {
            return None;
        };
        if adt_def.is_enum() {
            return None;
        }
        let field_idx = self.typeck.field_index(field_expr.hir_id);
        adt_def.non_enum_variant().fields.get(field_idx).map(|f| f.did)
    }

    fn stores_param(&self, expr: &'tcx Expr<'tcx>) -> bool {
        let expr = unwrapped(expr);
        match expr.kind {
            ExprKind::Call(callee, args) => {
                PASSES.contains(&last_name(callee))
                    && matches!(args, [arg] if self.stores_param(arg))
            }
            ExprKind::MethodCall(segment, receiver, _, _) => {
                PASSES.contains(&segment.ident.as_str()) && self.stores_param(receiver)
            }
            _ => self.is_param(expr),
        }
    }

    fn forwarding(&self, body_expr: &'tcx Expr<'tcx>) -> Option<(&'tcx Expr<'tcx>, Vec<&'tcx Expr<'tcx>>)> {
        let ExprKind::Block(block, _) = body_expr.kind else {
            return None;
        };
        let single = single_statement_expr(block)?;
        let call = match single.kind {
            ExprKind::Ret(Some(inner)) => inner,
            _ => single,
        };
        let args: &[Expr<'tcx>] = match call.kind {
            ExprKind::Call(_, args) | ExprKind::MethodCall(_, _, args, _) => args,
            _ => return None,
        };
        if !args.iter().all(|arg| {
            let value = unwrapped(arg);
            self.is_param(value) || self.is_self(value)
        }) {
            return None;
        }
        let mut fields = Vec::new();
        if let ExprKind::MethodCall(_, receiver, _, _) = call.kind {
            let mut base = unwrapped(receiver);
            while let ExprKind::Field(inner, _) = base.kind {
                fields.push(base);
                base = unwrapped(inner);
            }
            if !(self.is_self(base) || (fields.is_empty() && self.is_param(base))) {
                return None;
            }
            fields.reverse();
        }
        Some((call, fields))
    }

    fn forwarder(&self, call: &'tcx Expr<'tcx>, fields: &[&'tcx Expr<'tcx>]) -> Option<RawForwarder> {
        let (target_did, is_method) = match call.kind {
            ExprKind::Call(callee, _) => {
                let ExprKind::Path(ref qpath) = callee.kind else {
                    return None;
                };
                match self.typeck.qpath_res(qpath, callee.hir_id) {
                    Res::Def(DefKind::Fn | DefKind::AssocFn, did) => (did, false),
                    _ => return None,
                }
            }
            ExprKind::MethodCall(..) => {
                let did = self.typeck.type_dependent_def_id(call.hir_id)?;
                (did, true)
            }
            _ => return None,
        };

        let target_key = self.keys.key_for_def(target_did)?;
        if &target_key == self.item_key || target_key.kind != WireItemKind::Function {
            return None;
        }
        if is_method && !matches!(self.tcx.def_kind(target_did), DefKind::AssocFn) {
            return None;
        }

        let mut field_keys = Vec::new();
        if !fields.is_empty() {
            let parent = self.parent_key?;
            if parent.kind != WireItemKind::Type {
                return None;
            }
            for &field_expr in fields {
                let field_did = self.resolve_field_def(field_expr)?;
                let field_key = self.keys.key_for_def(field_did)?;
                if field_key.kind != WireItemKind::Field {
                    return None;
                }
                field_keys.push((field_did, field_key));
            }
            if let Some(&(first_did, _)) = field_keys.first() {
                let first_parent = self.keys.parent_of_def(first_did);
                if first_parent.as_ref() != Some(parent) {
                    return None;
                }
            }
        }

        Some(RawForwarder {
            item: self.item_key.clone(),
            target: target_key,
            fields: field_keys.into_iter().map(|(_, key)| key).collect(),
        })
    }

    fn accessor(&self, effects: &Effects) -> Option<RawAccessor> {
        let parent = self.parent_key?;
        let passing = self.passing?;
        if !self.receiver || parent.kind != WireItemKind::Type {
            return None;
        }
        let sig = self
            .tcx
            .fn_sig(self.def_id)
            .instantiate_identity()
            .skip_normalization()
            .skip_binder();
        let ret_ty = sig.output();
        let ret = (!ret_ty.is_unit()).then_some(ret_ty);
        let ret_parts = ret.map_or_default(types::parts);
        let mut written = ret_parts.clone();
        for &param_ty in sig.inputs().iter().skip(1) {
            written.extend(types::parts(param_ty));
        }
        // Include types mentioned in trait bounds / `impl Trait` parameter predicates
        // (e.g., `each: impl FnOnce(&mut Vec<u32>) -> R`).
        for &(clause, _) in self.tcx.clauses_of(self.def_id).clauses {
            match clause.kind().skip_binder() {
                ty::ClauseKind::Trait(pred) => {
                    for arg in pred.trait_ref.args {
                        if let ty::GenericArgKind::Type(ty) = arg.kind() {
                            written.extend(types::parts(ty));
                        }
                    }
                }
                ty::ClauseKind::Projection(pred) => {
                    for arg in pred.projection_term.args {
                        if let ty::GenericArgKind::Type(ty) = arg.kind() {
                            written.extend(types::parts(ty));
                        }
                    }
                    if let Some(ty) = pred.term.as_type() {
                        written.extend(types::parts(ty));
                    }
                }
                _ => {}
            }
        }

        let lends_to_write = effects.lends_to_write
            || ret_parts.iter().any(|&part| {
                matches!(part.kind(), ty::Ref(_, _, m) if m.is_mut())
                    || matches!(part.kind(), ty::RawPtr(_, m) if m.is_mut())
                    || types::lends(self.tcx, part) == Some(true)
            });
        let writes = effects.ops.values().any(|op| op.write);
        let to_read = passing == Passing::Shared && !writes && !lends_to_write;
        let copies_out = passing == Passing::Shared
            && !writes
            && !lends_to_write
            && ret.is_some()
            && !ret_parts.iter().any(|&part| {
                part.is_ref() || part.is_raw_ptr() || types::lends(self.tcx, part).is_some()
            });
        let whole = passing == Passing::Owned;

        let mut lent = Vec::new();
        let mut copied = Vec::new();
        let mut stored = Vec::new();

        for op in effects.ops.values() {
            let field_key = op.field.as_ref()?;
            let field_did = op.def_id?;
            if field_key.kind != WireItemKind::Field {
                return None;
            }
            if self.keys.parent_of_def(field_did).as_ref() != Some(parent) {
                return None;
            }
            let field_ty = self.tcx.type_of(field_did).instantiate_identity().skip_normalization();
            if !types::mentioned(self.tcx, &written, field_ty) {
                return None;
            }
            let field_shape = types::shape(self.tcx, field_ty);
            let field_plain = matches!(field_shape, WireShape::Scalar | WireShape::Plain);

            let stores_only = op.write && !op.lent && !op.shared_borrow;
            if !whole && stores_only && !stored.contains(field_key) {
                stored.push(field_key.clone());
            }
            let lends = !whole
                && !copies_out
                && !stores_only
                && (op.lent || op.write || (op.shared_borrow && !field_plain));
            if lends {
                if !lent.contains(field_key) {
                    lent.push(field_key.clone());
                }
                copied.retain(|other| other != field_key);
            } else if !lent.contains(field_key) && !copied.contains(field_key) {
                copied.push(field_key.clone());
            }
        }
        stored.retain(|field| copied.contains(field));

        Some(RawAccessor {
            item: self.item_key.clone(),
            lent,
            copied,
            stored,
            to_read,
        })
    }
}

fn single_statement_expr<'tcx>(block: &'tcx Block<'tcx>) -> Option<&'tcx Expr<'tcx>> {
    let mut exprs: Vec<Option<&'tcx Expr<'tcx>>> = block
        .stmts
        .iter()
        .filter_map(|stmt| match stmt.kind {
            StmtKind::Expr(expr) | StmtKind::Semi(expr) => {
                if matches!(expr.kind, ExprKind::Lit(_)) {
                    None
                } else {
                    Some(Some(expr))
                }
            }
            StmtKind::Let(_) | StmtKind::Item(_) => Some(None),
        })
        .collect();
    if let Some(tail) = block.expr {
        exprs.push(Some(tail));
    }
    match exprs.as_slice() {
        [Some(only)] => Some(*only),
        _ => None,
    }
}

/// Free functions and inherent methods that only forward to another function or hand out
/// fields of `self`.
#[derive(Default)]
pub struct WrapperFns {
    forwarders: Vec<RawForwarder>,
    accessors: Vec<RawAccessor>,
}

impl<'tcx> Collector<'tcx> for WrapperFns {
    fn function(&mut self, cx: &mut Cx<'_, 'tcx>, function: &walk::Function<'_, 'tcx>) {
        let Some(key) = function.key else {
            return;
        };
        let parent = match function.owner {
            FnOwner::Free => None,
            FnOwner::Impl { trait_impl: false } => cx.keys.parent_of_def(function.def_id.to_def_id()),
            FnOwner::Impl { trait_impl: true } | FnOwner::Trait => return,
        };
        let found = wrappers(
            cx.tcx,
            cx.keys,
            function.def_id,
            function.decl,
            function.body,
            key,
            parent.as_ref(),
        );
        self.forwarders.extend(found.forwarder);
        self.accessors.extend(found.accessor);
    }

    fn finish(self: Box<Self>, facts: &mut CrateFacts) {
        facts.forwarders = self.forwarders;
        facts.accessors = self.accessors;
    }
}
