use rustc_ast::LitKind;
use rustc_ast::token::TokenKind;
use rustc_ast::tokenstream::TokenTree;
use rustc_attr_ir::{AttrArgs, Attribute};
use rustc_hir::def::DefKind;
use rustc_hir::def_id::DefId;
use rustc_hir::intravisit::{self, Visitor};
use rustc_hir::{
    BinOpKind, Block, Expr, ExprKind, HirId, LoopSource, MatchSource, Node, PatKind, QPath,
    StmtKind,
};
use rustc_middle::ty::{self, TyCtxt, TypeckResults};
use rustc_span::{ExpnKind, MacroKind, Span, sym};

use korsai::models::schema::ActiveModels;

use crate::{errors, hir_util, paths};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Clock {
    /// A real wait: the test synchronizes on wall-clock time.
    Sleep,
    /// A real timestamp: flaky only when a measurement from it is asserted on.
    Now,
    /// `tokio::time::pause` / `advance`: Tokio's clock is fake from here on.
    Fake,
}

const STD_CLOCKS: &[(&str, Clock)] = &[
    ("std::thread::sleep", Clock::Sleep),
    ("std::thread::sleep_ms", Clock::Sleep),
    ("std::thread::park_timeout", Clock::Sleep),
    ("std::time::Instant::now", Clock::Now),
    ("std::time::SystemTime::now", Clock::Now),
];

pub fn keeping_time<'tcx>(
    tcx: TyCtxt<'tcx>,
    typeck: Option<&TypeckResults<'tcx>>,
    def_id: DefId,
    call: &Expr<'_>,
    models: &ActiveModels,
) -> Option<(String, Clock)> {
    if tcx.crate_name(def_id.krate) == sym::std
        && let Some(&(path, clock)) = paths::lookup(tcx, def_id, STD_CLOCKS, |(path, _)| path)
    {
        return Some((path.to_owned(), clock));
    }
    if let Some(pat) = paths::lookup_call(tcx, typeck, def_id, call, &models.time_in_test.sleep) {
        return Some((paths::display_matched_call(tcx, def_id, pat), Clock::Sleep));
    }
    if let Some(pat) = paths::lookup_call(tcx, typeck, def_id, call, &models.time_in_test.now) {
        return Some((paths::display_matched_call(tcx, def_id, pat), Clock::Now));
    }
    if let Some(pat) = paths::lookup_call(tcx, typeck, def_id, call, &models.time_in_test.fake) {
        return Some((paths::display_matched_call(tcx, def_id, pat), Clock::Fake));
    }
    None
}

pub fn is_tokio_start_paused_true<'tcx>(
    tcx: TyCtxt<'tcx>,
    def_id: DefId,
    args: &[Expr<'tcx>],
) -> bool {
    if tcx.crate_name(def_id.krate).as_str() != "tokio"
        || tcx.item_name(def_id).as_str() != "start_paused"
    {
        return false;
    }
    matches!(
        args.first().map(|arg| &arg.kind),
        Some(ExprKind::Lit(lit)) if matches!(lit.node, LitKind::Bool(true))
    )
}

