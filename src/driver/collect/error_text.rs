//! Code that tells the errors of a workspace function apart by their text: `contains`,
//! `starts_with`, `ends_with`, `==` or a `match` on string literals, applied to an `Err` value
//! or its `to_string()`.

use std::collections::HashMap;

use rustc_ast::LitKind;
use rustc_attr_ir::LangItem;
use rustc_hir::def::{CtorOf, DefKind, Res};
use rustc_hir::def_id::DefId;
use rustc_hir::{
    self as hir, BinOpKind, Expr, ExprKind, HirId, MatchSource, Pat, PatExprKind, PatKind, QPath,
    StmtKind, UnOp,
};
use rustc_middle::ty::{self, Ty, TyCtxt, TypeckResults};
use rustc_span::Span;

use korsai::wire::{CrateFacts, RawErrorTextMatch};

use crate::access;
use crate::errors;
use crate::files::one_line;
use crate::types;
use crate::walk::{Collector, Cx};

/// How much of an inspection the finding quotes.
const QUOTED: usize = 60;

/// `str` methods that look for a piece of text.
const SEARCHES: [&str; 3] = ["contains", "starts_with", "ends_with"];

/// Methods that keep the text of their receiver.
const KEEPS_TEXT: [&str; 10] = [
    "to_string",
    "as_str",
    "as_ref",
    "to_owned",
    "clone",
    "borrow",
    "deref",
    "trim",
    "to_lowercase",
    "to_ascii_lowercase",
];

/// `Result` methods whose closure gets the error.
const ERROR_CLOSURES: [&str; 4] = ["map_err", "unwrap_or_else", "or_else", "inspect_err"];

/// Where an error came from: the workspace function that returned it, and its type.
#[derive(Clone, Copy)]
struct Origin<'tcx> {
    producer: DefId,
    error: Ty<'tcx>,
}

#[derive(Default)]
pub struct ErrorTextMatches<'tcx> {
    /// Locals bound to a `Result` of a workspace function.
    results: HashMap<HirId, Origin<'tcx>>,
    /// Locals bound to such an error, or to its text.
    errors: HashMap<HirId, Origin<'tcx>>,
    found: Vec<RawErrorTextMatch>,
}

