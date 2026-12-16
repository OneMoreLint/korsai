//! `duplicate-body` facts: a fingerprint of each production function's signature and body
//! that is equal for two copies written in different crates.
//!
//! A fingerprint is a hash tree over the HIR. Locals count by binding order, generic
//! parameters by index, and every path by the definition it resolves to, so a rename or a
//! different import gives the same value. The `near` value also drops literal values and sorts
//! the operands of commutative operators on primitive types.

use std::collections::{HashMap, HashSet};
use std::hash::{Hash, Hasher};
use std::mem::discriminant;

use rustc_ast::LitKind;
use rustc_hir::def::{DefKind, Res};
use rustc_hir::def_id::{DefId, LocalDefId};
use rustc_hir::intravisit::{self, InferKind, Visitor};
use rustc_hir::{
    self as hir, AmbigArg, BinOpKind, BodyId, Expr, ExprField, ExprKind, FnRetTy, HirId, PatExpr,
    PatExprKind, PatField, PatKind, QPath,
};
use rustc_middle::hir::nested_filter;
use rustc_middle::ty::print::with_no_trimmed_paths;
use rustc_middle::ty::{self, TyCtxt, TypeckResults};
use rustc_span::Span;

use korsai::wire::{RawBodyHash, StableHash};

use crate::keys::KeyBuilder;

/// Crates whose trait impls are boilerplate (`Display::fmt`, `From::from`) and not compared.
const STD_CRATES: [&str; 3] = ["core", "alloc", "std"];

/// Fingerprints every production function with a body; impls of standard traits and
/// functions written by a macro are left out.
pub fn collect<'tcx>(tcx: TyCtxt<'tcx>, keys: &KeyBuilder<'_, 'tcx>) -> Vec<RawBodyHash> {
    let mut hashes = Vec::new();
    let mut def_tokens: HashMap<DefId, String> = HashMap::new();
    for owner in tcx.hir_body_owners() {
        if !matches!(tcx.def_kind(owner), DefKind::Fn | DefKind::AssocFn)
            || tcx.def_span(owner).from_expansion()
            || tcx.def_ident_span(owner).is_some_and(Span::from_expansion)
            || in_std_trait_impl(tcx, owner)
        {
            continue;
        }
        let Some(item) = keys.key_for_def(owner.to_def_id()) else {
            continue;
        };
        let Some(decl) = tcx.hir_node_by_def_id(owner).fn_decl() else {
            continue;
        };
        let body = tcx.hir_body_owned_by(owner);
        let mut print = Fingerprint::new(tcx, tcx.typeck(owner), &mut def_tokens);
        for input in decl.inputs {
            print.visit_ty_unambig(input);
        }
        match decl.output {
            FnRetTy::Return(output) => print.visit_ty_unambig(output),
            FnRetTy::DefaultReturn(_) => print.tag("unit"),
        }
        print.visit_body(body);
        let (exact, near) = print.finish();
        hashes.push(RawBodyHash {
            item,
            exact,
            near,
            size: print.size,
        });
    }
    hashes
}

fn in_std_trait_impl(tcx: TyCtxt<'_>, owner: LocalDefId) -> bool {
    let Some(parent) = tcx.opt_local_parent(owner) else {
        return false;
    };
    if !matches!(tcx.def_kind(parent), DefKind::Impl { of_trait: true }) {
        return false;
    }
    tcx.impl_opt_trait_ref(parent.to_def_id())
        .is_some_and(|trait_ref| {
            let did = trait_ref.instantiate_identity().skip_normalization().def_id;
            STD_CRATES.contains(&tcx.crate_name(did.krate).as_str())
        })
}

/// A definition by its crate and full definition path, equal in every unit that names it
/// (`alloc::vec::{impl#1}::len`, `math::lerp`).
pub fn def_token(tcx: TyCtxt<'_>, did: DefId) -> String {
    format!(
        "{}{}",
        tcx.crate_name(did.krate),
        tcx.def_path(did).to_string_no_crate_verbose()
    )
}