/// `start.elapsed()` or `later.duration_since(start)` on a std or modeled clock (a
/// `duration_since(UNIX_EPOCH)` timestamp is a nonce, not a measurement).
pub fn is_measurement(
    tcx: TyCtxt<'_>,
    def_id: DefId,
    args: &[Expr<'_>],
    models: &ActiveModels,
) -> bool {
    let krate = tcx.crate_name(def_id.krate);
    let known_clock = krate == sym::std || is_modeled_clock_owner(tcx, def_id, models);
    if !known_clock {
        return false;
    }
    match tcx.item_name(def_id).as_str() {
        "elapsed" => true,
        "duration_since"
        | "checked_duration_since"
        | "saturating_duration_since"
        | "signed_duration_since" => !args.first().is_some_and(references_unix_epoch),
        _ => false,
    }
}

fn is_modeled_clock_owner(tcx: TyCtxt<'_>, def_id: DefId, models: &ActiveModels) -> bool {
    if models.time_in_test.clocks.is_empty() {
        return false;
    }
    let krate = tcx.crate_name(def_id.krate);
    if models.time_in_test.clocks.contains(krate.as_str()) {
        return true;
    }
    let Some(parent) = tcx.opt_parent(def_id) else {
        return false;
    };
    if matches!(tcx.def_kind(parent), DefKind::Impl { .. }) {
        let self_ty = tcx
            .type_of(parent)
            .instantiate_identity()
            .skip_normalization();
        if let ty::Adt(adt, _) = self_ty.peel_refs().kind() {
            return paths::lookup_set(tcx, adt.did(), &models.time_in_test.clocks).is_some();
        }
    }
    false
}

/// Whether the expression sits inside an `assert!`-family macro (`assert_eq!`,
/// `debug_assert!`, `pretty_assertions::assert_eq!`, ...).
pub fn in_assertion(tcx: TyCtxt<'_>, hir_id: HirId) -> bool {
    for (_, node) in tcx.hir_parent_iter(hir_id).take(24) {
        match node {
            Node::Expr(expr) if from_assert_macro(expr.span) => return true,
            Node::Item(_) | Node::ImplItem(_) | Node::TraitItem(_) => return false,
            _ => {}
        }
    }
    false
}

fn from_assert_macro(span: Span) -> bool {
    hir_util::expn_chain(span, 8).any(|expn| {
        matches!(
            expn.kind,
            ExpnKind::Macro(MacroKind::Bang, name)
                if name.as_str().starts_with("assert")
                    || name.as_str().starts_with("debug_assert")
        )
    })
}

/// The local a measurement is stored in: `let took = start.elapsed().as_millis();`.
pub fn measured_binding(tcx: TyCtxt<'_>, hir_id: HirId) -> Option<HirId> {
    for (_, node) in tcx.hir_parent_iter(hir_id).take(8) {
        match node {
            Node::Expr(_) => {}
            Node::LetStmt(local) => {
                return match local.pat.kind {
                    PatKind::Binding(_, binding, _, None) => Some(binding),
                    _ => None,
                };
            }
            _ => return None,
        }
    }
    None
}

fn references_unix_epoch(expr: &Expr<'_>) -> bool {
    match &expr.kind {
        ExprKind::Path(qpath) => last_segment_name(qpath) == Some("UNIX_EPOCH"),
        ExprKind::AddrOf(_, _, inner) | ExprKind::DropTemps(inner) => references_unix_epoch(inner),
        _ => false,
    }
}

pub fn waits_zero(args: &[Expr<'_>]) -> bool {
    args.last().is_some_and(written_zero)
}

fn written_zero(expr: &Expr<'_>) -> bool {
    match &expr.kind {
        ExprKind::Lit(lit) => match lit.node {
            LitKind::Int(val, _) => val.get() == 0,
            LitKind::Float(sym, _) => {
                let s = sym.as_str();
                s.contains('0') && s.bytes().all(|b| matches!(b, b'0' | b'.' | b'_'))
            }
            _ => false,
        },
        ExprKind::Path(qpath) => {
            last_segment_name(qpath).is_some_and(|name| matches!(name, "ZERO" | "zero"))
        }
        ExprKind::Field(_, ident) => matches!(ident.as_str(), "ZERO" | "zero"),
        ExprKind::Call(_, args) => matches!(args, [only] if written_zero(only)),
        ExprKind::DropTemps(inner) => written_zero(inner),
        _ => false,
    }
}

fn last_segment_name<'a>(qpath: &'a QPath<'a>) -> Option<&'a str> {
    match qpath {
        QPath::Resolved(_, path) => path.segments.last().map(|s| s.ident.as_str()),
        QPath::TypeRelative(_, seg) => Some(seg.ident.as_str()),
    }
}

/// `#[tokio::test(start_paused = true)]` (or any `#[...::test(..)]` with that argument), read
/// from the attribute's tokens.
pub fn starts_paused_attr(attrs: &[Attribute]) -> bool {
    attrs.iter().any(|attr| {
        let Attribute::Tool { item, .. } = attr else {
            return false;
        };
        if item
            .path
            .segments
            .last()
            .is_none_or(|seg| seg.as_str() != "test")
        {
            return false;
        }
        let AttrArgs::Delimited(args) = &item.args else {
            return false;
        };
        let tokens: Vec<&TokenKind> = args
            .tokens
            .iter()
            .filter_map(|tree| match tree {
                TokenTree::Token(token, _) => Some(&token.kind),
                TokenTree::Delimited(..) => None,
            })
            .collect();
        tokens.windows(3).any(|window| {
            matches!(
                window,
                [TokenKind::Ident(key, _), TokenKind::Eq, TokenKind::Ident(value, _)]
                    if key.as_str() == "start_paused" && value.as_str() == "true"
            )
        })
    })
}

/// Real external/concurrent I/O where `#[tokio::test(start_paused = true)]` auto-advances
/// past in-flight work and fires timeouts prematurely.
pub fn real_io_call<'tcx>(
    tcx: TyCtxt<'tcx>,
    typeck: Option<&TypeckResults<'tcx>>,
    def_id: DefId,
    call: &Expr<'_>,
    models: &ActiveModels,
) -> Option<String> {
    const STD_EXACT: &[&str] = &[
        "std::process::Command::spawn",
        "std::process::Command::output",
        "std::process::Command::status",
        "std::thread::spawn",
        "std::thread::Builder::spawn",
    ];
    if tcx.crate_name(def_id.krate) == sym::std {
        if let Some(&hit) = paths::lookup(tcx, def_id, STD_EXACT, |path| *path) {
            return Some(hit.to_owned());
        }
        if errors::in_module(tcx, def_id, "net")
            && let Some(ty) = paths::owner_name(tcx, def_id)
            && matches!(
                ty.as_str(),
                "TcpStream"
                    | "TcpListener"
                    | "TcpSocket"
                    | "UdpSocket"
                    | "UnixStream"
                    | "UnixListener"
                    | "UnixDatagram"
                    | "ToSocketAddrs"
            )
        {
            return Some(format!("std::net::{ty}::{}", tcx.item_name(def_id)));
        }
    }
    paths::lookup_call(tcx, typeck, def_id, call, &models.time_in_test.real_io)
        .map(|pat| paths::display_matched_call(tcx, def_id, pat))
}

/// Whether `hir_id` sits inside a bounded polling loop: a loop with a conditional early exit
/// (`break`/`return` or a non-time `while` condition) and a bound (an `elapsed`/`duration_since`/
/// `Instant::now` deadline check, an enclosing `tokio::time::timeout`, or a `for` range).
pub fn in_bounded_poll_loop<'tcx>(
    tcx: TyCtxt<'tcx>,
    typeck: &TypeckResults<'tcx>,
    hir_id: HirId,
    models: &ActiveModels,
) -> bool {
    for (_, node) in tcx.hir_parent_iter(hir_id) {
        match node {
            Node::Expr(
                loop_expr @ Expr {
                    kind: ExprKind::Loop(block, _, source, _),
                    ..
                },
            ) => {
                if is_bounded_poll_loop(tcx, typeck, loop_expr, block, *source, models) {
                    return true;
                }
            }
            Node::Expr(Expr {
                kind: ExprKind::Closure(closure),
                ..
            }) if !hir_util::is_async_closure(closure.kind) => return false,
            Node::Item(_) | Node::ImplItem(_) | Node::TraitItem(_) => return false,
            _ => {}
        }
    }
    false
}

