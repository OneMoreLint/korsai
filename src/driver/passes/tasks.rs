//! `detached-fallible-task` facts: spawned tasks and threads whose fallible output is lost
//! because their handle is dropped.

use std::path::Path;

use rustc_attr_ir::LangItem;
use rustc_hir::def::{DefKind, Res};
use rustc_hir::def_id::{DefId, LocalDefId};
use rustc_hir::intravisit::{self, Visitor};
use rustc_hir::{self as hir, Expr, ExprKind, MatchSource, Node, PatKind, QPath, StmtKind};
use rustc_middle::hir::nested_filter;
use rustc_middle::ty::{self, Ty, TyCtxt, TypeckResults};
use rustc_span::{Span, sym};

use korsai::wire::{CanonicalKey, RawDetachedTask};

use crate::errors;
use crate::files::{file_name_to_path, relative_path};
use crate::keys::KeyBuilder;
use crate::types;

/// Crates whose `spawn`, `spawn_local` and `spawn_blocking` return a `JoinHandle` that
/// detaches the task when dropped.
const SPAWNER_CRATES: [&str; 3] = ["std", "tokio", "async_std"];
const SPAWNERS: [&str; 3] = ["spawn", "spawn_local", "spawn_blocking"];

pub fn collect(tcx: TyCtxt<'_>, keys: &KeyBuilder<'_, '_>, ws_root: &Path) -> Vec<RawDetachedTask> {
    let mut found = Vec::new();
    for owner in tcx.hir_body_owners() {
        let body = tcx.hir_body_owned_by(owner);
        let mut finder = Finder {
            tcx,
            typeck: tcx.typeck(owner),
            sites: Vec::new(),
        };
        finder.visit_body(body);
        for site in finder.sites {
            let Some((file, line, column)) = position(tcx, ws_root, site.span) else {
                continue;
            };
            found.push(RawDetachedTask {
                file,
                line,
                column,
                module: keys.module_path(owner.to_def_id()),
                holder: holder(tcx, keys, owner),
                spawner: site.spawner,
                output: site.output,
                dropped: site.dropped,
                runs: site.runs,
                option_failure: site.option_failure,
            });
        }
    }
    found
}

/// File (relative to the workspace), line and 1-based column of `span`, at the macro call
/// site for code a macro expanded.
pub fn position(tcx: TyCtxt<'_>, ws_root: &Path, span: Span) -> Option<(String, u32, u32)> {
    let span = if span.from_expansion() {
        span.source_callsite()
    } else {
        span
    };
    let loc = tcx.sess.source_map().lookup_char_pos(span.lo());
    let file = relative_path(ws_root, &file_name_to_path(&loc.file.name)?)?;
    let line = u32::try_from(loc.line).unwrap_or(u32::MAX).max(1);
    let column = u32::try_from(loc.col_display + 1).unwrap_or(u32::MAX);
    Some((file, line, column))
}

/// The nearest item with a key that holds `owner` (closures and nested functions speak
/// for the item they are written in).
pub fn holder(
    tcx: TyCtxt<'_>,
    keys: &KeyBuilder<'_, '_>,
    owner: LocalDefId,
) -> Option<CanonicalKey> {
    let mut cursor = Some(owner.to_def_id());
    while let Some(def_id) = cursor {
        if let Some(key) = keys.key_for_def(def_id) {
            return Some(key);
        }
        cursor = tcx.opt_parent(def_id);
    }
    None
}

struct Site {
    span: Span,
    spawner: String,
    output: String,
    dropped: String,
    runs: Option<String>,
    option_failure: Option<u32>,
}

struct Finder<'tcx> {
    tcx: TyCtxt<'tcx>,
    typeck: &'tcx TypeckResults<'tcx>,
    sites: Vec<Site>,
}

impl<'tcx> Visitor<'tcx> for Finder<'tcx> {
    fn visit_expr(&mut self, expr: &'tcx Expr<'tcx>) {
        self.check(expr);
        intravisit::walk_expr(self, expr);
    }
}