/// Adds a generic argument to `hash` with lifetimes left out, equal in every unit: definitions
/// go in as [`def_token`], generic parameters by index, constants, `dyn` types and aliases as
/// their text.
pub fn hash_arg<'tcx>(
    tcx: TyCtxt<'tcx>,
    hash: StableHash,
    arg: ty::GenericArg<'tcx>,
) -> StableHash {
    arg.walk().fold(hash, |hash, arg| {
        if let Some(constant) = arg.as_const() {
            return hash.field(with_no_trimmed_paths!(constant.to_string()).as_bytes());
        }
        let Some(part) = arg.as_type() else {
            return hash;
        };
        let kind = part.kind();
        let hash = feed(hash, &discriminant(&kind));
        match kind {
            ty::Adt(adt, _) => hash.field(def_token(tcx, adt.did()).as_bytes()),
            ty::Foreign(did)
            | ty::FnDef(did, _)
            | ty::Closure(did, _)
            | ty::CoroutineClosure(did, _)
            | ty::Coroutine(did, _) => hash.field(def_token(tcx, did).as_bytes()),
            ty::Param(param) => hash.bytes(&param.index.to_le_bytes()),
            ty::Ref(_, _, mutability) | ty::RawPtr(_, mutability) => {
                feed(hash, &discriminant(&mutability))
            }
            ty::Dynamic(..) | ty::Alias(..) => {
                hash.field(with_no_trimmed_paths!(part.to_string()).as_bytes())
            }
            _ if part.is_primitive() => hash.field(part.to_string().as_bytes()),
            _ => hash,
        }
    })
}

/// One node of the hash tree while its children are visited.
struct Frame {
    exact: StableHash,
    near: StableHash,
    children: Vec<(u64, u64)>,
    commutative: bool,
}

impl Frame {
    fn new() -> Frame {
        Frame {
            exact: StableHash::new(),
            near: StableHash::new(),
            children: Vec::new(),
            commutative: false,
        }
    }

    fn finish(self) -> (u64, u64) {
        let mut exact = self.exact;
        for &(child, _) in &self.children {
            exact = exact.bytes(&child.to_le_bytes());
        }
        let near = if self.commutative && self.children.len() > 1 {
            if let [(_, a), (_, b)] = self.children.as_slice() {
                let (lo, hi) = if a <= b { (*a, *b) } else { (*b, *a) };
                self.near.bytes(&lo.to_le_bytes()).bytes(&hi.to_le_bytes())
            } else {
                let mut near_children: Vec<u64> =
                    self.children.into_iter().map(|(_, near)| near).collect();
                near_children.sort_unstable();
                near_children
                    .iter()
                    .fold(self.near, |hash, child| hash.bytes(&child.to_le_bytes()))
            }
        } else {
            self.children.iter().fold(self.near, |hash, &(_, child)| {
                hash.bytes(&child.to_le_bytes())
            })
        };
        (exact.finish(), near.finish())
    }
}

/// Feeds a `Hash` value into a `StableHash`. Only values without interned symbols, spans or
/// ids go through it, so the bytes are the same in every unit.
struct Feed(StableHash);

impl Hasher for Feed {
    fn write(&mut self, bytes: &[u8]) {
        self.0 = self.0.bytes(bytes);
    }

    fn finish(&self) -> u64 {
        self.0.finish()
    }
}

struct Fingerprint<'a, 'tcx> {
    tcx: TyCtxt<'tcx>,
    typeck: &'tcx TypeckResults<'tcx>,
    def_tokens: &'a mut HashMap<DefId, String>,
    locals: HashMap<HirId, u32>,
    frames: Vec<Frame>,
    /// Distinct outermost macro call sites already counted toward `size`.
    macro_sites: HashSet<Span>,
    /// Expressions in the body (each macro invocation counted once, plus its handwritten args).
    size: u32,
}

impl<'a, 'tcx> Fingerprint<'a, 'tcx> {
    fn new(
        tcx: TyCtxt<'tcx>,
        typeck: &'tcx TypeckResults<'tcx>,
        def_tokens: &'a mut HashMap<DefId, String>,
    ) -> Fingerprint<'a, 'tcx> {
        Fingerprint {
            tcx,
            typeck,
            def_tokens,
            locals: HashMap::new(),
            frames: vec![Frame::new()],
            macro_sites: HashSet::new(),
            size: 0,
        }
    }

    fn finish(&mut self) -> (u64, u64) {
        self.frames.pop().map_or((0, 0), Frame::finish)
    }

    fn node(&mut self, visit: impl FnOnce(&mut Self)) {
        self.frames.push(Frame::new());
        visit(self);
        if let Some(frame) = self.frames.pop() {
            let hashes = frame.finish();
            if let Some(parent) = self.frames.last_mut() {
                parent.children.push(hashes);
            }
        }
    }