fn is_bounded_poll_loop<'tcx>(
    tcx: TyCtxt<'tcx>,
    typeck: &TypeckResults<'tcx>,
    loop_expr: &'tcx Expr<'tcx>,
    block: &'tcx Block<'tcx>,
    source: LoopSource,
    models: &ActiveModels,
) -> bool {
    match source {
        LoopSource::Loop => {
            has_conditional_exit_block(block)
                && (has_deadline_in_block(tcx, typeck, block, models)
                    || enclosed_in_timeout(tcx, typeck, loop_expr.hir_id, models))
        }
        LoopSource::While => {
            let Some(Expr {
                kind: ExprKind::If(cond, body, _),
                ..
            }) = loop_body_expr(block)
            else {
                return false;
            };
            let bounded = has_deadline_in_expr(tcx, typeck, cond, models)
                || has_deadline_in_expr(tcx, typeck, body, models)
                || enclosed_in_timeout(tcx, typeck, loop_expr.hir_id, models);
            let exits_on_condition =
                !is_pure_time_cond(tcx, typeck, cond, models) || has_conditional_exit_expr(body);
            bounded && exits_on_condition
        }
        LoopSource::ForLoop => for_loop_body(block).is_some_and(has_conditional_exit_expr),
    }
}

fn loop_body_expr<'tcx>(block: &'tcx Block<'tcx>) -> Option<&'tcx Expr<'tcx>> {
    block.expr.or_else(|| {
        block.stmts.last().and_then(|stmt| match stmt.kind {
            StmtKind::Semi(expr) | StmtKind::Expr(expr) => Some(expr),
            _ => None,
        })
    })
}

