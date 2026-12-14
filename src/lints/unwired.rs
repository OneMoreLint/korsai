use std::collections::{BTreeMap, HashSet};

use super::report::{HELD_IN_MIND, counted, delete_items, item_display, item_location};
use super::{Diagnostic, Lint, Location};
use crate::diagnostic::Edit;
use crate::facts::{Item, ItemId, ItemKind, Program, Visibility};

const MAX_ANCESTOR_DEPTH: usize = 8;

#[derive(Clone, Copy, PartialEq, Eq)]
enum CrateAllowPolicy {
    Honor,
    Judge,
}

/// Shared workspace reference and production-liveness facts for `unwired-code`,
/// `crate_allow` and `fake-implementation`.
pub struct Liveness {
    refs: Refs,
    judged: Vec<bool>,
    alive: Vec<bool>,
    hidden_by_crate_allow: Vec<bool>,
}

impl Liveness {
    pub fn new(program: &Program) -> Self {
        let refs = collect_refs(program);
        let trait_ids: HashSet<ItemId> = program.traits.iter().map(|t| t.item).collect();
        let (judged, alive) = compute_liveness(program, &refs, &trait_ids, CrateAllowPolicy::Honor);
        let hidden_by_crate_allow = if program.items.iter().any(|item| item.crate_allow.is_some()) {
            let (judged_all, alive_all) =
                compute_liveness(program, &refs, &trait_ids, CrateAllowPolicy::Judge);
            program
                .items
                .iter()
                .zip(judged_all.iter().zip(&alive_all))
                .map(|(item, (&judged, &alive))| item.crate_allow.is_some() && judged && !alive)
                .collect()
        } else {
            Vec::new()
        };
        Self {
            refs,
            judged,
            alive,
            hidden_by_crate_allow,
        }
    }

    pub fn is_reachable(&self, id: ItemId) -> bool {
        is_set(&self.alive, id)
    }

    pub fn has_hidden_by_crate_allow(&self) -> bool {
        !self.hidden_by_crate_allow.is_empty()
    }

    pub fn is_hidden_by_crate_allow(&self, id: ItemId) -> bool {
        is_set(&self.hidden_by_crate_allow, id)
    }
}

/// Dead code is whatever production cannot reach: liveness spreads from the roots
/// (entry points, exported API of publishable libraries, dev-only packages, items the
/// rule never judges) along production references, and each dead group is reported once.
pub fn check(program: &Program, liveness: &Liveness) -> Vec<Diagnostic> {
    let Liveness {
        refs,
        judged,
        alive,
        ..
    } = liveness;

    let dead = |id: ItemId| is_set(judged, id) && !is_set(alive, id);
    let mut diagnostics = Vec::new();
    let mut groups = Groups::new(program.items.len());
    for (index, item) in program.items.iter().enumerate() {
        let id = ItemId::new(index);
        if !dead(id) {
            continue;
        }
        if item.allow_dead_code {
            diagnostics.extend(report_suppressed(program, id));
            continue;
        }
        if let Some(parent) = nearest_judged_ancestor(program, judged, id)
            && dead(parent)
            && program
                .item(parent)
                .is_some_and(|parent| !parent.allow_dead_code)
        {
            groups.join(id, parent);
        }
    }
    // Dead code reached only from other dead code belongs to the same group; fields,
    // variants and trait impl members speak for the nearest judged item that holds them.
    for (holder, used) in refs.uses.iter().enumerate() {
        let holder = ItemId::new(holder);
        if is_set(alive, holder) || program.item(holder).is_none_or(Item::is_test) {
            continue;
        }
        let Some(from) = anchor(program, judged, holder).filter(|&a| groupable(program, a, &dead))
        else {
            continue;
        };
        for &target in used {
            if let Some(to) =
                anchor(program, judged, target).filter(|&a| groupable(program, a, &dead))
            {
                groups.join(from, to);
            }
        }
    }

    let mut members: BTreeMap<ItemId, Vec<ItemId>> = BTreeMap::new();
    for (index, item) in program.items.iter().enumerate() {
        let id = ItemId::new(index);
        if dead(id) && !item.allow_dead_code {
            members.entry(groups.find(id)).or_default().push(id);
        }
    }
    diagnostics.extend(
        members
            .into_values()
            .filter_map(|group| report_group(program, refs, &group)),
    );
    diagnostics
}

/// Which items the rule judges and which of them production reaches. Under
/// [`CrateAllowPolicy::Judge`], items silenced only by a bare crate-root `#![allow(dead_code)]`
/// are judged too instead of acting as roots (what the allow hides, for `crate_allow`).
fn compute_liveness(
    program: &Program,
    refs: &Refs,
    trait_ids: &HashSet<ItemId>,
    policy: CrateAllowPolicy,
) -> (Vec<bool>, Vec<bool>) {
    let judged: Vec<bool> = (0..program.items.len())
        .map(|index| is_judged(program, trait_ids, ItemId::new(index), policy))
        .collect();
    let alive = sweep(program, refs, &judged);
    (judged, alive)
}