impl<'tcx> ErrorTextMatches<'tcx> {
    /// The `Result` of a workspace function that `expr` is: a call, its `.await`, or a local
    /// bound to one.
    fn result_origin(
        &self,
        cx: &Cx<'_, 'tcx>,
        typeck: &TypeckResults<'tcx>,
        expr: &'tcx Expr<'tcx>,
    ) -> Option<Origin<'tcx>> {
        let error = errors::result_err_ty(cx.tcx, typeck.expr_ty(expr))?;
        let inner = access::peel_try_or_await(expr).unwrap_or(expr);
        let producer = match inner.kind {
            ExprKind::Call(callee, _) => match &callee.kind {
                ExprKind::Path(qpath) => match typeck.qpath_res(qpath, callee.hir_id) {
                    Res::Def(DefKind::Fn | DefKind::AssocFn, def_id) => Some(def_id),
                    _ => None,
                },
                _ => None,
            },
            ExprKind::MethodCall(segment, receiver, [], _)
                if matches!(segment.ident.as_str(), "as_ref" | "as_mut") =>
            {
                return self.result_origin(cx, typeck, receiver);
            }
            ExprKind::MethodCall(..) => typeck.type_dependent_def_id(inner.hir_id),
            ExprKind::Path(QPath::Resolved(None, path)) => match path.res {
                Res::Local(binding) => return self.results.get(&binding).copied(),
                _ => None,
            },
            _ => None,
        }?;
        cx.keys
            .key_for_def(producer)
            .map(|_| Origin { producer, error })
    }

    /// The error of a workspace function, or its text, that `expr` is.
    fn text_origin(
        &self,
        cx: &Cx<'_, 'tcx>,
        typeck: &TypeckResults<'tcx>,
        expr: &'tcx Expr<'tcx>,
    ) -> Option<Origin<'tcx>> {
        match expr.kind {
            ExprKind::AddrOf(_, _, inner)
            | ExprKind::Unary(UnOp::Deref, inner)
            | ExprKind::DropTemps(inner) => self.text_origin(cx, typeck, inner),
            ExprKind::MethodCall(segment, receiver, args, _) => {
                match (segment.ident.as_str(), args.len()) {
                    ("unwrap_err", 0) | ("expect_err", 1) => {
                        self.result_origin(cx, typeck, receiver)
                    }
                    (name, 0) if KEEPS_TEXT.contains(&name) => {
                        self.text_origin(cx, typeck, receiver)
                    }
                    _ => None,
                }
            }
            ExprKind::Path(QPath::Resolved(None, path)) => match path.res {
                Res::Local(binding) => self.errors.get(&binding).copied(),
                _ => None,
            },
            _ => None,
        }
    }

    /// The error or text of a workspace function that `expr` is, when its type is text.
    fn inspected_text(
        &self,
        cx: &Cx<'_, 'tcx>,
        typeck: &TypeckResults<'tcx>,
        expr: &'tcx Expr<'tcx>,
    ) -> Option<Origin<'tcx>> {
        if !is_text(cx.tcx, typeck.expr_ty_adjusted(expr)) {
            return None;
        }
        self.text_origin(cx, typeck, expr)
    }

    fn bind_err(
        &mut self,
        cx: &Cx<'_, 'tcx>,
        typeck: &TypeckResults<'tcx>,
        pat: &Pat<'_>,
        origin: Origin<'tcx>,
    ) {
        if let Some(binding) = err_binding(cx.tcx, typeck, pat) {
            self.errors.insert(binding, origin);
        }
    }

    /// The parameter of a closure passed to `map_err` and the like, which is the error.
    fn bind_closure_param(&mut self, cx: &Cx<'_, 'tcx>, arg: &Expr<'_>, origin: Origin<'tcx>) {
        if let ExprKind::Closure(closure) = arg.kind
            && let Some(param) = cx.tcx.hir_body(closure.body).params.first()
            && let PatKind::Binding(_, binding, _, None) = param.pat.kind
        {
            self.errors.insert(binding, origin);
        }
    }

    fn record(&mut self, cx: &mut Cx<'_, 'tcx>, at: Span, origin: Origin<'tcx>, method: &str) {
        let Some(producer) = cx.keys.key_for_def(origin.producer) else {
            return;
        };
        let Some(site) = cx.position(at) else {
            return;
        };
        self.found.push(RawErrorTextMatch {
            file: site.file,
            line: site.line,
            column: site.column,
            end: site.end,
            module: cx.scope.module(),
            holder: cx.scope.holder(),
            producer,
            method: method.to_owned(),
            code: one_line(cx.tcx, at, QUOTED).unwrap_or_default(),
            error: types::path_text(cx.tcx, origin.error),
        });
    }
}

