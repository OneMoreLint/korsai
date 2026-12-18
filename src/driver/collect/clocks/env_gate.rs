//! Detection of tests gated on environment variables (`if std::env::var(..).is_err() { return; }`)
//! and workspace helper functions that implement such gates.

use rustc_hir::def_id::{DefId, LocalDefId};
use rustc_hir::intravisit::{self, Visitor};
use rustc_hir::{Block, Body, Expr, ExprKind, MatchSource, StmtKind};
use rustc_middle::ty::{self, TyCtxt, TypeckResults};
use rustc_span::{ExpnKind, MacroKind, sym};

use korsai::wire::{CanonicalKey, ClockContextKind};

use crate::keys::KeyBuilder;
use crate::{hir_util, paths};

/// How an early-return guard in a `#[test]` gates execution on environment variables.
pub enum EnvGate {
    /// Directly calls `std::env::var` or `std::env::var_os`.
    Direct,
    /// Workspace helpers called in early-return guards (`if !testkit::live() { return; }`).
    Helpers(Vec<CanonicalKey>),
}

/// Inspects a `#[test]`'s early-return guards once, returning either a direct `std::env::var`
/// check or the workspace helpers those guards call.
pub fn env_gate<'tcx>(
    tcx: TyCtxt<'tcx>,
    keys: &KeyBuilder<'_, 'tcx>,
    typeck: &TypeckResults<'tcx>,
    body: &'tcx Body<'tcx>,
) -> EnvGate {
    struct GuardScan<'a, 'tcx> {
        tcx: TyCtxt<'tcx>,
        keys: &'a KeyBuilder<'a, 'tcx>,
        typeck: &'a TypeckResults<'tcx>,
        direct: bool,
        helpers: Vec<CanonicalKey>,
    }
    impl<'tcx> Visitor<'tcx> for GuardScan<'_, 'tcx> {
        fn visit_expr(&mut self, expr: &'tcx Expr<'tcx>) {
            if self.direct {
                return;
            }
            if let ExprKind::Closure(closure) = expr.kind {
                self.visit_expr(self.tcx.hir_body(closure.body).value);
                return;
            }
            if let Some(did) = hir_util::call_def_id(self.typeck, expr) {
                if is_env_var(self.tcx, did) {
                    self.direct = true;
                    return;
                }
                if let Some(key) = self.keys.key_for_def(did) {
                    self.helpers.push(key);
                }
            }
            intravisit::walk_expr(self, expr);
        }
    }
    let mut scan = GuardScan {
        tcx,
        keys,
        typeck,
        direct: false,
        helpers: Vec::new(),
    };
    for block in test_blocks(tcx, body) {
        for guard in early_return_guards(block) {
            scan.visit_expr(guard);
            if scan.direct {
                return EnvGate::Direct;
            }
        }
    }
    EnvGate::Helpers(scan.helpers)
}

/// A non-test helper whose return type is `bool`, `Option` or `Result`, has no loops, and
/// reads `std::env::var` or `std::env::var_os` directly (`EnvGateHelper`) or via another
/// helper (`EnvGateCandidate`).
pub fn env_gate_helper<'tcx>(
    tcx: TyCtxt<'tcx>,
    typeck: &TypeckResults<'tcx>,
    def_id: LocalDefId,
    body: &'tcx Body<'tcx>,
) -> Option<ClockContextKind> {
    struct HelperScan<'a, 'tcx> {
        tcx: TyCtxt<'tcx>,
        typeck: &'a TypeckResults<'tcx>,
        has_loop: bool,
        has_env_var: bool,
        has_call: bool,
    }
    impl<'tcx> Visitor<'tcx> for HelperScan<'_, 'tcx> {
        fn visit_expr(&mut self, expr: &'tcx Expr<'tcx>) {
            if self.has_loop {
                return;
            }
            match expr.kind {
                ExprKind::Loop(..) => {
                    self.has_loop = true;
                    return;
                }
                ExprKind::Closure(closure) => {
                    self.visit_expr(self.tcx.hir_body(closure.body).value);
                    return;
                }
                ExprKind::Call(callee, _) => {
                    self.has_call = true;
                    if !self.has_env_var
                        && paths::fn_def(self.typeck, callee)
                            .is_some_and(|did| is_env_var(self.tcx, did))
                    {
                        self.has_env_var = true;
                    }
                }
                ExprKind::MethodCall(..) => {
                    self.has_call = true;
                }
                _ => {}
            }
            intravisit::walk_expr(self, expr);
        }
    }
    let output = tcx
        .fn_sig(def_id)
        .instantiate_identity()
        .skip_normalization()
        .skip_binder()
        .output();
    let gate_output = match output.kind() {
        ty::Bool => true,
        ty::Adt(adt, _) => {
            tcx.is_diagnostic_item(sym::Option, adt.did())
                || tcx.is_diagnostic_item(sym::Result, adt.did())
        }
        _ => false,
    };
    if !gate_output {
        return None;
    }
    let mut scan = HelperScan {
        tcx,
        typeck,
        has_loop: false,
        has_env_var: false,
        has_call: false,
    };
    scan.visit_expr(body.value);
    if scan.has_loop {
        None
    } else if scan.has_env_var {
        Some(ClockContextKind::EnvGateHelper)
    } else if scan.has_call {
        Some(ClockContextKind::EnvGateCandidate)
    } else {
        None
    }
}