impl<'tcx> Finder<'tcx> {
    fn check(&mut self, expr: &'tcx Expr<'tcx>) {
        let (callee, args) = match expr.kind {
            ExprKind::Call(callee, args) => (self.callee(callee), args),
            ExprKind::MethodCall(_, receiver, args, _) => {
                let callee = self.typeck.type_dependent_def_id(expr.hir_id);
                if let Some(detach) = callee.filter(|&did| is_detach(self.tcx, did)) {
                    self.record_detach(expr, detach, receiver);
                    return;
                }
                (callee, args)
            }
            _ => return,
        };
        let Some(callee) = callee.filter(|&did| is_spawner(self.tcx, did)) else {
            return;
        };
        let Some(output) = join_output(self.tcx, self.typeck.expr_ty(expr)) else {
            return;
        };
        let Some(dropped) = drop_site(self.tcx, self.typeck, expr) else {
            return;
        };
        self.record(expr.span, callee, output, dropped, args);
    }

    /// `smol::spawn(fut).detach()`: an `async_task::Task` detached on purpose.
    fn record_detach(&mut self, expr: &'tcx Expr<'tcx>, detach: DefId, receiver: &'tcx Expr<'tcx>) {
        let ty::Adt(_, generics) = self.typeck.expr_ty(receiver).kind() else {
            return;
        };
        let Some(output) = generics.types().next() else {
            return;
        };
        let (spawner, args) = match receiver.kind {
            ExprKind::Call(callee, args) => (self.callee(callee), args),
            ExprKind::MethodCall(_, _, args, _) => {
                (self.typeck.type_dependent_def_id(receiver.hir_id), args)
            }
            _ => (None, &[][..]),
        };
        self.record(
            expr.span,
            spawner.unwrap_or(detach),
            output,
            "detached by `.detach()`".to_owned(),
            args,
        );
    }

    fn record(
        &mut self,
        span: Span,
        spawner: DefId,
        output: Ty<'tcx>,
        dropped: String,
        args: &'tcx [Expr<'tcx>],
    ) {
        let task = args.first();
        let option_failure = if is_fallible(self.tcx, output) {
            None
        } else if is_option(self.tcx, output) {
            // An `Option` output is a failure only when the task bails out with `?` on one.
            let Some(line) = task.and_then(|task| self.option_try(task)) else {
                return;
            };
            Some(line)
        } else {
            return;
        };
        self.sites.push(Site {
            span,
            spawner: plain_path(self.tcx, spawner),
            output: types::text(self.tcx, output),
            dropped,
            runs: task.and_then(|task| self.runs(task)),
            option_failure,
        });
    }

    fn callee(&self, callee: &'tcx Expr<'tcx>) -> Option<DefId> {
        let ExprKind::Path(qpath) = &callee.kind else {
            return None;
        };
        self.typeck.qpath_res(qpath, callee.hir_id).opt_def_id()
    }

    /// The function the task runs when it is a call (`tokio::spawn(worker.run())`).
    fn runs(&self, task: &'tcx Expr<'tcx>) -> Option<String> {
        let callee = match task.kind {
            ExprKind::Call(callee, _) => self.callee(callee),
            ExprKind::MethodCall(..) => self.typeck.type_dependent_def_id(task.hir_id),
            _ => None,
        }?;
        Some(plain_path(self.tcx, callee))
    }

    /// The line of the first `?` applied to an `Option` inside an inline task body.
    fn option_try(&self, task: &'tcx Expr<'tcx>) -> Option<u32> {
        let ExprKind::Closure(closure) = task.kind else {
            return None;
        };
        let mut finder = OptionTry {
            tcx: self.tcx,
            typeck: self.typeck,
            found: None,
        };
        finder.visit_body(self.tcx.hir_body(closure.body));
        let span = finder.found?;
        let loc = self.tcx.sess.source_map().lookup_char_pos(span.lo());
        Some(u32::try_from(loc.line).unwrap_or(u32::MAX))
    }
}

struct OptionTry<'tcx> {
    tcx: TyCtxt<'tcx>,
    typeck: &'tcx TypeckResults<'tcx>,
    found: Option<Span>,
}

impl<'tcx> Visitor<'tcx> for OptionTry<'tcx> {
    type NestedFilter = nested_filter::OnlyBodies;

    fn maybe_tcx(&mut self) -> Self::MaybeTyCtxt {
        self.tcx
    }

    fn visit_expr(&mut self, expr: &'tcx Expr<'tcx>) {
        if self.found.is_some() {
            return;
        }
        if let ExprKind::Match(scrutinee, _, MatchSource::TryDesugar(_)) = expr.kind
            && let ExprKind::Call(_, [tried]) = scrutinee.kind
            && self
                .typeck
                .node_type_opt(tried.hir_id)
                .is_some_and(|ty| is_option(self.tcx, ty))
        {
            self.found = Some(expr.span);
            return;
        }
        intravisit::walk_expr(self, expr);
    }
}