struct Refs {
    /// Production references, by holder.
    uses: Vec<Vec<ItemId>>,
    /// Production references to each item, from any holder.
    prod: Vec<usize>,
    /// Test references to each item or to one of its members.
    test: Vec<usize>,
}

fn collect_refs(program: &Program) -> Refs {
    let count = program.items.len();
    let mut refs = Refs {
        uses: vec![Vec::new(); count],
        prod: vec![0; count],
        test: vec![0; count],
    };
    for reference in &program.references {
        if reference.holder == Some(reference.item) {
            continue;
        }
        // A member mentioning its own type (`fn f(&self) -> Self`) says nothing about the type.
        if let Some(holder) = reference.holder
            && is_ancestor(program, holder, reference.item)
        {
            continue;
        }
        let is_prod = !reference.test
            && reference
                .holder
                .is_none_or(|holder| program.item(holder).is_some_and(|item| !item.is_test()));
        if !is_prod {
            mark_with_parents(program, &mut refs.test, reference.item);
            continue;
        }
        // Production references without a holder come from `impl` headers: naming a type
        // in `impl Trait for Type` does not make the type used.
        if let Some(holder) = reference.holder
            && let Some(used) = refs.uses.get_mut(holder.index())
            && let Some(count) = refs.prod.get_mut(reference.item.index())
        {
            used.push(reference.item);
            *count += 1;
        }
    }
    for used in &mut refs.uses {
        used.sort_unstable();
        used.dedup();
    }
    refs
}

/// Items the rule may report: production functions, types and constants with a real
/// workspace location that no exemption covers. Everything else it never reports is a root.
fn is_judged(
    program: &Program,
    trait_ids: &HashSet<ItemId>,
    id: ItemId,
    policy: CrateAllowPolicy,
) -> bool {
    let Some(item) = program.item(id) else {
        return false;
    };
    if item.is_test()
        || !matches!(
            item.kind,
            ItemKind::Function | ItemKind::Type | ItemKind::Constant
        )
        || item.trait_impl
        || (item.visibility != Visibility::Private && program.dev_only_gate(id).is_some())
    {
        return false;
    }
    // Generated outside the workspace (`include!(concat!(env!("OUT_DIR"), ..))`).
    if item
        .file
        .and_then(|file| program.file(file))
        .is_none_or(|file| file.generated || file.test)
    {
        return false;
    }
    let judge_crate_allowed = policy == CrateAllowPolicy::Judge;
    if item.is_entry_or_ffi
        || item.from_macro
        || (item.dead_code_justified && !(judge_crate_allowed && item.crate_allow.is_some()))
        || item
            .name
            .rsplit("::")
            .next()
            .is_some_and(|leaf| leaf.starts_with('_'))
    {
        return false;
    }
    if trait_ids.contains(&id)
        || item
            .parent
            .is_some_and(|parent| trait_ids.contains(&parent))
    {
        return false;
    }
    let package = program.tree.package_of(item.owner);
    let is_pub_lib = package.is_some_and(|pkg| program.publishable_packages.contains(&pkg));
    let is_dev_only = package.is_some_and(|pkg| program.dev_only_packages.contains(&pkg));
    !(((item.exported && is_pub_lib) || is_dev_only) && !item.allow_dead_code)
}

fn is_root(program: &Program, judged: &[bool], id: ItemId) -> bool {
    let Some(item) = program.item(id) else {
        return false;
    };
    if item.is_test() || is_set(judged, id) {
        return false;
    }
    match item.kind {
        // Fields and variants live with their type; trait impl members with their self
        // type, unless the impl is for a foreign or generic type (no local parent).
        ItemKind::Field | ItemKind::Variant => false,
        ItemKind::Impl => item.trait_impl && item.parent.is_none(),
        ItemKind::Function | ItemKind::Constant | ItemKind::Type => {
            !item.trait_impl || item.parent.is_none()
        }
    }
}

