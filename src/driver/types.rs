use rustc_hir::Mutability;
use rustc_middle::ty::print::with_no_trimmed_paths;
use rustc_middle::ty::{self, GenericArgKind, Ty, TyCtxt};

use korsai::wire::WireShape;

const SCALAR_NAMES: [&str; 16] = [
    "bool", "char", "i8", "i16", "i32", "i64", "i128", "u8", "u16", "u32", "u64", "u128", "isize",
    "usize", "f32", "f64",
];

const PLAIN: [&str; 15] = [
    "str",
    "String",
    "Path",
    "PathBuf",
    "OsStr",
    "OsString",
    "CStr",
    "CString",
    "Ipv4Addr",
    "Ipv6Addr",
    "IpAddr",
    "SocketAddr",
    "Duration",
    "SystemTime",
    "Instant",
];

const MARKERS: [&str; 2] = ["PhantomData", "PhantomPinned"];

const HOLDERS: [&str; 7] = ["Cell", "RefCell", "Rc", "Arc", "Box", "Mutex", "RwLock"];

const HANDED_OUT: [(&str, &str); 15] = [
    ("String", "str"),
    ("PathBuf", "Path"),
    ("OsString", "OsStr"),
    ("CString", "CStr"),
    ("AtomicBool", "bool"),
    ("AtomicI8", "i8"),
    ("AtomicI16", "i16"),
    ("AtomicI32", "i32"),
    ("AtomicI64", "i64"),
    ("AtomicIsize", "isize"),
    ("AtomicU8", "u8"),
    ("AtomicU16", "u16"),
    ("AtomicU32", "u32"),
    ("AtomicU64", "u64"),
    ("AtomicUsize", "usize"),
];

const LENDERS: [(&str, Mutability); 2] = [("Ref", Mutability::Not), ("RefMut", Mutability::Mut)];

const LENDER_ENDINGS: [(&str, Mutability); 3] = [
    ("ReadGuard", Mutability::Not),
    ("Guard", Mutability::Mut),
    ("Mut", Mutability::Mut),
];

pub fn peel_refs(mut ty: Ty<'_>) -> Ty<'_> {
    while let ty::Ref(_, inner, _) = ty.kind() {
        ty = inner;
    }
    ty
}

fn is_scalar(ty: Ty<'_>) -> bool {
    matches!(
        ty.kind(),
        ty::Bool | ty::Char | ty::Int(_) | ty::Uint(_) | ty::Float(_)
    )
}

fn name<'tcx>(tcx: TyCtxt<'tcx>, ty: Ty<'tcx>) -> Option<String> {
    match ty.kind() {
        ty::Adt(def, _) => Some(tcx.item_name(def.did()).as_str().to_owned()),
        ty::Str => Some("str".to_owned()),
        ty::Bool => Some("bool".to_owned()),
        ty::Char => Some("char".to_owned()),
        ty::Int(int) => Some(int.name_str().to_owned()),
        ty::Uint(uint) => Some(uint.name_str().to_owned()),
        ty::Float(float) => Some(float.name_str().to_owned()),
        _ => None,
    }
}

fn type_args<'tcx>(tcx: TyCtxt<'tcx>, ty: Ty<'tcx>) -> Vec<Ty<'tcx>> {
    match ty.kind() {
        ty::Adt(_, args) => args
            .iter()
            .filter_map(|arg| match arg.kind() {
                GenericArgKind::Type(ty) if name(tcx, ty).as_deref() != Some("Global") => Some(ty),
                _ => None,
            })
            .collect(),
        _ => Vec::new(),
    }
}

fn holds_nothing<'tcx>(tcx: TyCtxt<'tcx>, ty: Ty<'tcx>) -> bool {
    ty.is_unit() || name(tcx, ty).is_some_and(|n| MARKERS.contains(&n.as_str()))
}

fn is_scalar_value<'tcx>(tcx: TyCtxt<'tcx>, ty: Ty<'tcx>) -> bool {
    if ty.is_ref() {
        return false;
    }
    if is_scalar(ty) {
        return true;
    }
    if let ty::Adt(adt_def, _) = ty.kind() {
        if adt_def.is_enum() && adt_def.variants().iter().all(|v| v.fields.is_empty()) {
            return true;
        }
        if name(tcx, ty).as_deref() == Some("Option") {
            let args = type_args(tcx, ty);
            return matches!(args.as_slice(), [only] if is_scalar_value(tcx, *only));
        }
    }
    false
}

pub fn shape<'tcx>(tcx: TyCtxt<'tcx>, ty: Ty<'tcx>) -> WireShape {
    if holds_nothing(tcx, ty) {
        WireShape::Nothing
    } else if is_scalar_value(tcx, ty) {
        WireShape::Scalar
    } else if is_plain(tcx, ty) {
        WireShape::Plain
    } else {
        WireShape::Other
    }
}