/// `def_path_str` without generic arguments: `async_task::Task::detach`, not
/// `async_task::Task::<T, M>::detach`.
pub fn plain_path(tcx: TyCtxt<'_>, did: DefId) -> String {
    let full = tcx.def_path_str(did);
    let mut plain = String::with_capacity(full.len());
    let mut depth = 0usize;
    for ch in full.chars() {
        match ch {
            '<' => depth += 1,
            '>' => depth = depth.saturating_sub(1),
            _ if depth == 0 => plain.push(ch),
            _ => {}
        }
    }
    plain.replace("::::", "::")
}

fn is_spawner(tcx: TyCtxt<'_>, did: DefId) -> bool {
    matches!(tcx.def_kind(did), DefKind::Fn | DefKind::AssocFn)
        && SPAWNER_CRATES.contains(&tcx.crate_name(did.krate).as_str())
        && SPAWNERS.contains(&tcx.item_name(did).as_str())
}

/// `async_task::Task::detach` (what `smol::spawn` and `async_executor` return).
fn is_detach(tcx: TyCtxt<'_>, did: DefId) -> bool {
    tcx.crate_name(did.krate).as_str() == "async_task"
        && tcx.item_name(did).as_str() == "detach"
        && tcx
            .opt_parent(did)
            .filter(|&parent| matches!(tcx.def_kind(parent), DefKind::Impl { of_trait: false }))
            .is_some_and(|parent| {
                let self_ty = tcx.type_of(parent).instantiate_identity().skip_normalization();
                matches!(self_ty.kind(), ty::Adt(adt, _) if tcx.item_name(adt.did()).as_str() == "Task")
            })
}

/// `T` of the `JoinHandle<T>` a spawner returns, also inside `std::thread::Builder::spawn`'s
/// `io::Result<JoinHandle<T>>`.
fn join_output<'tcx>(tcx: TyCtxt<'tcx>, ty: Ty<'tcx>) -> Option<Ty<'tcx>> {
    let handle = match ty.kind() {
        ty::Adt(adt, generics) if tcx.is_diagnostic_item(sym::Result, adt.did()) => {
            generics.types().next()?
        }
        _ => ty,
    };
    let ty::Adt(adt, generics) = handle.kind() else {
        return None;
    };
    (SPAWNER_CRATES.contains(&tcx.crate_name(adt.did().krate).as_str())
        && tcx.item_name(adt.did()).as_str() == "JoinHandle")
        .then(|| generics.types().next())
        .flatten()
}

/// A `Result` whose error is a real failure (not `Infallible`, `!` or a channel's
/// "the other side is gone").
fn is_fallible<'tcx>(tcx: TyCtxt<'tcx>, ty: Ty<'tcx>) -> bool {
    errors::result_err_ty(tcx, ty).is_some_and(|err| !errors::is_ignored_err_type(tcx, err))
}

fn is_option<'tcx>(tcx: TyCtxt<'tcx>, ty: Ty<'tcx>) -> bool {
    matches!(ty.kind(), ty::Adt(adt, _) if tcx.is_diagnostic_item(sym::Option, adt.did()))
}

/// What becomes of a handle, or of a local that holds handles.
enum Fate {
    /// Awaited, joined, aborted, returned, passed to a function, stored: someone can see the
    /// task's output.
    Kept,
    /// Thrown away; the text says how ("dropped at the end of its statement").
    Lost(String),
    /// Touched by a method that neither keeps nor drops it (`.len()`, `.is_finished()`).
    Touched(String),
}

/// How the handle produced by `expr` is thrown away, following its value through `?`,
/// `.unwrap()`, `.expect(..)`, block tails, `if` and `match` arms, `let` bindings (any name,
/// also in a tuple pattern and when moved to another local), a local `Vec` it is pushed into
/// and a `.map(..).collect()` it is collected by. `None` when the handle is kept.
fn drop_site<'tcx>(
    tcx: TyCtxt<'tcx>,
    typeck: &'tcx TypeckResults<'tcx>,
    expr: &'tcx Expr<'tcx>,
) -> Option<String> {
    match fate(tcx, typeck, expr) {
        Fate::Kept => None,
        Fate::Lost(how) => Some(how),
        Fate::Touched(method) => Some(format!("only used by `.{method}()`")),
    }
}

