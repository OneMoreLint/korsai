use rustc_ast::LitKind;
use rustc_attr_ir::Attribute;
use rustc_hir::{Expr, ExprKind, QPath};
use rustc_hir::def::DefKind;
use rustc_hir::def_id::DefId;
use rustc_middle::ty::{self, TyCtxt};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Clock {
    Real,
    Fake,
}

const TABLE: &[(&str, Clock)] = &[
    ("std::thread::sleep", Clock::Real),
    ("std::thread::sleep_ms", Clock::Real),
    ("std::thread::park_timeout", Clock::Real),
    ("std::time::Instant::now", Clock::Real),
    ("std::time::SystemTime::now", Clock::Real),
    ("tokio::time::sleep", Clock::Real),
    ("tokio::time::sleep_until", Clock::Real),
    ("tokio::time::interval", Clock::Real),
    ("tokio::time::interval_at", Clock::Real),
    ("tokio::time::Instant::now", Clock::Real),
    ("async_std::task::sleep", Clock::Real),
    ("chrono::Utc::now", Clock::Real),
    ("chrono::Local::now", Clock::Real),
    ("tokio::time::pause", Clock::Fake),
    ("tokio::time::advance", Clock::Fake),
];

pub fn keeping_time(tcx: TyCtxt<'_>, def_id: DefId) -> Option<(&'static str, Clock)> {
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

    TABLE.iter().copied().find(|(call, _)| {
        let segments: Vec<&str> = call.split("::").collect();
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

pub fn is_elapsed_call(tcx: TyCtxt<'_>, def_id: DefId) -> bool {
    if tcx.item_name(def_id).as_str() != "elapsed" {
        return false;
    }
    matches!(tcx.crate_name(def_id.krate).as_str(), "std" | "tokio")
}

pub fn is_unix_epoch_duration_since(tcx: TyCtxt<'_>, def_id: DefId, args: &[Expr<'_>]) -> bool {
    if tcx.crate_name(def_id.krate).as_str() != "std"
        || tcx.item_name(def_id).as_str() != "duration_since"
    {
        return false;
    }
    args.first().is_some_and(references_unix_epoch)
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
                let s = sym.as_str().replace('_', "");
                s.contains('0') && s.chars().all(|c| c == '0' || c == '.')
            }
            _ => false,
        },
        ExprKind::Path(qpath) => last_segment_name(qpath)
            .is_some_and(|name| matches!(name, "ZERO" | "zero")),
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

fn is_subsequence(wanted: &[&str], path: &[String]) -> bool {
    let mut iter = path.iter();
    wanted.iter().all(|segment| iter.any(|part| part == segment))
}

pub fn starts_paused_attr(attrs: &[Attribute]) -> bool {
    attrs.iter().any(|attr| {
        if let Attribute::Tool { item, .. } = attr {
            let is_test = item
                .path
                .segments
                .last()
                .is_some_and(|seg| seg.as_str() == "test");
            is_test && format!("{item:?}").contains("start_paused")
        } else {
            false
        }
    })
}