fn is_plain<'tcx>(tcx: TyCtxt<'tcx>, ty: Ty<'tcx>) -> bool {
    let ty = peel_refs(ty);
    if is_scalar_value(tcx, ty) || matches!(ty.kind(), ty::Str) {
        return true;
    }
    match ty.kind() {
        ty::Tuple(fields) => fields.iter().all(|part| is_plain(tcx, part)),
        ty::Slice(element) | ty::Array(element, _) => is_plain(tcx, element),
        ty::Adt(..) => {
            let Some(ty_name) = name(tcx, ty) else {
                return false;
            };
            let args = type_args(tcx, ty);
            if matches!(ty_name.as_str(), "Option" | "Box" | "Vec") {
                return matches!(args.as_slice(), [only] if is_plain(tcx, *only));
            }
            args.is_empty()
                && (SCALAR_NAMES.contains(&ty_name.as_str()) || PLAIN.contains(&ty_name.as_str()))
        }
        _ => false,
    }
}

pub fn lends<'tcx>(tcx: TyCtxt<'tcx>, ty: Ty<'tcx>) -> Option<Mutability> {
    if matches!(ty.kind(), ty::Alias(_, alias) if matches!(alias.kind, ty::Opaque { .. })) {
        return Some(Mutability::Mut);
    }
    let ty_name = name(tcx, ty)?;
    LENDERS
        .iter()
        .find(|(lender, _)| *lender == ty_name)
        .or_else(|| {
            LENDER_ENDINGS
                .iter()
                .find(|(ending, _)| ty_name.ends_with(ending))
        })
        .map(|&(_, mutability)| mutability)
}

pub fn parts(ty: Ty<'_>) -> Vec<Ty<'_>> {
    let mut collected = Vec::new();
    for arg in ty.walk() {
        if let GenericArgKind::Type(part) = arg.kind() {
            collected.push(part);
        }
    }
    collected
}

/// The types a value of `ty` holds. A function pointer holds no type of its signature.
pub fn held_parts(ty: Ty<'_>) -> Vec<Ty<'_>> {
    let mut collected = Vec::new();
    let mut walk = ty.walk();
    while let Some(arg) = walk.next() {
        if let GenericArgKind::Type(part) = arg.kind() {
            collected.push(part);
            if matches!(part.kind(), ty::FnPtr(..)) {
                walk.skip_current_subtree();
            }
        }
    }
    collected
}

/// A type as an error message names it: a struct or enum by its full path without generic
/// arguments (`std::io::Error`), anything else as rustc prints it.
pub fn path_text<'tcx>(tcx: TyCtxt<'tcx>, ty: Ty<'tcx>) -> String {
    with_no_trimmed_paths!(match ty.kind() {
        ty::Adt(adt, _) if !adt.is_box() => tcx.def_path_str(adt.did()),
        _ => ty.to_string(),
    })
}

pub fn text<'tcx>(tcx: TyCtxt<'tcx>, ty: Ty<'tcx>) -> String {
    let ty = peel_refs(ty);
    match ty.kind() {
        ty::Adt(_, _) => {
            let ty_name = name(tcx, ty).unwrap_or_default();
            let args = type_args(tcx, ty);
            if args.is_empty() {
                ty_name
            } else {
                let rendered: Vec<String> = args.into_iter().map(|a| text(tcx, a)).collect();
                format!("{ty_name}<{}>", rendered.join(", "))
            }
        }
        ty::Slice(inner) => format!("[{}]", text(tcx, inner)),
        ty::Array(inner, len) => format!("[{}; {len}]", text(tcx, inner)),
        ty::Tuple(fields) => {
            let rendered: Vec<String> = fields.iter().map(|f| text(tcx, f)).collect();
            format!("({})", rendered.join(", "))
        }
        ty::Param(param) => param.name.as_str().to_owned(),
        ty::RawPtr(inner, mutbl) => {
            let prefix = if mutbl.is_mut() { "*mut " } else { "*const " };
            format!("{prefix}{}", text(tcx, inner))
        }
        _ => ty.to_string(),
    }
}

pub fn mentioned<'tcx>(tcx: TyCtxt<'tcx>, written: &[Ty<'tcx>], field: Ty<'tcx>) -> bool {
    if written.is_empty() {
        return true;
    }
    let field = peel_refs(field);
    let peeled = peel_holders(tcx, field);
    let shapes = [text(tcx, field), text(tcx, peeled)];
    let peeled_name = name(tcx, peeled);
    let handed_out = peeled_name.as_deref().and_then(|n| {
        HANDED_OUT
            .iter()
            .find_map(|&(from, to)| (from == n).then_some(to))
    });
    let element = (peeled_name.as_deref() == Some("Vec"))
        .then(|| type_args(tcx, peeled).into_iter().next())
        .flatten()
        .map(|el| text(tcx, el));
    written.iter().any(|&ty| {
        let rendered = text(tcx, ty);
        let stripped = peel_refs(ty);
        shapes.contains(&rendered)
            || handed_out.is_some_and(|to| name(tcx, stripped).as_deref() == Some(to))
            || element.as_ref().is_some_and(
                |el| matches!(stripped.kind(), ty::Slice(inner) if &text(tcx, inner) == el),
            )
    })
}

fn peel_holders<'tcx>(tcx: TyCtxt<'tcx>, mut ty: Ty<'tcx>) -> Ty<'tcx> {
    loop {
        let Some(ty_name) = name(tcx, ty) else {
            return ty;
        };
        let args = type_args(tcx, ty);
        match args.as_slice() {
            [inner] if ty_name == "Option" || HOLDERS.contains(&ty_name.as_str()) => {
                ty = *inner;
            }
            _ => return ty,
        }
    }
}
