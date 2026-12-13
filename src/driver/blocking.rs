use rustc_hir::def::DefKind;
use rustc_hir::def_id::{DefId, LocalDefId};
use rustc_hir::intravisit::{self, Visitor};
use rustc_hir::{self as hir, Expr, ExprKind};
use rustc_middle::hir::nested_filter;
use rustc_middle::ty::{self, GenericArgKind, Ty, TyCtxt};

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

/// `std::io` traits whose methods block when the receiver is a `std::fs::File`.
const FILE_IO_TRAITS: [&str; 4] = ["Read", "Write", "BufRead", "Seek"];

/// Buffering wrappers that still block on their inner `File`.
const FILE_WRAPPERS: [&str; 3] = ["BufReader", "BufWriter", "LineWriter"];

pub fn blocking_call(tcx: TyCtxt<'_>, def_id: DefId) -> Option<&'static str> {
    match_table(tcx, def_id, BLOCKING_TABLE)
}

/// A `std::io::{Read, Write, BufRead, Seek}` method called on a `std::fs::File`
/// (directly, by reference, or through `BufReader`/`BufWriter`/`LineWriter`).
pub fn blocking_file_io<'tcx>(
    tcx: TyCtxt<'tcx>,
    def_id: DefId,
    receiver: Ty<'tcx>,
) -> Option<String> {
    let trait_did = tcx
        .trait_of_assoc(def_id)
        .or_else(|| tcx.trait_item_of(def_id).and_then(|item| tcx.trait_of_assoc(item)))?;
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
        while let ty::Ref(_, inner, _) = ty.kind() {
            ty = inner;
        }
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
        let Some(inner) = args.iter().find_map(|arg| match arg.kind() {
            GenericArgKind::Type(inner) => Some(inner),
            _ => None,
        }) else {
            return false;
        };
        ty = inner;
    }
    false
}

fn is_std_family(tcx: TyCtxt<'_>, def_id: DefId) -> bool {
    matches!(tcx.crate_name(def_id.krate).as_str(), "std" | "core" | "alloc")
}

pub fn is_blocking_offload(tcx: TyCtxt<'_>, def_id: DefId) -> bool {
    match_table(tcx, def_id, OFFLOAD_TABLE).is_some()
}

/// A non-`async` function whose result is a future built from an `async` block in its body
/// (`fn f() -> impl Future`, `-> Pin<Box<dyn Future>>`, `BoxFuture`, `#[async_trait]`):
/// its body runs on the async executor just like an `async fn`.
pub fn is_async_like<'tcx>(
    tcx: TyCtxt<'tcx>,
    local_did: LocalDefId,
    body: &hir::Body<'tcx>,
) -> bool {
    returns_future(tcx, local_did) && {
        let mut finder = AsyncBlockFinder { tcx, found: false };
        finder.visit_expr(body.value);
        finder.found
    }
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
                ty::Opaque { def_id } => tcx
                    .explicit_item_bounds(def_id)
                    .skip_binder()
                    .iter()
                    .any(|(clause, _)| {
                        matches!(
                            clause.kind().skip_binder(),
                            ty::ClauseKind::Trait(pred) if pred.def_id() == future_did
                        )
                    }),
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

struct AsyncBlockFinder<'tcx> {
    tcx: TyCtxt<'tcx>,
    found: bool,
}

impl<'tcx> Visitor<'tcx> for AsyncBlockFinder<'tcx> {
    type NestedFilter = nested_filter::OnlyBodies;

    fn maybe_tcx(&mut self) -> Self::MaybeTyCtxt {
        self.tcx
    }

    fn visit_expr(&mut self, expr: &'tcx Expr<'tcx>) {
        if self.found {
            return;
        }
        if let ExprKind::Closure(closure) = expr.kind
            && is_async_closure(closure.kind)
        {
            self.found = true;
            return;
        }
        intravisit::walk_expr(self, expr);
    }
}

fn match_table(tcx: TyCtxt<'_>, def_id: DefId, table: &[&'static str]) -> Option<&'static str> {
    let krate = tcx.crate_name(def_id.krate).as_str().to_owned();
    let fn_name = tcx.item_name(def_id).as_str().to_owned();
    let owner = match tcx.opt_parent(def_id) {
        Some(parent) if matches!(tcx.def_kind(parent), DefKind::Impl { .. }) => {
            let self_ty = tcx.type_of(parent).instantiate_identity().skip_normalization();
            match self_ty.kind() {
                ty::Adt(adt, _) => Some(tcx.item_name(adt.did()).as_str().to_owned()),
                _ => None,
            }
        }
        // Trait methods (`ToSocketAddrs::to_socket_addrs`) are owned by their trait.
        Some(parent) if matches!(tcx.def_kind(parent), DefKind::Trait) => {
            Some(tcx.item_name(parent).as_str().to_owned())
        }
        _ => None,
    };
    let mut path = Vec::new();
    let mut cursor = tcx.opt_parent(def_id);
    while let Some(parent) = cursor {
        if matches!(tcx.def_kind(parent), DefKind::Mod) && !parent.is_crate_root() {
            path.push(tcx.item_name(parent).as_str().to_owned());
        }
        cursor = tcx.opt_parent(parent);
    }
    path.reverse();

    table.iter().copied().find(|entry| {
        let segments: Vec<&str> = entry.split("::").collect();
        let [first, middle @ .., last] = segments.as_slice() else {
            return false;
        };
        let (modules, ty_name) = match middle {
            [modules @ .., ty_name] if ty_name.starts_with(char::is_uppercase) => {
                (modules, Some(*ty_name))
            }
            _ => (middle, None),
        };
        *first == krate
            && *last == fn_name
            && owner.as_deref() == ty_name
            && is_subsequence(modules, &path)
    })
}

fn is_subsequence(wanted: &[&str], path: &[String]) -> bool {
    let mut iter = path.iter();
    wanted.iter().all(|segment| iter.any(|part| part == segment))
}