fn sweep(program: &Program, refs: &Refs, judged: &[bool]) -> Vec<bool> {
    let count = program.items.len();
    let mut children: Vec<Vec<ItemId>> = vec![Vec::new(); count];
    for (index, item) in program.items.iter().enumerate() {
        if let Some(parent) = item.parent
            && let Some(siblings) = children.get_mut(parent.index())
        {
            siblings.push(ItemId::new(index));
        }
    }
    let mut alive = vec![false; count];
    let mut stack: Vec<ItemId> = (0..count)
        .map(ItemId::new)
        .filter(|&id| is_root(program, judged, id))
        .chain(program.derive_used.iter().copied())
        .collect();
    while let Some(id) = stack.pop() {
        let Some(seen) = alive.get_mut(id.index()) else {
            continue;
        };
        if std::mem::replace(seen, true) {
            continue;
        }
        let Some(item) = program.item(id) else {
            continue;
        };
        // A used member keeps its type; a live type keeps its fields, variants and trait
        // impls, but not its inherent methods: those need their own production uses.
        stack.extend(item.parent);
        if let Some(used) = refs.uses.get(id.index()) {
            stack.extend(used.iter().copied());
        }
        if let Some(members) = children.get(id.index()) {
            stack.extend(members.iter().copied().filter(|&child| {
                program.item(child).is_some_and(|child| {
                    matches!(child.kind, ItemKind::Field | ItemKind::Variant) || child.trait_impl
                })
            }));
        }
    }
    alive
}

fn groupable(program: &Program, id: ItemId, dead: &impl Fn(ItemId) -> bool) -> bool {
    dead(id) && program.item(id).is_some_and(|item| !item.allow_dead_code)
}

/// The judged item that speaks for `id`: itself, or its nearest judged ancestor.
fn anchor(program: &Program, judged: &[bool], id: ItemId) -> Option<ItemId> {
    if is_set(judged, id) {
        return Some(id);
    }
    nearest_judged_ancestor(program, judged, id)
}

fn strict_ancestors(program: &Program, id: ItemId) -> impl Iterator<Item = ItemId> + '_ {
    std::iter::successors(program.item(id).and_then(|item| item.parent), |&parent| {
        program.item(parent)?.parent
    })
    .take(MAX_ANCESTOR_DEPTH)
}

fn nearest_judged_ancestor(program: &Program, judged: &[bool], id: ItemId) -> Option<ItemId> {
    strict_ancestors(program, id).find(|&parent| is_set(judged, parent))
}

struct Groups {
    parent: Vec<usize>,
}

impl Groups {
    fn new(count: usize) -> Groups {
        Groups {
            parent: (0..count).collect(),
        }
    }

    fn find(&mut self, id: ItemId) -> ItemId {
        let mut root = id.index();
        while let Some(&up) = self.parent.get(root)
            && up != root
        {
            root = up;
        }
        let mut at = id.index();
        while let Some(up) = self.parent.get_mut(at)
            && *up != root
        {
            at = std::mem::replace(up, root);
        }
        ItemId::new(root)
    }

    fn join(&mut self, a: ItemId, b: ItemId) {
        let (a, b) = (self.find(a), self.find(b));
        let (low, high) = if a <= b { (a, b) } else { (b, a) };
        if let Some(up) = self.parent.get_mut(high.index()) {
            *up = low.index();
        }
    }
}

fn report_suppressed(program: &Program, id: ItemId) -> Option<Diagnostic> {
    let name = item_display(program, id)?;
    Some(Diagnostic {
        edits: Vec::new(),
        lint: Lint::UnwiredCode,
        message: format!(
            "`{name}` is unused in production and suppressed with `#[allow(dead_code)]`"
        ),
        location: item_location(program, id),
        evidence: vec![
            "the `#[allow(dead_code)]` gives no `reason`, so it reads as hiding dead code"
                .to_owned(),
        ],
        fix: format!("delete `{name}`, or call it from production code and drop the allow"),
        legit_if: kept_on_purpose(&format!("`{name}`")),
        key: name,
    })
}

/// When unused items are fine: korsai cannot see every use.
fn kept_on_purpose(what: &str) -> String {
    format!(
        "{what} is used where korsai cannot see, such as by symbol name, through FFI, or by a build configuration not checked here; then add `#[allow(dead_code, reason = \"<reason>\")]`"
    )
}

#[derive(PartialEq, Eq, PartialOrd, Ord)]
struct MemberPlace<'a> {
    path: &'a str,
    line: u32,
    name: String,
    column: u32,
}

