use rustc_hir::def::DefKind;
use rustc_hir::def_id::DefId;
use rustc_middle::ty::{self, TyCtxt};

const BLOCKING_TABLE: &[&str] = &[
    "std::thread::sleep",
    "std::thread::sleep_ms",
    "std::thread::park",
    "std::thread::park_timeout",
    "std::fs::read",
    "std::fs::read_to_string",
    "std::fs::write",
    "std::fs::read_dir",
    "std::fs::create_dir",
    "std::fs::create_dir_all",
    "std::fs::remove_file",
    "std::fs::remove_dir",
    "std::fs::remove_dir_all",
    "std::fs::copy",
    "std::fs::rename",
    "std::fs::metadata",
    "std::fs::symlink_metadata",
    "std::fs::canonicalize",
    "std::fs::File::open",
    "std::fs::File::create",
    "std::process::Command::output",
    "std::process::Command::status",
    "std::net::TcpStream::connect",
    "std::net::TcpListener::bind",
    "std::net::UdpSocket::bind",
    "std::io::Stdin::read_line",
];

const OFFLOAD_TABLE: &[&str] = &[
    "tokio::task::spawn_blocking",
    "tokio::runtime::Handle::spawn_blocking",
    "async_std::task::spawn_blocking",
    "std::thread::spawn",
    "std::thread::Builder::spawn",
    "rayon::spawn",
];

pub fn blocking_call(tcx: TyCtxt<'_>, def_id: DefId) -> Option<&'static str> {
    match_table(tcx, def_id, BLOCKING_TABLE)
}

pub fn is_blocking_offload(tcx: TyCtxt<'_>, def_id: DefId) -> bool {
    match_table(tcx, def_id, OFFLOAD_TABLE).is_some()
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