fn fate<'tcx>(
    tcx: TyCtxt<'tcx>,
    typeck: &'tcx TypeckResults<'tcx>,
    mut expr: &'tcx Expr<'tcx>,
) -> Fate {
    loop {
        expr = match tcx.parent_hir_node(expr.hir_id) {
            Node::Stmt(stmt) => {
                return if matches!(stmt.kind, StmtKind::Semi(_)) {
                    Fate::Lost("dropped at the end of its statement".to_owned())
                } else {
                    Fate::Kept
                };
            }
            Node::LetStmt(local) if local.init.is_some_and(|init| init.hir_id == expr.hir_id) => {
                return pattern_fate(tcx, typeck, local.pat, "discarded by `let _ =`");
            }
            Node::Block(block) if block.expr.is_some_and(|tail| tail.hir_id == expr.hir_id) => {
                let Node::Expr(outer) = tcx.parent_hir_node(block.hir_id) else {
                    return Fate::Kept;
                };
                outer
            }
            Node::Arm(arm) if arm.body.hir_id == expr.hir_id => {
                let Node::Expr(outer) = tcx.parent_hir_node(arm.hir_id) else {
                    return Fate::Kept;
                };
                outer
            }
            Node::Expr(parent) => match parent.kind {
                ExprKind::If(_, then, otherwise)
                    if then.hir_id == expr.hir_id
                        || otherwise.is_some_and(|other| other.hir_id == expr.hir_id) =>
                {
                    parent
                }
                ExprKind::DropTemps(_) => parent,
                ExprKind::Match(scrutinee, _, MatchSource::TryDesugar(_))
                    if scrutinee.hir_id == expr.hir_id =>
                {
                    parent
                }
                ExprKind::MethodCall(segment, receiver, _, _) if receiver.hir_id == expr.hir_id => {
                    let method = typeck.type_dependent_def_id(parent.hir_id);
                    if matches!(segment.ident.as_str(), "unwrap" | "expect") {
                        if method.is_some_and(|did| tcx.crate_name(did.krate) == sym::core) {
                            parent
                        } else {
                            return Fate::Kept;
                        }
                    } else if method.is_some_and(|did| is_touch(tcx, did)) {
                        return Fate::Touched(segment.ident.to_string());
                    } else {
                        return Fate::Kept;
                    }
                }
                ExprKind::MethodCall(_, receiver, [arg], _) if arg.hir_id == expr.hir_id => {
                    return pushed_fate(tcx, typeck, parent, receiver);
                }
                ExprKind::Call(callee, [arg]) if arg.hir_id == expr.hir_id => {
                    let ExprKind::Path(qpath) = &callee.kind else {
                        return Fate::Kept;
                    };
                    let Some(did) = typeck.qpath_res(qpath, callee.hir_id).opt_def_id() else {
                        return Fate::Kept;
                    };
                    if tcx.is_diagnostic_item(sym::mem_drop, did) {
                        return Fate::Lost("passed to `drop`".to_owned());
                    }
                    if !tcx.is_lang_item(did, LangItem::TryTraitBranch) {
                        return Fate::Kept;
                    }
                    parent
                }
                ExprKind::Tup(elements) => return tuple_fate(tcx, typeck, parent, elements, expr),
                ExprKind::Closure(closure)
                    if tcx.hir_body(closure.body).value.hir_id == expr.hir_id =>
                {
                    return collected_fate(tcx, typeck, parent);
                }
                _ => return Fate::Kept,
            },
            _ => return Fate::Kept,
        };
    }
}