    fn top(&mut self) -> Option<&mut Frame> {
        self.frames.last_mut()
    }

    /// Adds `value` to both hashes of the current node.
    fn tag(&mut self, value: impl Hash) {
        if let Some(frame) = self.top() {
            frame.exact = feed(frame.exact, &value);
            frame.near = feed(frame.near, &value);
        }
    }

    fn text(&mut self, text: &str) {
        if let Some(frame) = self.top() {
            frame.exact = frame.exact.field(text.as_bytes());
            frame.near = frame.near.field(text.as_bytes());
        }
    }

    /// Adds a literal's value to the exact hash only.
    fn literal(&mut self, lit: &LitKind) {
        let Some(frame) = self.top() else {
            return;
        };
        let exact = frame.exact;
        frame.exact = match *lit {
            LitKind::Str(symbol, _) | LitKind::Float(symbol, _) => {
                exact.field(symbol.as_str().as_bytes())
            }
            LitKind::ByteStr(symbol, _) | LitKind::CStr(symbol, _) => {
                exact.field(symbol.as_byte_str())
            }
            LitKind::Byte(byte) => exact.bytes(&[byte]),
            LitKind::Char(char) => exact.bytes(&u32::from(char).to_le_bytes()),
            LitKind::Int(value, _) => exact.bytes(&value.get().to_le_bytes()),
            LitKind::Bool(value) => exact.bytes(&[u8::from(value)]),
            LitKind::Err(_) => exact,
        };
    }

    fn def(&mut self, did: DefId) {
        let token = self
            .def_tokens
            .entry(did)
            .or_insert_with(|| def_token(self.tcx, did));
        if let Some(frame) = self.frames.last_mut() {
            frame.exact = frame.exact.field(token.as_bytes());
            frame.near = frame.near.field(token.as_bytes());
        }
    }

    fn res(&mut self, res: Res) {
        self.tag(discriminant(&res));
        match res {
            Res::Local(id) => match self.locals.get(&id).copied() {
                Some(index) => self.tag(index),
                None => self.text("upvar"),
            },
            Res::Def(DefKind::TyParam | DefKind::ConstParam, did) => {
                let index = self.tcx.opt_parent(did).and_then(|owner| {
                    self.tcx
                        .generics_of(owner)
                        .param_def_id_to_index(self.tcx, did)
                });
                self.tag(index);
            }
            Res::Def(_, did) => self.def(did),
            Res::SelfTyAlias { alias_to, .. } | Res::SelfCtor(alias_to) => {
                let self_ty = self
                    .tcx
                    .type_of(alias_to)
                    .instantiate_identity()
                    .skip_normalization();
                if let ty::Adt(adt, _) = self_ty.kind() {
                    self.def(adt.did());
                }
            }
            Res::PrimTy(prim) => self.text(prim.name_str()),
            _ => {}
        }
    }

    /// `a + b` and `a == b` on numbers, `bool` and `char`, whose operands may swap.
    fn commutative(&self, op: BinOpKind, lhs: &Expr<'_>, rhs: &Expr<'_>) -> bool {
        matches!(
            op,
            BinOpKind::Add
                | BinOpKind::Mul
                | BinOpKind::BitAnd
                | BinOpKind::BitOr
                | BinOpKind::BitXor
                | BinOpKind::Eq
                | BinOpKind::Ne
        ) && [lhs, rhs].into_iter().all(|operand| {
            self.typeck
                .expr_ty_opt(operand)
                .is_some_and(ty::Ty::is_primitive)
        })
    }
}

fn feed(hash: StableHash, value: &impl Hash) -> StableHash {
    let mut feed = Feed(hash);
    value.hash(&mut feed);
    feed.0
}

impl<'tcx> Visitor<'tcx> for Fingerprint<'_, 'tcx> {
    type NestedFilter = nested_filter::OnlyBodies;

    fn maybe_tcx(&mut self) -> Self::MaybeTyCtxt {
        self.tcx
    }

    /// Constants in types and `const` blocks have type-check results of their own.
    fn visit_nested_body(&mut self, id: BodyId) {
        let outer = self.typeck;
        self.typeck = self.tcx.typeck_body(id);
        self.visit_body(self.tcx.hir_body(id));
        self.typeck = outer;
    }

