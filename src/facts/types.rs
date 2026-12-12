use ra_ap_hir::{DisplayTarget, HirDisplay, Type};
use ra_ap_ide_db::RootDatabase;

use super::program::Shape;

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

const LENDERS: [(&str, bool); 2] = [("Ref", false), ("RefMut", true)];

const LENDER_ENDINGS: [(&str, bool); 3] = [("ReadGuard", false), ("Guard", true), ("Mut", true)];

pub struct Types<'a> {
    pub db: &'a RootDatabase,
    pub target: DisplayTarget,
}

impl<'db> Types<'db> {
    pub fn name(&self, ty: &Type<'db>) -> Option<String> {
        if let Some(adt) = ty.as_adt() {
            return Some(adt.name(self.db).as_str().to_owned());
        }
        if ty.is_str() {
            return Some("str".to_owned());
        }
        ty.as_builtin()
            .map(|builtin| builtin.name().as_str().to_owned())
    }

    pub fn args(&self, ty: &Type<'db>) -> Vec<Type<'db>> {
        ty.type_arguments()
            .filter(|arg| self.name(arg).as_deref() != Some("Global"))
            .collect()
    }

    pub fn shape(&self, ty: &Type<'db>) -> Shape {
        if self.holds_nothing(ty) {
            Shape::Nothing
        } else if !ty.is_reference() && ty.is_scalar() {
            Shape::Scalar
        } else if self.is_plain(ty) {
            Shape::Plain
        } else {
            Shape::Other
        }
    }

    pub fn is_plain(&self, ty: &Type<'db>) -> bool {
        let ty = ty.strip_references();
        if ty.is_scalar() || ty.is_str() {
            return true;
        }
        if ty.is_tuple() {
            return ty
                .tuple_fields(self.db)
                .iter()
                .all(|part| self.is_plain(part));
        }
        if let Some(element) = ty.as_slice() {
            return self.is_plain(&element);
        }
        if let Some((element, _)) = ty.as_array(self.db) {
            return self.is_plain(&element);
        }
        let Some(name) = self.name(&ty) else {
            return false;
        };
        let args = self.args(&ty);
        if matches!(name.as_str(), "Option" | "Box" | "Vec") {
            return matches!(args.as_slice(), [only] if self.is_plain(only));
        }
        args.is_empty() && (SCALAR_NAMES.contains(&name.as_str()) || PLAIN.contains(&name.as_str()))
    }

    pub fn holds_nothing(&self, ty: &Type<'db>) -> bool {
        self.name(ty)
            .is_some_and(|name| MARKERS.contains(&name.as_str()))
    }

    pub fn lends(&self, ty: &Type<'db>) -> Option<bool> {
        if ty.as_impl_traits(self.db).is_some() {
            return Some(true);
        }
        let name = self.name(ty)?;
        LENDERS
            .iter()
            .find(|(lender, _)| *lender == name)
            .or_else(|| {
                LENDER_ENDINGS
                    .iter()
                    .find(|(ending, _)| name.ends_with(ending))
            })
            .map(|&(_, to_write)| to_write)
    }

    pub fn parts(&self, ty: &Type<'db>) -> Vec<Type<'db>> {
        let mut parts = Vec::new();
        ty.walk(self.db, |part| parts.push(part));
        parts
    }

    pub fn text(&self, ty: &Type<'db>) -> String {
        ty.strip_references()
            .display(self.db, self.target)
            .to_string()
    }

    pub fn mentioned(&self, written: &[Type<'db>], field: &Type<'db>) -> bool {
        if written.is_empty() {
            return true;
        }
        let field = field.strip_references();
        let peeled = self.peel_holders(&field);
        let shapes = [self.text(&field), self.text(&peeled)];
        let name = self.name(&peeled);
        let handed_out = name.as_deref().and_then(|name| {
            HANDED_OUT
                .iter()
                .find_map(|&(from, to)| (from == name).then_some(to))
        });
        let element = (name.as_deref() == Some("Vec"))
            .then(|| self.args(&peeled).into_iter().next())
            .flatten()
            .map(|element| self.text(&element));
        written.iter().any(|ty| {
            let text = self.text(ty);
            shapes.contains(&text)
                || handed_out.is_some_and(|to| self.name(&ty.strip_references()).as_deref() == Some(to))
                || element.as_ref().is_some_and(|element| {
                    ty.strip_references()
                        .as_slice()
                        .is_some_and(|slice| &self.text(&slice) == element)
                })
        })
    }

    fn peel_holders(&self, ty: &Type<'db>) -> Type<'db> {
        let mut ty = ty.clone();
        loop {
            let Some(name) = self.name(&ty) else {
                return ty;
            };
            let args = self.args(&ty);
            match args.as_slice() {
                [inner] if name == "Option" || HOLDERS.contains(&name.as_str()) => {
                    ty = inner.clone();
                }
                _ => return ty,
            }
        }
    }
}
