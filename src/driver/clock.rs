use rustc_ast::LitKind;
use rustc_ast::token::TokenKind;
use rustc_ast::tokenstream::TokenTree;
use rustc_attr_ir::{AttrArgs, Attribute};
use rustc_hir::def_id::{DefId, LocalDefId};
use rustc_hir::intravisit::{self, Visitor};
use rustc_hir::{
    BinOpKind, Block, Body, Expr, ExprKind, HirId, LoopSource, MatchSource, Node, PatKind, QPath,
    StmtKind,
};
use rustc_middle::ty::{self, TyCtxt, TypeckResults};
use rustc_span::{ExpnKind, MacroKind, Span, sym};

use korsai::wire::CanonicalKey;

use super::keys::KeyBuilder;
use super::{blocking, errors, paths};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Clock {
    /// A real wait: the test synchronizes on wall-clock time.
    Sleep,
    /// A real timestamp: flaky only when a measurement from it is asserted on.
    Now,
    /// `tokio::time::pause` / `advance`: Tokio's clock is fake from here on.
    Fake,
}

const TABLE: &[(&str, Clock)] = &[
    ("std::thread::sleep", Clock::Sleep),
    ("std::thread::sleep_ms", Clock::Sleep),
    ("std::thread::park_timeout", Clock::Sleep),
    ("std::time::Instant::now", Clock::Now),
    ("std::time::SystemTime::now", Clock::Now),
    ("tokio::time::sleep", Clock::Sleep),
    ("tokio::time::sleep_until", Clock::Sleep),
    ("tokio::time::interval", Clock::Sleep),
    ("tokio::time::interval_at", Clock::Sleep),
    ("tokio::time::Instant::now", Clock::Now),
    ("async_std::task::sleep", Clock::Sleep),
    ("chrono::Utc::now", Clock::Now),
    ("chrono::Local::now", Clock::Now),
    ("tokio::time::pause", Clock::Fake),
    ("tokio::time::advance", Clock::Fake),
];

