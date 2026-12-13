use rustc_hir::def::DefKind;
use rustc_hir::def_id::DefId;
use rustc_middle::ty::{self, TyCtxt};

/// Where a library function lives, for matching it against a table of paths written the way
/// users import them (`std::fs::read`, `tokio::runtime::Runtime::block_on`,
/// `std::net::ToSocketAddrs::to_socket_addrs`).
struct DefPath {
    krate: String,
    name: String,
    /// The type of an inherent or trait impl the function is a member of, or its trait.
    owner: Option<String>,
    /// Named modules from the crate root down to the function, private ones included.
    modules: Vec<String>,
}

impl DefPath {
    fn of(tcx: TyCtxt<'_>, def_id: DefId) -> DefPath {
        let owner = match tcx.opt_parent(def_id) {
            Some(parent) if matches!(tcx.def_kind(parent), DefKind::Impl { .. }) => {
                let self_ty = tcx
                    .type_of(parent)
                    .instantiate_identity()
                    .skip_normalization();
                match self_ty.kind() {
                    ty::Adt(adt, _) => Some(tcx.item_name(adt.did()).as_str().to_owned()),
                    _ => None,
                }
            }
            Some(parent) if matches!(tcx.def_kind(parent), DefKind::Trait) => {
                Some(tcx.item_name(parent).as_str().to_owned())
            }
            _ => None,
        };
        let mut modules = Vec::new();
        let mut cursor = tcx.opt_parent(def_id);
        while let Some(parent) = cursor {
            if matches!(tcx.def_kind(parent), DefKind::Mod) && !parent.is_crate_root() {
                modules.push(tcx.item_name(parent).as_str().to_owned());
            }
            cursor = tcx.opt_parent(parent);
        }
        modules.reverse();
        DefPath {
            krate: tcx.crate_name(def_id.krate).as_str().to_owned(),
            name: tcx.item_name(def_id).as_str().to_owned(),
            owner,
            modules,
        }
    }

    /// `krate::module::Type::name`: the crate and the name match, a capitalized segment before
    /// the name is the owner, and the other segments are modules on the way, in order; the
    /// definition may sit in further modules, so a function re-exported from a private
    /// submodule still matches the path users import it by.
    fn matches(&self, path: &str) -> bool {
        let segments: Vec<&str> = path.split("::").collect();
        let [first, middle @ .., last] = segments.as_slice() else {
            return false;
        };
        let (modules, owner) = match middle {
            [modules @ .., owner] if owner.starts_with(char::is_uppercase) => {
                (modules, Some(*owner))
            }
            _ => (middle, None),
        };
        *first == self.krate
            && *last == self.name
            && self.owner.as_deref() == owner
            && is_subsequence(modules, &self.modules)
    }
}

/// The first entry of `table` whose path names `def_id`.
pub fn lookup<'t, T>(
    tcx: TyCtxt<'_>,
    def_id: DefId,
    table: &'t [T],
    path: impl Fn(&T) -> &str,
) -> Option<&'t T> {
    let def_path = DefPath::of(tcx, def_id);
    table.iter().find(|entry| def_path.matches(path(entry)))
}

fn is_subsequence(wanted: &[&str], path: &[String]) -> bool {
    let mut iter = path.iter();
    wanted
        .iter()
        .all(|segment| iter.any(|part| part == segment))
}