impl<'tcx> Collector<'tcx> for ErrorTextMatches<'tcx> {
    fn stmt(&mut self, cx: &mut Cx<'_, 'tcx>, stmt: &'tcx hir::Stmt<'tcx>) {
        let StmtKind::Let(local) = stmt.kind else {
            return;
        };
        if cx.scope.test {
            return;
        }
        let (Some(init), Some(typeck)) = (local.init, cx.scope.typeck_of(stmt.hir_id)) else {
            return;
        };
        if local.els.is_some() {
            if let Some(origin) = self.result_origin(cx, typeck, init) {
                self.bind_err(cx, typeck, local.pat, origin);
            }
            return;
        }
        let PatKind::Binding(_, binding, _, None) = local.pat.kind else {
            return;
        };
        if let Some(origin) = self.text_origin(cx, typeck, init) {
            self.errors.insert(binding, origin);
        } else if let Some(origin) = self.result_origin(cx, typeck, init) {
            self.results.insert(binding, origin);
        }
    }

    fn expr(&mut self, cx: &mut Cx<'_, 'tcx>, expr: &'tcx Expr<'tcx>) {
        if cx.scope.test || cx.sites.written_by_another_package(expr.span) {
            return;
        }
        let Some(typeck) = cx.scope.typeck_of(expr.hir_id) else {
            return;
        };
        match expr.kind {
            ExprKind::Match(scrutinee, arms, MatchSource::Normal) => {
                if let Some(origin) = self.result_origin(cx, typeck, scrutinee) {
                    for arm in arms {
                        self.bind_err(cx, typeck, arm.pat, origin);
                    }
                } else if let Some(origin) = self.inspected_text(cx, typeck, scrutinee)
                    && arms.iter().any(|arm| has_str_literal(arm.pat))
                {
                    let head = expr.span.with_hi(scrutinee.span.hi());
                    self.record(cx, head, origin, "match");
                }
            }
            ExprKind::Let(let_expr) => {
                if let Some(origin) = self.result_origin(cx, typeck, let_expr.init) {
                    self.bind_err(cx, typeck, let_expr.pat, origin);
                }
            }
            ExprKind::MethodCall(segment, receiver, args, _) => {
                let name = segment.ident.as_str();
                if ERROR_CLOSURES.contains(&name)
                    && let [arg] = args
                    && let Some(origin) = self.result_origin(cx, typeck, receiver)
                {
                    self.bind_closure_param(cx, arg, origin);
                } else if SEARCHES.contains(&name)
                    && let Some(origin) = self.inspected_text(cx, typeck, receiver)
                {
                    self.record(cx, expr.span, origin, name);
                }
            }
            ExprKind::Binary(op, left, right) => {
                let method = match op.node {
                    BinOpKind::Eq => "==",
                    BinOpKind::Ne => "!=",
                    _ => return,
                };
                let origin = if is_str_literal(right) {
                    self.inspected_text(cx, typeck, left)
                } else if is_str_literal(left) {
                    self.inspected_text(cx, typeck, right)
                } else {
                    None
                };
                if let Some(origin) = origin {
                    self.record(cx, expr.span, origin, method);
                }
            }
            _ => {}
        }
    }

    fn finish(self: Box<Self>, facts: &mut CrateFacts) {
        facts.error_text_matches = self.found;
    }
}

/// The local that an `Err(e)` pattern binds.
fn err_binding(tcx: TyCtxt<'_>, typeck: &TypeckResults<'_>, pat: &Pat<'_>) -> Option<HirId> {
    let PatKind::TupleStruct(qpath, [inner], _) = &pat.kind else {
        return None;
    };
    let Res::Def(DefKind::Ctor(CtorOf::Variant, _), ctor) = typeck.qpath_res(qpath, pat.hir_id)
    else {
        return None;
    };
    if !tcx.is_lang_item(tcx.parent(ctor), LangItem::ResultErr) {
        return None;
    }
    match inner.kind {
        PatKind::Binding(_, binding, _, None) => Some(binding),
        _ => None,
    }
}

fn is_text<'tcx>(tcx: TyCtxt<'tcx>, ty: Ty<'tcx>) -> bool {
    match types::peel_refs(ty).kind() {
        ty::Str => true,
        ty::Adt(adt, _) => tcx.is_lang_item(adt.did(), LangItem::String),
        _ => false,
    }
}

fn is_str_literal(expr: &Expr<'_>) -> bool {
    match expr.kind {
        ExprKind::Lit(lit) => matches!(lit.node, LitKind::Str(..)),
        ExprKind::AddrOf(_, _, inner) => is_str_literal(inner),
        _ => false,
    }
}

fn has_str_literal(pat: &Pat<'_>) -> bool {
    let mut found = false;
    pat.walk_always(|part| {
        if let PatKind::Expr(pat_expr) = part.kind
            && let PatExprKind::Lit { lit, .. } = pat_expr.kind
            && matches!(lit.node, LitKind::Str(..))
        {
            found = true;
        }
    });
    found
}