fn is_env_var(tcx: TyCtxt<'_>, did: DefId) -> bool {
    const ENV_VARS: &[&str] = &["std::env::var", "std::env::var_os"];
    tcx.crate_name(did.krate) == sym::std
        && paths::lookup(tcx, did, ENV_VARS, |path| *path).is_some()
}

fn test_blocks<'tcx>(tcx: TyCtxt<'tcx>, body: &'tcx Body<'tcx>) -> Vec<&'tcx Block<'tcx>> {
    let mut blocks = Vec::new();
    if let ExprKind::Block(block, _) = body.value.kind {
        blocks.push(block);
    }
    if let Some(mut value) = hir_util::first_async_body(tcx, body.value) {
        loop {
            match value.kind {
                ExprKind::DropTemps(inner) => value = inner,
                ExprKind::Block(block, _) => {
                    blocks.push(block);
                    match block.expr {
                        Some(tail) => value = tail,
                        None => break,
                    }
                }
                _ => break,
            }
        }
    }
    blocks
}

fn early_return_guards<'tcx>(block: &'tcx Block<'tcx>) -> impl Iterator<Item = &'tcx Expr<'tcx>> {
    block.stmts.iter().filter_map(|stmt| match stmt.kind {
        StmtKind::Let(local) if local.els.is_some_and(block_returns_without_panic) => local.init,
        StmtKind::Let(local) => local.init.and_then(try_desugar_operand),
        StmtKind::Semi(expr) | StmtKind::Expr(expr) => match expr.kind {
            ExprKind::If(cond, then, None) if expr_returns_without_panic(then) => Some(cond),
            ExprKind::Match(scrutinee, arms, MatchSource::Normal)
                if arms.iter().any(|arm| expr_returns_without_panic(arm.body)) =>
            {
                Some(scrutinee)
            }
            _ => try_desugar_operand(expr),
        },
        StmtKind::Item(_) => None,
    })
}

fn try_desugar_operand<'tcx>(mut expr: &'tcx Expr<'tcx>) -> Option<&'tcx Expr<'tcx>> {
    while let ExprKind::DropTemps(inner) = expr.kind {
        expr = inner;
    }
    let ExprKind::Match(scrutinee, _, MatchSource::TryDesugar(_)) = expr.kind else {
        return None;
    };
    match scrutinee.kind {
        ExprKind::Call(_, [arg]) => Some(arg),
        _ => Some(scrutinee),
    }
}

fn block_returns_without_panic(block: &Block<'_>) -> bool {
    let mut finder = EarlyReturn {
        has_ret: false,
        has_panic: false,
    };
    finder.visit_block(block);
    finder.has_ret && !finder.has_panic
}

fn expr_returns_without_panic(expr: &Expr<'_>) -> bool {
    let mut finder = EarlyReturn {
        has_ret: false,
        has_panic: false,
    };
    finder.visit_expr(expr);
    finder.has_ret && !finder.has_panic
}

struct EarlyReturn {
    has_ret: bool,
    has_panic: bool,
}

impl<'tcx> Visitor<'tcx> for EarlyReturn {
    fn visit_expr(&mut self, expr: &'tcx Expr<'tcx>) {
        if let ExprKind::Ret(_) = expr.kind {
            self.has_ret = true;
        }
        if expr.span.from_expansion()
            && matches!(
                expr.span.ctxt().outer_expn_data().kind,
                ExpnKind::Macro(MacroKind::Bang, name)
                    if matches!(name.as_str(), "panic" | "unreachable" | "todo" | "unimplemented")
            )
        {
            self.has_panic = true;
        }
        if !matches!(expr.kind, ExprKind::Closure(_)) {
            intravisit::walk_expr(self, expr);
        }
    }
}