/// What a `let` pattern does with the value bound to it: `_` drops it, a binding by value
/// hands it to the binding's uses.
fn pattern_fate<'tcx>(
    tcx: TyCtxt<'tcx>,
    typeck: &'tcx TypeckResults<'tcx>,
    pat: &'tcx hir::Pat<'tcx>,
    wild: &str,
) -> Fate {
    match pat.kind {
        PatKind::Wild => Fate::Lost(wild.to_owned()),
        PatKind::Binding(hir::BindingMode(hir::ByRef::No, _), binding, ident, None) => {
            match binding_fate(tcx, typeck, binding) {
                Fate::Lost(how) => Fate::Lost(format!("bound to `{ident}`, {how}")),
                kept => kept,
            }
        }
        _ => Fate::Kept,
    }
}

/// `let (a, b) = (spawn(..), x);`: the element goes to the matching sub-pattern.
fn tuple_fate<'tcx>(
    tcx: TyCtxt<'tcx>,
    typeck: &'tcx TypeckResults<'tcx>,
    tuple: &'tcx Expr<'tcx>,
    elements: &'tcx [Expr<'tcx>],
    element: &'tcx Expr<'tcx>,
) -> Fate {
    let Node::LetStmt(local) = tcx.parent_hir_node(tuple.hir_id) else {
        return Fate::Kept;
    };
    let PatKind::Tuple(pats, dot_dot) = local.pat.kind else {
        return Fate::Kept;
    };
    if local.init.is_none_or(|init| init.hir_id != tuple.hir_id)
        || dot_dot.as_opt_usize().is_some()
        || pats.len() != elements.len()
    {
        return Fate::Kept;
    }
    let index = elements.iter().position(|part| part.hir_id == element.hir_id);
    match index.and_then(|index| pats.get(index)) {
        Some(pat) => pattern_fate(tcx, typeck, pat, "discarded by a `_` pattern"),
        None => Fate::Kept,
    }
}

/// `tasks.push(spawn(..))` into a `Vec` held in a local: the handle shares the local's fate.
fn pushed_fate<'tcx>(
    tcx: TyCtxt<'tcx>,
    typeck: &'tcx TypeckResults<'tcx>,
    call: &'tcx Expr<'tcx>,
    receiver: &'tcx Expr<'tcx>,
) -> Fate {
    let is_push = typeck
        .type_dependent_def_id(call.hir_id)
        .is_some_and(|did| tcx.item_name(did).as_str() == "push" && is_vec_method(tcx, did));
    let Some(binding) = let_local(tcx, receiver).filter(|_| is_push) else {
        return Fate::Kept;
    };
    match binding_fate(tcx, typeck, binding) {
        Fate::Lost(how) => Fate::Lost(format!("pushed into `{}`, {how}", tcx.hir_name(binding))),
        kept => kept,
    }
}

/// `iter.map(|i| spawn(..)).collect()`: the handles share the fate of the collection.
fn collected_fate<'tcx>(
    tcx: TyCtxt<'tcx>,
    typeck: &'tcx TypeckResults<'tcx>,
    closure: &'tcx Expr<'tcx>,
) -> Fate {
    let Node::Expr(map) = tcx.parent_hir_node(closure.hir_id) else {
        return Fate::Kept;
    };
    let Node::Expr(collect) = tcx.parent_hir_node(map.hir_id) else {
        return Fate::Kept;
    };
    let is_map = matches!(map.kind, ExprKind::MethodCall(_, _, [arg], _) if arg.hir_id == closure.hir_id)
        && is_iterator_method(tcx, typeck, map, "map");
    let is_collect = matches!(collect.kind, ExprKind::MethodCall(_, receiver, [], _) if receiver.hir_id == map.hir_id)
        && is_iterator_method(tcx, typeck, collect, "collect");
    if !(is_map && is_collect) {
        return Fate::Kept;
    }
    match fate(tcx, typeck, collect) {
        Fate::Lost(how) => Fate::Lost(format!("collected and {how}")),
        other => other,
    }
}

/// What the uses of a local do with it: kept if any use keeps it; otherwise lost, saying
/// how the first use that drops it does so, or which methods touch it.
fn binding_fate<'tcx>(tcx: TyCtxt<'tcx>, typeck: &'tcx TypeckResults<'tcx>, binding: hir::HirId) -> Fate {
    let mut lost = None;
    let mut touched: Vec<String> = Vec::new();
    for found in local_uses(tcx, binding) {
        match fate(tcx, typeck, found) {
            Fate::Kept => return Fate::Kept,
            Fate::Lost(how) => {
                lost.get_or_insert(how);
            }
            Fate::Touched(method) => {
                let method = format!("`.{method}()`");
                if !touched.contains(&method) {
                    touched.push(method);
                }
            }
        }
    }
    Fate::Lost(match lost {
        Some(how) => format!("then {how}"),
        None if touched.is_empty() => "which is never used".to_owned(),
        None => {
            let final_method = touched.pop().unwrap_or_default();
            if touched.is_empty() {
                format!("which is only used by {final_method}")
            } else {
                format!("which is only used by {} and {final_method}", touched.join(", "))
            }
        }
    })
}

