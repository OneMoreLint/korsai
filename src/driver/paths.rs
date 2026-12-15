use rustc_hir::def::DefKind;
use rustc_hir::def_id::DefId;
use rustc_middle::ty::{self, TyCtxt};
use rustc_span::Symbol;

/// Where a library function lives, for matching it against a table of paths written the way
/// users import them (`std::fs::read`, `tokio::runtime::Runtime::block_on`,
/// `std::net::ToSocketAddrs::to_socket_addrs`).
struct DefPath {
    krate: Symbol,
    name: Symbol,
    /// The type of an inherent or trait impl the function is a member of, or its trait.
    owner: Option<Symbol>,
    /// Named modules from the crate root down to the function, private ones included.
    modules: Vec<Symbol>,
}

/// The type of an inherent or trait impl `def_id` belongs to, or its trait.
pub fn owner_name(tcx: TyCtxt<'_>, def_id: DefId) -> Option<Symbol> {
    match tcx.opt_parent(def_id) {
        Some(parent) if matches!(tcx.def_kind(parent), DefKind::Impl { .. }) => {
            let self_ty = tcx
                .type_of(parent)
                .instantiate_identity()
                .skip_normalization();
            match self_ty.kind() {
                ty::Adt(adt, _) => Some(tcx.item_name(adt.did())),
                _ => None,
            }
        }
        Some(parent) if matches!(tcx.def_kind(parent), DefKind::Trait) => {
            Some(tcx.item_name(parent))
        }
        _ => None,
    }
}

impl DefPath {
    fn of(tcx: TyCtxt<'_>, def_id: DefId, krate: Symbol, name: Symbol) -> DefPath {
        let owner = owner_name(tcx, def_id);
        let mut modules = Vec::new();
        let mut cursor = tcx.opt_parent(def_id);
        while let Some(parent) = cursor {
            if matches!(tcx.def_kind(parent), DefKind::Mod) && !parent.is_crate_root() {
                modules.push(tcx.item_name(parent));
            }
            cursor = tcx.opt_parent(parent);
        }
        modules.reverse();
        DefPath {
            krate,
            name,
            owner,
            modules,
        }
    }

    /// `krate::module::Type::name`: the crate and the name match, a capitalized segment before
    /// the name is the owner, and the other segments are modules on the way, in order; the
    /// definition may sit in further modules, so a function re-exported from a private
    /// submodule still matches the path users import it by.
    fn matches(&self, path: &str) -> bool {
        let Some((first, middle, last)) = split_ends(path) else {
            return false;
        };
        if first != self.krate.as_str() || last != self.name.as_str() {
            return false;
        }
        let (modules, owner) = match middle {
            None => (None, None),
            Some(mid) => match mid.rsplit_once("::") {
                Some((mods, tail)) if tail.starts_with(char::is_uppercase) => {
                    (Some(mods), Some(tail))
                }
                None if mid.starts_with(char::is_uppercase) => (None, Some(mid)),
                _ => (Some(mid), None),
            },
        };
        self.owner.as_ref().map(Symbol::as_str) == owner
            && modules.is_none_or(|mods| is_subsequence(mods.split("::"), &self.modules))
    }
}

/// Splits `krate::...::name` into `(krate, optional middle, name)` without allocating.
fn split_ends(path: &str) -> Option<(&str, Option<&str>, &str)> {
    let (first, rest) = path.split_once("::")?;
    let (middle, last) = match rest.rsplit_once("::") {
        Some((mid, last)) => (Some(mid), last),
        None => (None, rest),
    };
    Some((first, middle, last))
}

/// The first entry of `table` whose path names `def_id`.
pub fn lookup<'t, T>(
    tcx: TyCtxt<'_>,
    def_id: DefId,
    table: &'t [T],
    path: impl Fn(&T) -> &str,
) -> Option<&'t T> {
    let krate = tcx.crate_name(def_id.krate);
    let name = tcx.item_name(def_id);
    if !table.iter().any(|entry| {
        split_ends(path(entry))
            .is_some_and(|(first, _, last)| first == krate.as_str() && last == name.as_str())
    }) {
        return None;
    }
    let def_path = DefPath::of(tcx, def_id, krate, name);
    table.iter().find(|entry| def_path.matches(path(entry)))
}

fn is_subsequence<'a>(mut wanted: impl Iterator<Item = &'a str>, path: &[Symbol]) -> bool {
    let mut iter = path.iter();
    wanted.all(|segment| iter.any(|part| part.as_str() == segment))
}