    fn visit_expr(&mut self, expr: &'tcx Expr<'tcx>) {
        if !expr.span.from_expansion() || self.macro_sites.insert(expr.span.source_callsite()) {
            self.size = self.size.saturating_add(1);
        }
        self.node(|print| {
            print.tag(discriminant(&expr.kind));
            match expr.kind {
                ExprKind::Lit(lit) => print.literal(&lit.node),
                ExprKind::Binary(op, lhs, rhs) => {
                    print.tag(discriminant(&op.node));
                    if print.commutative(op.node, lhs, rhs)
                        && let Some(frame) = print.top()
                    {
                        frame.commutative = true;
                    }
                }
                ExprKind::Unary(op, _) => print.tag(discriminant(&op)),
                ExprKind::AssignOp(op, ..) => print.tag(discriminant(&op.node)),
                ExprKind::AddrOf(kind, mutability, _) => {
                    print.tag(discriminant(&kind));
                    print.tag(discriminant(&mutability));
                }
                ExprKind::Field(_, ident) => print.text(ident.as_str()),
                ExprKind::MethodCall(segment, ..) => {
                    match print.typeck.type_dependent_def_id(expr.hir_id) {
                        Some(did) => print.def(did),
                        None => print.text(segment.ident.as_str()),
                    }
                }
                ExprKind::Closure(closure) => print.tag(discriminant(&closure.capture_clause)),
                _ => {}
            }
            intravisit::walk_expr(print, expr);
        });
    }

    fn visit_expr_field(&mut self, field: &'tcx ExprField<'tcx>) {
        self.node(|print| {
            print.text(field.ident.as_str());
            print.visit_expr(field.expr);
        });
    }

    fn visit_pat(&mut self, pat: &'tcx hir::Pat<'tcx>) {
        self.node(|print| {
            print.tag(discriminant(&pat.kind));
            if let PatKind::Binding(mode, id, _, _) = pat.kind {
                let index = u32::try_from(print.locals.len()).unwrap_or(u32::MAX);
                print.locals.insert(id, index);
                print.tag(index);
                print.tag(discriminant(&mode.0));
                print.tag(discriminant(&mode.1));
            }
            intravisit::walk_pat(print, pat);
        });
    }

    fn visit_pat_field(&mut self, field: &'tcx PatField<'tcx>) {
        self.node(|print| {
            print.text(field.ident.as_str());
            print.visit_pat(field.pat);
        });
    }

    fn visit_pat_expr(&mut self, expr: &'tcx PatExpr<'tcx>) {
        self.node(|print| {
            print.tag(discriminant(&expr.kind));
            if let PatExprKind::Lit { lit, negated } = expr.kind {
                print.tag(negated);
                print.literal(&lit.node);
            }
            intravisit::walk_pat_expr(print, expr);
        });
    }

    fn visit_stmt(&mut self, stmt: &'tcx hir::Stmt<'tcx>) {
        self.node(|print| {
            print.tag(discriminant(&stmt.kind));
            intravisit::walk_stmt(print, stmt);
        });
    }

    fn visit_block(&mut self, block: &'tcx hir::Block<'tcx>) {
        self.node(|print| {
            print.tag(discriminant(&block.rules));
            print.tag(block.expr.is_some());
            intravisit::walk_block(print, block);
        });
    }

    fn visit_ty(&mut self, ty: &'tcx hir::Ty<'tcx, AmbigArg>) {
        self.node(|print| {
            print.tag(discriminant(&ty.kind));
            if let hir::TyKind::Ref(_, _, mutability) = ty.kind {
                print.tag(discriminant(&mutability));
            }
            intravisit::walk_ty(print, ty);
        });
    }

    fn visit_infer(&mut self, _id: HirId, _span: Span, _kind: InferKind<'tcx>) {
        self.node(|print| print.text("infer"));
    }

    fn visit_qpath(&mut self, qpath: &'tcx QPath<'tcx>, id: HirId, _span: Span) {
        self.node(|print| {
            let res = print.typeck.qpath_res(qpath, id);
            print.res(res);
            if let (QPath::TypeRelative(_, segment), Res::Err) = (qpath, res) {
                print.text(segment.ident.as_str());
            }
            intravisit::walk_qpath(print, qpath, id);
        });
    }
}