pub fn keeping_time(tcx: TyCtxt<'_>, def_id: DefId) -> Option<(&'static str, Clock)> {
    paths::lookup(tcx, def_id, TABLE, |(path, _)| path).copied()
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

/// `start.elapsed()` or `later.duration_since(start)` on a std or Tokio clock (a
/// `duration_since(UNIX_EPOCH)` timestamp is a nonce, not a measurement).
pub fn is_measurement(tcx: TyCtxt<'_>, def_id: DefId, args: &[Expr<'_>]) -> bool {
    if !matches!(tcx.crate_name(def_id.krate).as_str(), "std" | "tokio") {
        return false;
    }
    match tcx.item_name(def_id).as_str() {
        "elapsed" => true,
        "duration_since" | "checked_duration_since" | "saturating_duration_since" => {
            !args.first().is_some_and(references_unix_epoch)
        }
        _ => false,
    }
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

fn from_assert_macro(mut span: Span) -> bool {
    for _ in 0..8 {
        if !span.from_expansion() {
            return false;
        }
        let expn = span.ctxt().outer_expn_data();
        if let ExpnKind::Macro(MacroKind::Bang, name) = expn.kind
            && (name.as_str().starts_with("assert") || name.as_str().starts_with("debug_assert"))
        {
            return true;
        }
        span = expn.call_site;
    }
    false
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

/// A system wall-clock read that a paused Tokio clock does not advance.
pub fn wall_clock_call(tcx: TyCtxt<'_>, def_id: DefId) -> Option<&'static str> {
    keeping_time(tcx, def_id)
        .filter(|(path, clock)| *clock == Clock::Now && !path.starts_with("tokio::"))
        .map(|(path, _)| path)
}

/// Real external/concurrent I/O where `#[tokio::test(start_paused = true)]` auto-advances
/// past in-flight work and fires timeouts prematurely.
pub fn real_io_call(tcx: TyCtxt<'_>, def_id: DefId) -> Option<String> {
    const EXACT: &[&str] = &[
        "std::process::Command::spawn",
        "std::process::Command::output",
        "std::process::Command::status",
        "std::thread::spawn",
        "std::thread::Builder::spawn",
        "tokio::process::Command::spawn",
        "tokio::process::Command::output",
        "tokio::process::Command::status",
        "tokio::task::spawn_blocking",
        "tokio::task::block_in_place",
        "tokio::runtime::Handle::spawn_blocking",
        "tokio::net::lookup_host",
        "axum::serve",
    ];
    if let Some(&hit) = paths::lookup(tcx, def_id, EXACT, |path| *path) {
        return Some(hit.to_owned());
    }
    let krate = tcx.crate_name(def_id.krate);
    let krate = krate.as_str();
    let name = tcx.item_name(def_id);
    let name = name.as_str();
    if matches!(krate, "std" | "tokio")
        && errors::in_module(tcx, def_id, "net")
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
        return Some(format!("{krate}::net::{ty}::{name}"));
    }
    if krate == "tokio" && errors::in_module(tcx, def_id, "fs") {
        return Some(match paths::owner_name(tcx, def_id) {
            Some(ty) => format!("tokio::fs::{ty}::{name}"),
            None => format!("tokio::fs::{name}"),
        });
    }
    let matched = match krate {
        "reqwest" => matches!(name, "get" | "send" | "execute"),
        "hyper" | "hyper_util" => matches!(name, "handshake" | "serve_connection" | "send_request"),
        "tonic" => matches!(
            name,
            "connect" | "connect_lazy" | "serve" | "serve_with_incoming"
        ),
        "tokio_tungstenite" | "tungstenite" => {
            matches!(
                name,
                "connect_async" | "accept_async" | "connect" | "accept"
            )
        }
        "ureq" => matches!(
            name,
            "get" | "post" | "put" | "delete" | "call" | "send" | "run"
        ),
        "sqlx" | "sqlx_core" | "sqlx_postgres" | "sqlx_sqlite" | "sqlx_mysql" => matches!(
            name,
            "connect"
                | "connect_with"
                | "connect_lazy"
                | "connect_lazy_with"
                | "execute"
                | "fetch"
                | "fetch_one"
                | "fetch_all"
                | "fetch_optional"
                | "begin"
                | "acquire"
                | "run"
        ),
        "tokio_postgres" => matches!(
            name,
            "connect" | "query" | "query_one" | "query_opt" | "execute"
        ),
        "rusqlite" => matches!(name, "open" | "open_with_flags" | "execute" | "query_row"),
        "redis" => matches!(
            name,
            "open" | "get_connection" | "get_multiplexed_async_connection"
        ),
        _ => false,
    };
    if matched {
        return Some(match paths::owner_name(tcx, def_id) {
            Some(ty) => format!("{krate}::{ty}::{name}"),
            None => format!("{krate}::{name}"),
        });
    }
    None
}

/// Whether `hir_id` sits inside a bounded polling loop: a loop with a conditional early exit
/// (`break`/`return` or a non-time `while` condition) and a bound (an `elapsed`/`duration_since`/
/// `Instant::now` deadline check, an enclosing `tokio::time::timeout`, or a `for` range).
pub fn in_bounded_poll_loop<'tcx>(
    tcx: TyCtxt<'tcx>,
    typeck: &TypeckResults<'tcx>,
    hir_id: HirId,
) -> bool {
    for (_, node) in tcx.hir_parent_iter(hir_id) {
        match node {
            Node::Expr(
                loop_expr @ Expr {
                    kind: ExprKind::Loop(block, _, source, _),
                    ..
                },
            ) => {
                if is_bounded_poll_loop(tcx, typeck, loop_expr, block, *source) {
                    return true;
                }
            }
            Node::Expr(Expr {
                kind: ExprKind::Closure(closure),
                ..
            }) if !blocking::is_async_closure(closure.kind) => return false,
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
) -> bool {
    match source {
        LoopSource::Loop => {
            has_conditional_exit_block(block)
                && (has_deadline_in_block(tcx, typeck, block)
                    || enclosed_in_timeout(tcx, typeck, loop_expr.hir_id))
        }
        LoopSource::While => {
            let Some(Expr {
                kind: ExprKind::If(cond, body, _),
                ..
            }) = loop_body_expr(block)
            else {
                return false;
            };
            let bounded = has_deadline_in_expr(tcx, typeck, cond)
                || has_deadline_in_expr(tcx, typeck, body)
                || enclosed_in_timeout(tcx, typeck, loop_expr.hir_id);
            let exits_on_condition =
                !is_pure_time_cond(tcx, typeck, cond) || has_conditional_exit_expr(body);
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
) -> bool {
    let mut finder = DeadlineCheck {
        tcx,
        typeck,
        found: false,
    };
    finder.visit_block(block);
    finder.found
}

fn has_deadline_in_expr<'tcx>(
    tcx: TyCtxt<'tcx>,
    typeck: &TypeckResults<'tcx>,
    expr: &'tcx Expr<'tcx>,
) -> bool {
    let mut finder = DeadlineCheck {
        tcx,
        typeck,
        found: false,
    };
    finder.visit_expr(expr);
    finder.found
}

struct DeadlineCheck<'a, 'tcx> {
    tcx: TyCtxt<'tcx>,
    typeck: &'a TypeckResults<'tcx>,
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
                        .is_some_and(|did| is_measurement(self.tcx, did, args)) =>
            {
                self.found = true;
                return;
            }
            ExprKind::Call(callee, _)
                if errors::fn_def(self.typeck, callee).is_some_and(|did| {
                    matches!(keeping_time(self.tcx, did), Some((_, Clock::Now)))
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
) -> bool {
    loop {
        match cond.kind {
            ExprKind::DropTemps(inner) => cond = inner,
            ExprKind::Binary(op, left, right) => {
                return match op.node {
                    BinOpKind::And | BinOpKind::Or => {
                        is_pure_time_cond(tcx, typeck, left)
                            && is_pure_time_cond(tcx, typeck, right)
                    }
                    BinOpKind::Lt | BinOpKind::Le | BinOpKind::Gt | BinOpKind::Ge => {
                        has_deadline_in_expr(tcx, typeck, left)
                            || has_deadline_in_expr(tcx, typeck, right)
                    }
                    _ => false,
                };
            }
            _ => return false,
        }
    }
}

/// Whether `hir_id` sits inside an argument to `tokio::time::timeout` / `timeout_at`.
fn enclosed_in_timeout(tcx: TyCtxt<'_>, typeck: &TypeckResults<'_>, hir_id: HirId) -> bool {
    const TIMEOUTS: &[&str] = &["tokio::time::timeout", "tokio::time::timeout_at"];
    for (_, node) in tcx.hir_parent_iter(hir_id).take(32) {
        match node {
            Node::Expr(Expr {
                kind: ExprKind::Call(callee, _),
                ..
            }) if errors::fn_def(typeck, callee)
                .is_some_and(|did| paths::lookup(tcx, did, TIMEOUTS, |path| *path).is_some()) =>
            {
                return true;
            }
            Node::Expr(Expr {
                kind: ExprKind::Closure(closure),
                ..
            }) if !blocking::is_async_closure(closure.kind) => return false,
            Node::Item(_) | Node::ImplItem(_) | Node::TraitItem(_) => return false,
            _ => {}
        }
    }
    false
}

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
            let did = match expr.kind {
                ExprKind::Call(callee, _) => errors::fn_def(self.typeck, callee),
                ExprKind::MethodCall(..) if self.typeck.hir_owner == expr.hir_id.owner => {
                    self.typeck.type_dependent_def_id(expr.hir_id)
                }
                _ => None,
            };
            if let Some(did) = did {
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

/// Whether a non-test helper can act as a live-test env gate: either it reads
/// `std::env::var`/`var_os` directly, or it wraps another helper without loops.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum EnvGateHelper {
    Direct,
    Wrapper,
}

/// A non-test helper whose return type is `bool`, `Option` or `Result`, has no loops, and
/// reads `std::env::var` or `std::env::var_os` directly or via another helper.
pub fn env_gate_helper<'tcx>(
    tcx: TyCtxt<'tcx>,
    typeck: &TypeckResults<'tcx>,
    def_id: LocalDefId,
    body: &'tcx Body<'tcx>,
) -> Option<EnvGateHelper> {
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
                        && errors::fn_def(self.typeck, callee)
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
        Some(EnvGateHelper::Direct)
    } else if scan.has_call {
        Some(EnvGateHelper::Wrapper)
    } else {
        None
    }
}

fn is_env_var(tcx: TyCtxt<'_>, did: DefId) -> bool {
    const ENV_VARS: &[&str] = &["std::env::var", "std::env::var_os"];
    paths::lookup(tcx, did, ENV_VARS, |path| *path).is_some()
}

fn test_blocks<'tcx>(tcx: TyCtxt<'tcx>, body: &'tcx Body<'tcx>) -> Vec<&'tcx Block<'tcx>> {
    let mut blocks = Vec::new();
    if let ExprKind::Block(block, _) = body.value.kind {
        blocks.push(block);
    }
    if let Some(mut value) = blocking::first_async_body(tcx, body.value) {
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