/// The local a `let` statement binds, when `expr` names it.
fn let_local(tcx: TyCtxt<'_>, expr: &Expr<'_>) -> Option<hir::HirId> {
    let ExprKind::Path(QPath::Resolved(None, path)) = expr.kind else {
        return None;
    };
    let Res::Local(binding) = path.res else {
        return None;
    };
    matches!(tcx.parent_hir_node(binding), Node::LetStmt(_)).then_some(binding)
}

/// A method that reads a handle or a `Vec` of handles without keeping or dropping it:
/// `JoinHandle::is_finished`, `Vec::push`, `len`, `is_empty`, `capacity`, `reserve`.
fn is_touch(tcx: TyCtxt<'_>, did: DefId) -> bool {
    let name = tcx.item_name(did);
    match name.as_str() {
        "is_finished" => impl_self_adt(tcx, did).is_some_and(|adt| {
            SPAWNER_CRATES.contains(&tcx.crate_name(adt.krate).as_str())
                && tcx.item_name(adt).as_str() == "JoinHandle"
        }),
        "push" | "len" | "is_empty" | "capacity" | "reserve" => is_vec_method(tcx, did),
        _ => false,
    }
}

fn is_vec_method(tcx: TyCtxt<'_>, did: DefId) -> bool {
    impl_self_adt(tcx, did).is_some_and(|adt| tcx.is_diagnostic_item(sym::Vec, adt))
}

/// The struct or enum of the inherent `impl` that defines the method `did`.
fn impl_self_adt(tcx: TyCtxt<'_>, did: DefId) -> Option<DefId> {
    let parent = tcx
        .opt_parent(did)
        .filter(|&parent| matches!(tcx.def_kind(parent), DefKind::Impl { of_trait: false }))?;
    match tcx.type_of(parent).instantiate_identity().skip_normalization().kind() {
        ty::Adt(adt, _) => Some(adt.did()),
        _ => None,
    }
}

/// A call of `Iterator::<name>`.
fn is_iterator_method(
    tcx: TyCtxt<'_>,
    typeck: &TypeckResults<'_>,
    call: &Expr<'_>,
    name: &str,
) -> bool {
    typeck.type_dependent_def_id(call.hir_id).is_some_and(|did| {
        tcx.item_name(did).as_str() == name
            && tcx
                .trait_of_assoc(did)
                .is_some_and(|trait_did| tcx.is_diagnostic_item(sym::Iterator, trait_did))
    })
}

/// The expressions that read the local `binding`, in the body that declares it (closures
/// inside included).
fn local_uses(tcx: TyCtxt<'_>, binding: hir::HirId) -> Vec<&Expr<'_>> {
    let owner = tcx.hir_enclosing_body_owner(binding);
    let root = tcx.typeck_root_def_id(owner.to_def_id());
    let Some(root) = root.as_local() else {
        return Vec::new();
    };
    let mut finder = LocalUse {
        tcx,
        binding,
        uses: Vec::new(),
    };
    finder.visit_body(tcx.hir_body_owned_by(root));
    finder.uses
}

struct LocalUse<'tcx> {
    tcx: TyCtxt<'tcx>,
    binding: hir::HirId,
    uses: Vec<&'tcx Expr<'tcx>>,
}

impl<'tcx> Visitor<'tcx> for LocalUse<'tcx> {
    type NestedFilter = nested_filter::OnlyBodies;

    fn maybe_tcx(&mut self) -> Self::MaybeTyCtxt {
        self.tcx
    }

    fn visit_expr(&mut self, expr: &'tcx Expr<'tcx>) {
        if let ExprKind::Path(QPath::Resolved(None, path)) = expr.kind
            && path.res == Res::Local(self.binding)
        {
            self.uses.push(expr);
        }
        intravisit::walk_expr(self, expr);
    }
}