/// The user-written body of a desugared `for` loop (`Match(next, [None => break, Some => body])`).
fn for_loop_body<'tcx>(block: &'tcx Block<'tcx>) -> Option<&'tcx Expr<'tcx>> {
    let inner = loop_body_expr(block)?;
    let ExprKind::Match(_, arms, MatchSource::ForLoopDesugar) = inner.kind else {
        return None;
    };
    arms.iter()
        .find(|arm| !matches!(arm.body.kind, ExprKind::Break(..)))
        .map(|arm| arm.body)
}

fn has_conditional_exit_block<'tcx>(block: &'tcx Block<'tcx>) -> bool {
    let mut finder = ConditionalExit {
        in_branch: false,
        found: false,
    };
    finder.visit_block(block);
    finder.found
}

fn has_conditional_exit_expr<'tcx>(expr: &'tcx Expr<'tcx>) -> bool {
    let mut finder = ConditionalExit {
        in_branch: false,
        found: false,
    };
    finder.visit_expr(expr);
    finder.found
}

struct ConditionalExit {
    in_branch: bool,
    found: bool,
}

impl<'tcx> Visitor<'tcx> for ConditionalExit {
    fn visit_stmt(&mut self, stmt: &'tcx rustc_hir::Stmt<'tcx>) {
        if self.found {
            return;
        }
        if let StmtKind::Let(local) = stmt.kind
            && let Some(els) = local.els
        {
            if let Some(init) = local.init {
                self.visit_expr(init);
            }
            let prev = self.in_branch;
            self.in_branch = true;
            self.visit_block(els);
            self.in_branch = prev;
            return;
        }
        intravisit::walk_stmt(self, stmt);
    }

    fn visit_expr(&mut self, expr: &'tcx Expr<'tcx>) {
        if self.found {
            return;
        }
        match expr.kind {
            ExprKind::Break(..) | ExprKind::Ret(..) if self.in_branch => {
                self.found = true;
            }
            ExprKind::If(cond, then, otherwise) => {
                self.visit_expr(cond);
                let prev = self.in_branch;
                self.in_branch = true;
                self.visit_expr(then);
                if let Some(otherwise) = otherwise {
                    self.visit_expr(otherwise);
                }
                self.in_branch = prev;
            }
            ExprKind::Match(scrutinee, arms, MatchSource::Normal) => {
                self.visit_expr(scrutinee);
                let prev = self.in_branch;
                self.in_branch = true;
                for arm in arms {
                    self.visit_expr(arm.body);
                }
                self.in_branch = prev;
            }
            // Do not cross into nested loops or non-async closures.
            ExprKind::Loop(..) | ExprKind::Closure(..) => {}
            _ => intravisit::walk_expr(self, expr),
        }
    }
}

