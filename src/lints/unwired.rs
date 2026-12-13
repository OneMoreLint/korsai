use std::collections::{BTreeMap, HashSet};

use super::report::{HELD_IN_MIND, clickable, counted};
use super::{Diagnostic, Lint, Location};
use crate::facts::{ItemId, ItemKind, Program};

/// Dead code is whatever production cannot reach: liveness spreads from the roots
/// (entry points, exported API of publishable libraries, dev-only packages, items the
/// rule never judges) along production references, and each dead group is reported once.
pub fn check(program: &Program) -> Vec<Diagnostic> {
    let refs = collect_refs(program);
    let (judged, alive) = liveness(program, &refs, false);

    let dead = |id: ItemId| judged[id.index()] && !alive[id.index()];
    let mut diagnostics = Vec::new();
    let mut groups = Groups::new(program.items.len());
    for (index, item) in program.items.iter().enumerate() {
        let id = ItemId::new(index);
        if !dead(id) {
            continue;
        }
        if item.allow_dead_code {
            diagnostics.push(report_suppressed(program, id));
            continue;
        }
        if let Some(parent) = nearest_judged_ancestor(program, &judged, id)
            && dead(parent)
            && !program.item(parent).allow_dead_code
        {
            groups.join(id, parent);
        }
    }
    // Dead code reached only from other dead code belongs to the same group; fields,
    // variants and trait impl members speak for the nearest judged item that holds them.
    for (holder, used) in refs.uses.iter().enumerate() {
        let holder = ItemId::new(holder);
        if alive[holder.index()] || program.item(holder).is_test() {
            continue;
        }
        let Some(from) = anchor(program, &judged, holder).filter(|&a| groupable(program, a, &dead))
        else {
            continue;
        };
        for &target in used {
            if let Some(to) = anchor(program, &judged, target).filter(|&a| groupable(program, a, &dead)) {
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
            .map(|group| report_group(program, &refs, group)),
    );
    diagnostics
}

/// Which items the rule judges and which of them production reaches. With
/// `judge_crate_allowed`, items silenced only by a bare crate-root `#![allow(dead_code)]` are
/// judged too instead of acting as roots (what the allow hides, for `crate_allow`).
fn liveness(program: &Program, refs: &Refs, judge_crate_allowed: bool) -> (Vec<bool>, Vec<bool>) {
    let trait_ids: HashSet<ItemId> = program.traits.iter().map(|t| t.item).collect();
    let judged: Vec<bool> = (0..program.items.len())
        .map(|index| is_judged(program, &trait_ids, ItemId::new(index), judge_crate_allowed))
        .collect();
    let alive = sweep(program, refs, &judged);
    (judged, alive)
}

/// Items a bare crate-root `#![allow(dead_code)]` keeps out of this rule although production
/// does not reach them.
pub fn hidden_by_crate_allow(program: &Program) -> Vec<bool> {
    let refs = collect_refs(program);
    let (judged, alive) = liveness(program, &refs, true);
    program
        .items
        .iter()
        .enumerate()
        .map(|(index, item)| item.crate_allow.is_some() && judged[index] && !alive[index])
        .collect()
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
                .is_none_or(|holder| !program.item(holder).is_test());
        if !is_prod {
            mark_with_parents(program, &mut refs.test, reference.item);
            continue;
        }
        // Production references without a holder come from `impl` headers: naming a type
        // in `impl Trait for Type` does not make the type used.
        if let Some(holder) = reference.holder {
            refs.uses[holder.index()].push(reference.item);
            refs.prod[reference.item.index()] += 1;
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
    judge_crate_allowed: bool,
) -> bool {
    let item = program.item(id);
    if item.is_test()
        || !matches!(
            item.kind,
            ItemKind::Function | ItemKind::Type | ItemKind::Constant
        )
        || item.trait_impl
    {
        return false;
    }
    let Some(file) = item.file else {
        // Generated outside the workspace (`include!(concat!(env!("OUT_DIR"), ..))`).
        return false;
    };
    if program.file(file).generated || program.file(file).test {
        return false;
    }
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
    if trait_ids.contains(&id) || item.parent.is_some_and(|parent| trait_ids.contains(&parent)) {
        return false;
    }
    let package = program.tree.package_of(item.owner);
    let is_pub_lib = package.is_some_and(|pkg| program.publishable_packages.contains(&pkg));
    let is_dev_only = package.is_some_and(|pkg| program.dev_only_packages.contains(&pkg));
    !(((item.exported && is_pub_lib) || is_dev_only) && !item.allow_dead_code)
}

fn is_root(program: &Program, judged: &[bool], id: ItemId) -> bool {
    let item = program.item(id);
    if item.is_test() || judged[id.index()] {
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
        if let Some(parent) = item.parent {
            children[parent.index()].push(ItemId::new(index));
        }
    }
    let mut alive = vec![false; count];
    let mut stack: Vec<ItemId> = (0..count)
        .map(ItemId::new)
        .filter(|&id| is_root(program, judged, id))
        .chain(program.derive_used.iter().copied())
        .collect();
    while let Some(id) = stack.pop() {
        if std::mem::replace(&mut alive[id.index()], true) {
            continue;
        }
        let item = program.item(id);
        // A used member keeps its type; a live type keeps its fields, variants and trait
        // impls, but not its inherent methods: those need their own production uses.
        stack.extend(item.parent);
        stack.extend(refs.uses[id.index()].iter().copied());
        stack.extend(children[id.index()].iter().copied().filter(|&child| {
            let child = program.item(child);
            matches!(child.kind, ItemKind::Field | ItemKind::Variant) || child.trait_impl
        }));
    }
    alive
}

fn groupable(program: &Program, id: ItemId, dead: &impl Fn(ItemId) -> bool) -> bool {
    dead(id) && !program.item(id).allow_dead_code
}

/// The judged item that speaks for `id`: itself, or its nearest judged ancestor.
fn anchor(program: &Program, judged: &[bool], id: ItemId) -> Option<ItemId> {
    if judged[id.index()] {
        return Some(id);
    }
    nearest_judged_ancestor(program, judged, id)
}

fn nearest_judged_ancestor(program: &Program, judged: &[bool], id: ItemId) -> Option<ItemId> {
    let mut cursor = program.item(id).parent;
    for _ in 0..8 {
        let parent = cursor?;
        if judged[parent.index()] {
            return Some(parent);
        }
        cursor = program.item(parent).parent;
    }
    None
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
        let mut at = id.index();
        while self.parent[at] != at {
            self.parent[at] = self.parent[self.parent[at]];
            at = self.parent[at];
        }
        ItemId::new(at)
    }

    fn join(&mut self, a: ItemId, b: ItemId) {
        let (a, b) = (self.find(a), self.find(b));
        let (low, high) = if a <= b { (a, b) } else { (b, a) };
        self.parent[high.index()] = low.index();
    }
}

fn report_suppressed(program: &Program, id: ItemId) -> Diagnostic {
    let name = item_display(program, id);
    Diagnostic {
        lint: Lint::UnwiredCode,
        message: format!(
            "`{name}` is unused in production and suppressed with `#[allow(dead_code)]`"
        ),
        key: name,
        location: location(program, id),
        notes: Vec::new(),
    }
}

fn report_group(program: &Program, refs: &Refs, mut group: Vec<ItemId>) -> Diagnostic {
    let in_group: HashSet<ItemId> = group.iter().copied().collect();
    let mut entered: HashSet<ItemId> = HashSet::new();
    for &holder in &group {
        for &target in &refs.uses[holder.index()] {
            if in_group.contains(&target) {
                entered.insert(target);
            }
        }
    }
    let place = |id: ItemId| {
        let item = program.item(id);
        let path = item.file.map_or("", |f| program.file(f).path.as_str());
        (path, item.line, item_display(program, id), item.column)
    };
    // Lead with what nothing else in the group uses, types first: deleting it frees the rest.
    group.sort_by_cached_key(|&id| {
        (
            entered.contains(&id),
            program.item(id).kind != ItemKind::Type,
            place(id),
        )
    });
    let lead = group[0];
    let name = item_display(program, lead);
    let location = location(program, lead);
    let test_count: usize = group.iter().map(|id| refs.test[id.index()]).sum();

    if let [only] = group.as_slice() {
        let message = if test_count > 0 {
            format!(
                "`{name}` is only referenced from tests ({})",
                counted(test_count, "test reference")
            )
        } else if refs.prod[only.index()] > 0 {
            format!("`{name}` is only referenced from code production never reaches")
        } else {
            format!("`{name}` is never referenced in production code")
        };
        return Diagnostic {
            lint: Lint::UnwiredCode,
            key: name,
            message,
            location,
            notes: Vec::new(),
        };
    }

    let size = counted(group.len(), "item");
    let message = if test_count > 0 {
        format!(
            "{size} around `{name}` are only referenced from tests ({})",
            counted(test_count, "test reference")
        )
    } else {
        format!("{size} around `{name}` are unreachable from production code")
    };
    let mut shown = group.clone();
    shown.sort_by_cached_key(|&id| place(id));
    let mut notes: Vec<String> = shown
        .iter()
        .take(HELD_IN_MIND)
        .map(|&id| {
            let (path, line, member, column) = place(id);
            let tests = refs.test[id.index()];
            let tested = if tests > 0 {
                format!(" ({})", counted(tests, "test reference"))
            } else {
                String::new()
            };
            let at = clickable(&Location {
                file: path.to_owned(),
                line,
                column,
            });
            format!("{at}: `{member}`{tested}")
        })
        .collect();
    if shown.len() > HELD_IN_MIND {
        notes.push(format!(
            "and {}",
            counted(shown.len() - HELD_IN_MIND, "more item")
        ));
    }
    Diagnostic {
        lint: Lint::UnwiredCode,
        key: name,
        message,
        location,
        notes,
    }
}

fn location(program: &Program, id: ItemId) -> Option<Location> {
    let item = program.item(id);
    item.file.map(|f| Location {
        file: program.file(f).path.clone(),
        line: item.line,
        column: item.column,
    })
}

fn mark_with_parents(program: &Program, bucket: &mut [usize], start: ItemId) {
    let mut cursor = Some(start);
    for _ in 0..8 {
        let Some(id) = cursor else {
            break;
        };
        if let Some(slot) = bucket.get_mut(id.index()) {
            *slot += 1;
        }
        cursor = program.item(id).parent;
    }
}

fn is_ancestor(program: &Program, child: ItemId, candidate: ItemId) -> bool {
    let mut cursor = program.item(child).parent;
    for _ in 0..8 {
        let Some(parent) = cursor else {
            return false;
        };
        if parent == candidate {
            return true;
        }
        cursor = program.item(parent).parent;
    }
    false
}

fn item_display(program: &Program, id: ItemId) -> String {
    let item = program.item(id);
    format!("{}::{}", program.tree.display(item.owner), item.name)
}

/// Which items production reaches, by `ItemId` index: the liveness this rule judges dead
/// code by, for rules that only report what production can run.
pub fn reachable(program: &Program) -> Vec<bool> {
    let refs = collect_refs(program);
    liveness(program, &refs, false).1
}
