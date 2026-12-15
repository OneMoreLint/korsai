use rustc_hir::def_id::{DefId, LocalDefId};
use rustc_hir::intravisit::{self, Visitor};
use rustc_hir::{self as hir, Expr, ExprKind};
use rustc_middle::hir::nested_filter;
use rustc_middle::ty::{self, GenericArgKind, Ty, TyCtxt};

use super::paths;

const BLOCKING_TABLE: &[&str] = &[
    "std::thread::sleep",
    "std::thread::sleep_ms",
    "std::thread::park",
    "std::thread::park_timeout",
    "std::thread::JoinHandle::join",
    "std::fs::read",
    "std::fs::read_to_string",
    "std::fs::write",
    "std::fs::read_dir",
    "std::fs::read_link",
    "std::fs::create_dir",
    "std::fs::create_dir_all",
    "std::fs::remove_file",
    "std::fs::remove_dir",
    "std::fs::remove_dir_all",
    "std::fs::copy",
    "std::fs::rename",
    "std::fs::hard_link",
    "std::fs::set_permissions",
    "std::fs::exists",
    "std::fs::metadata",
    "std::fs::symlink_metadata",
    "std::fs::canonicalize",
    "std::fs::File::open",
    "std::fs::File::create",
    "std::fs::OpenOptions::open",
    "std::path::Path::exists",
    "std::path::Path::try_exists",
    "std::path::Path::is_file",
    "std::path::Path::is_dir",
    "std::path::Path::metadata",
    "std::path::Path::symlink_metadata",
    "std::path::Path::read_dir",
    "std::path::Path::read_link",
    "std::path::Path::canonicalize",
    "std::process::Command::output",
    "std::process::Command::status",
    "std::process::Child::wait",
    "std::process::Child::wait_with_output",
    "std::net::TcpStream::connect",
    "std::net::TcpListener::bind",
    "std::net::UdpSocket::bind",
    "std::net::ToSocketAddrs::to_socket_addrs",
    "std::io::Stdin::read_line",
    "std::sync::mpsc::Receiver::recv",
    "std::sync::mpsc::Receiver::recv_timeout",
    "std::sync::Barrier::wait",
    "std::sync::Condvar::wait",
    "std::sync::Condvar::wait_while",
    "std::sync::Condvar::wait_timeout",
    "std::sync::Condvar::wait_timeout_ms",
    "std::sync::Condvar::wait_timeout_while",
    "futures_executor::block_on",
    "tokio::runtime::Runtime::block_on",
    "tokio::runtime::Handle::block_on",
    "reqwest::blocking::get",
    "reqwest::blocking::Client::execute",
    "reqwest::blocking::RequestBuilder::send",
    "ureq::run",
    "ureq::Agent::run",
    "ureq::RequestBuilder::call",
    "ureq::RequestBuilder::send",
    "ureq::RequestBuilder::send_empty",
    "ureq::RequestBuilder::send_form",
    "ureq::RequestBuilder::send_json",
    "ureq::Request::call",
    "ureq::Request::send",
    "ureq::Request::send_bytes",
    "ureq::Request::send_form",
    "ureq::Request::send_json",
    "ureq::Request::send_string",
    "rusqlite::Connection::open",
    "rusqlite::Connection::execute",
    "rusqlite::Connection::query_row",
    "rusqlite::Connection::prepare",
];

const OFFLOAD_TABLE: &[&str] = &[
    "tokio::task::spawn_blocking",
    "tokio::task::block_in_place",
    "tokio::runtime::Handle::spawn_blocking",
    "async_std::task::spawn_blocking",
    "actix_web::web::block",
    // `smol::unblock` re-exports `blocking::unblock`.
    "blocking::unblock",
    "std::thread::spawn",
    "std::thread::Builder::spawn",
    "rayon::spawn",
];

const IO_POOL_SPAWN_TABLE: &[&str] = &[
    "bevy_tasks::TaskPool::spawn",
    "bevy_tasks::TaskPool::spawn_local",
];

/// `std::io` traits whose methods block when the receiver is a `std::fs::File`.
const FILE_IO_TRAITS: [&str; 4] = ["Read", "Write", "BufRead", "Seek"];

/// Buffering wrappers that still block on their inner `File`.
const FILE_WRAPPERS: [&str; 3] = ["BufReader", "BufWriter", "LineWriter"];

pub fn blocking_call(tcx: TyCtxt<'_>, def_id: DefId) -> Option<&'static str> {
    paths::lookup(tcx, def_id, BLOCKING_TABLE, |path| path).copied()
}

/// A `std::io::{Read, Write, BufRead, Seek}` method called on a `std::fs::File`
/// (directly, by reference, or through `BufReader`/`BufWriter`/`LineWriter`).
pub fn blocking_file_io<'tcx>(
    tcx: TyCtxt<'tcx>,
    def_id: DefId,
    receiver: Ty<'tcx>,
) -> Option<String> {
    let trait_did = tcx.trait_of_assoc(def_id).or_else(|| {
        tcx.trait_item_of(def_id)
            .and_then(|item| tcx.trait_of_assoc(item))
    })?;
    let trait_name = tcx.item_name(trait_did);
    if !is_std_family(tcx, trait_did)
        || !FILE_IO_TRAITS.contains(&trait_name.as_str())
        || !is_file(tcx, receiver)
    {
        return None;
    }
    Some(format!(
        "<std::fs::File as std::io::{trait_name}>::{}",
        tcx.item_name(def_id)
    ))
}