fn has_deadline_in_block<'tcx>(
    tcx: TyCtxt<'tcx>,
    typeck: &TypeckResults<'tcx>,
    block: &'tcx Block<'tcx>,
    models: &ActiveModels,
) -> bool {
    let mut finder = DeadlineCheck {
        tcx,
        typeck,
        models,
        found: false,
    };
    finder.visit_block(block);
    finder.found
}

fn has_deadline_in_expr<'tcx>(
    tcx: TyCtxt<'tcx>,
    typeck: &TypeckResults<'tcx>,
    expr: &'tcx Expr<'tcx>,
    models: &ActiveModels,
) -> bool {
    let mut finder = DeadlineCheck {
        tcx,
        typeck,
        models,
        found: false,
    };
    finder.visit_expr(expr);
    finder.found
}

struct DeadlineCheck<'a, 'tcx> {
    tcx: TyCtxt<'tcx>,
    typeck: &'a TypeckResults<'tcx>,
    models: &'a ActiveModels,
    found: bool,
}

impl<'tcx> Visitor<'tcx> for DeadlineCheck<'_, 'tcx> {
    fn visit_expr(&mut self, expr: &'tcx Expr<'tcx>) {
        if self.found {
            return;
        }
        match expr.kind {
            ExprKind::MethodCall(_, _, args, _)
                if self.typeck.hir_owner == expr.hir_id.owner
                    && self
                        .typeck
                        .type_dependent_def_id(expr.hir_id)
                        .is_some_and(|did| is_measurement(self.tcx, did, args, self.models)) =>
            {
                self.found = true;
                return;
            }
            ExprKind::Call(callee, _)
                if paths::fn_def(self.typeck, callee).is_some_and(|did| {
                    matches!(
                        keeping_time(self.tcx, Some(self.typeck), did, expr, self.models),
                        Some((_, Clock::Now))
                    )
                }) =>
            {
                self.found = true;
                return;
            }
            ExprKind::Closure(_) => return,
            _ => {}
        }
        intravisit::walk_expr(self, expr);
    }
}

/// Whether a `while` condition only checks a clock deadline (`while start.elapsed() < d` or
/// `while Instant::now() < deadline`), without polling any other state.
fn is_pure_time_cond<'tcx>(
    tcx: TyCtxt<'tcx>,
    typeck: &TypeckResults<'tcx>,
    mut cond: &'tcx Expr<'tcx>,
    models: &ActiveModels,
) -> bool {
    loop {
        match cond.kind {
            ExprKind::DropTemps(inner) => cond = inner,
            ExprKind::Binary(op, left, right) => {
                return match op.node {
                    BinOpKind::And | BinOpKind::Or => {
                        is_pure_time_cond(tcx, typeck, left, models)
                            && is_pure_time_cond(tcx, typeck, right, models)
                    }
                    BinOpKind::Lt | BinOpKind::Le | BinOpKind::Gt | BinOpKind::Ge => {
                        has_deadline_in_expr(tcx, typeck, left, models)
                            || has_deadline_in_expr(tcx, typeck, right, models)
                    }
                    _ => false,
                };
            }
            _ => return false,
        }
    }
}

/// Whether `hir_id` sits inside an argument to a modeled timeout wrapper (`tokio::time::timeout`, ...).
fn enclosed_in_timeout(
    tcx: TyCtxt<'_>,
    typeck: &TypeckResults<'_>,
    hir_id: HirId,
    models: &ActiveModels,
) -> bool {
    for (_, node) in tcx.hir_parent_iter(hir_id).take(32) {
        match node {
            Node::Expr(Expr {
                kind: ExprKind::Call(callee, _),
                ..
            }) if paths::fn_def(typeck, callee).is_some_and(|did| {
                paths::lookup_set(tcx, did, &models.time_in_test.timeouts).is_some()
            }) =>
            {
                return true;
            }
            Node::Expr(Expr {
                kind: ExprKind::Closure(closure),
                ..
            }) if !hir_util::is_async_closure(closure.kind) => return false,
            Node::Item(_) | Node::ImplItem(_) | Node::TraitItem(_) => return false,
            _ => {}
        }
    }
    false
}