fn report_group(program: &Program, refs: &Refs, group: &[ItemId]) -> Option<Diagnostic> {
    let in_group: HashSet<ItemId> = group.iter().copied().collect();
    let mut entered: HashSet<ItemId> = HashSet::new();
    for &holder in group {
        for &target in refs.uses.get(holder.index()).into_iter().flatten() {
            if in_group.contains(&target) {
                entered.insert(target);
            }
        }
    }
    let mut members: Vec<(ItemId, MemberPlace<'_>)> = group
        .iter()
        .filter_map(|&id| {
            let item = program.item(id)?;
            let path = item
                .file
                .and_then(|file| program.file(file))
                .map_or("", |file| file.path.as_str());
            let place = MemberPlace {
                path,
                line: item.line,
                name: item_display(program, id)?,
                column: item.column,
            };
            Some((id, place))
        })
        .collect();
    members.sort_by(|(_, a), (_, b)| a.cmp(b));

    // Lead with what nothing else in the group uses, types first: deleting it frees the rest.
    let &(lead, ref lead_place) = members.iter().min_by_key(|&&(id, _)| {
        (
            entered.contains(&id),
            program
                .item(id)
                .is_none_or(|item| item.kind != ItemKind::Type),
        )
    })?;
    let name = lead_place.name.clone();
    let location = item_location(program, lead);
    let test_count: usize = group
        .iter()
        .filter_map(|id| refs.test.get(id.index()))
        .sum();

    if let [(only, _)] = members.as_slice() {
        return Some(report_single(
            program, refs, *only, name, location, test_count,
        ));
    }

    let size = counted(members.len(), "item");
    let message = if test_count > 0 {
        format!(
            "{size} around `{name}` are only referenced from tests ({})",
            counted(test_count, "test reference")
        )
    } else {
        format!("{size} around `{name}` are unreachable from production code")
    };
    let mut evidence: Vec<String> = members
        .iter()
        .take(HELD_IN_MIND)
        .map(|(id, place)| {
            let tests = refs.test.get(id.index()).copied().unwrap_or_default();
            let tested = if tests > 0 {
                format!(" ({})", counted(tests, "test reference"))
            } else {
                String::new()
            };
            // The lead is the finding's location.
            if *id == lead {
                format!("here: `{}`{tested}", place.name)
            } else {
                format!(
                    "{}:{}:{}: `{}`{tested}",
                    place.path, place.line, place.column, place.name
                )
            }
        })
        .collect();
    if members.len() > HELD_IN_MIND {
        evidence.push(format!(
            "and {}",
            counted(members.len() - HELD_IN_MIND, "more item")
        ));
    }
    let ids: Vec<ItemId> = members.iter().map(|&(id, _)| id).collect();
    Some(Diagnostic {
        edits: deletion(program, test_count, &ids),
        lint: Lint::UnwiredCode,
        message,
        location,
        evidence,
        fix: if test_count > 0 {
            format!(
                "delete these {size} and the tests that only exercise them, starting with `{name}`, which nothing else in the group uses; or call `{name}` from production code"
            )
        } else {
            format!(
                "delete these {size}, starting with `{name}`, which nothing else in the group uses; or call `{name}` from production code"
            )
        },
        legit_if: kept_on_purpose("the group"),
        key: name,
    })
}

/// Deletes `ids` when nothing refers to them, not a test (`references` counts those) and
/// not other unreachable code; else the finding needs a person.
fn deletion(program: &Program, references: usize, ids: &[ItemId]) -> Vec<Edit> {
    if references == 0 {
        delete_items(program, ids)
    } else {
        Vec::new()
    }
}

/// A dead item alone: no other unused item references it or is referenced by it.
fn report_single(
    program: &Program,
    refs: &Refs,
    only: ItemId,
    name: String,
    location: Option<Location>,
    test_count: usize,
) -> Diagnostic {
    let fix = if test_count > 0 {
        format!(
            "delete `{name}` and the tests that only exercise it, or call it from production code"
        )
    } else {
        format!("delete `{name}`, or call it from production code")
    };
    let unreachable = refs.prod.get(only.index()).copied().unwrap_or_default();
    let (message, evidence) = if test_count > 0 {
        (
            format!(
                "`{name}` is only referenced from tests ({})",
                counted(test_count, "test reference")
            ),
            format!(
                "{} and no production reference",
                counted(test_count, "test reference")
            ),
        )
    } else if unreachable > 0 {
        (
            format!("`{name}` is only referenced from code production never reaches"),
            format!(
                "{} from code that no binary `main`, entry point or public library API reaches",
                counted(unreachable, "reference")
            ),
        )
    } else {
        (
            format!("`{name}` is never referenced in production code"),
            "nothing references it outside its own definition".to_owned(),
        )
    };
    Diagnostic {
        edits: deletion(program, test_count + unreachable, &[only]),
        lint: Lint::UnwiredCode,
        message,
        location,
        evidence: vec![evidence],
        fix,
        legit_if: kept_on_purpose(&format!("`{name}`")),
        key: name,
    }
}

fn mark_with_parents(program: &Program, bucket: &mut [usize], start: ItemId) {
    for id in std::iter::once(start)
        .chain(strict_ancestors(program, start))
        .take(MAX_ANCESTOR_DEPTH)
    {
        if let Some(slot) = bucket.get_mut(id.index()) {
            *slot += 1;
        }
    }
}

fn is_ancestor(program: &Program, child: ItemId, candidate: ItemId) -> bool {
    strict_ancestors(program, child).any(|parent| parent == candidate)
}

fn is_set(flags: &[bool], id: ItemId) -> bool {
    flags.get(id.index()).copied().unwrap_or(false)
}