fn is_file<'tcx>(tcx: TyCtxt<'tcx>, mut ty: Ty<'tcx>) -> bool {
    for _ in 0..4 {
        ty = ty.peel_refs();
        let ty::Adt(adt, args) = ty.kind() else {
            return false;
        };
        if !is_std_family(tcx, adt.did()) {
            return false;
        }
        let name = tcx.item_name(adt.did());
        if name.as_str() == "File" {
            return true;
        }
        if !FILE_WRAPPERS.contains(&name.as_str()) {
            return false;
        }
        let Some(inner) = args.types().next() else {
            return false;
        };
        ty = inner;
    }
    false
}

fn is_std_family(tcx: TyCtxt<'_>, def_id: DefId) -> bool {
    crate::errors::STD.contains(&tcx.crate_name(def_id.krate).as_str())
}

pub fn is_blocking_offload(tcx: TyCtxt<'_>, def_id: DefId) -> bool {
    paths::lookup(tcx, def_id, OFFLOAD_TABLE, |path| path).is_some()
}

/// `IoTaskPool::get().spawn(..)`: the pool exists to run blocking I/O, so its tasks may block.
/// `receiver` is the type of the receiver before auto-deref, which tells `IoTaskPool` from
/// `ComputeTaskPool`, both of which deref to the same `TaskPool`.
pub fn is_io_pool_spawn<'tcx>(tcx: TyCtxt<'tcx>, def_id: DefId, receiver: Ty<'tcx>) -> bool {
    matches!(
        receiver.peel_refs().kind(),
        ty::Adt(adt, _) if tcx.crate_name(adt.did().krate).as_str() == "bevy_tasks"
            && tcx.item_name(adt.did()).as_str() == "IoTaskPool"
    ) && paths::lookup(tcx, def_id, IO_POOL_SPAWN_TABLE, |path| path).is_some()
}

/// A non-`async` function whose result is a future built from an `async` block in its body
/// (`fn f() -> impl Future`, `-> Pin<Box<dyn Future>>`, `BoxFuture`, `#[async_trait]`):
/// its body runs on the async executor just like an `async fn`.
pub fn is_async_like<'tcx>(
    tcx: TyCtxt<'tcx>,
    local_did: LocalDefId,
    body: &hir::Body<'tcx>,
) -> bool {
    returns_future(tcx, local_did) && first_async_body(tcx, body.value).is_some()
}

/// The body expression of the first `async` block or closure inside `root`.
pub fn first_async_body<'tcx>(
    tcx: TyCtxt<'tcx>,
    root: &'tcx Expr<'tcx>,
) -> Option<&'tcx Expr<'tcx>> {
    struct AsyncBlockFinder<'tcx> {
        tcx: TyCtxt<'tcx>,
        found: Option<&'tcx Expr<'tcx>>,
    }
    impl<'tcx> Visitor<'tcx> for AsyncBlockFinder<'tcx> {
        type NestedFilter = nested_filter::OnlyBodies;

        fn maybe_tcx(&mut self) -> Self::MaybeTyCtxt {
            self.tcx
        }

        fn visit_expr(&mut self, expr: &'tcx Expr<'tcx>) {
            if self.found.is_some() {
                return;
            }
            if let ExprKind::Closure(closure) = expr.kind
                && is_async_closure(closure.kind)
            {
                self.found = Some(self.tcx.hir_body(closure.body).value);
                return;
            }
            intravisit::walk_expr(self, expr);
        }
    }
    let mut finder = AsyncBlockFinder { tcx, found: None };
    finder.visit_expr(root);
    finder.found
}

fn returns_future(tcx: TyCtxt<'_>, local_did: LocalDefId) -> bool {
    let Some(future_did) = tcx.lang_items().future_trait() else {
        return false;
    };
    let output = tcx
        .fn_sig(local_did)
        .instantiate_identity()
        .skip_normalization()
        .skip_binder()
        .output();
    output.walk().any(|arg| {
        let GenericArgKind::Type(ty) = arg.kind() else {
            return false;
        };
        match ty.kind() {
            ty::Dynamic(preds, ..) => preds.principal_def_id() == Some(future_did),
            ty::Alias(_, alias) => match alias.kind {
                ty::Opaque { def_id } => {
                    tcx.explicit_item_bounds(def_id)
                        .skip_binder()
                        .iter()
                        .any(|(clause, _)| {
                            matches!(
                                clause.kind().skip_binder(),
                                ty::ClauseKind::Trait(pred) if pred.def_id() == future_did
                            )
                        })
                }
                _ => false,
            },
            _ => false,
        }
    })
}

/// `async` blocks and closures: `async {}`, `async move || {}`.
pub fn is_async_closure(kind: hir::ClosureKind) -> bool {
    matches!(
        kind,
        hir::ClosureKind::Coroutine(hir::CoroutineKind::Desugared(
            hir::CoroutineDesugaring::Async,
            _,
        )) | hir::ClosureKind::CoroutineClosure(hir::CoroutineDesugaring::Async)
    )
}
