//! Which design change fits the lock of a poisoned-lock finding. The analysis of the code
//! under every guard of the lock selects one of four rows. It never removes a finding.

use std::collections::hash_map::Entry;
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet, VecDeque};

use crate::facts::{FileId, ItemId, LockSection, PanicKind, PanicSite, Program};
use crate::wire::{CanonicalKey, WireLock, WireLockData};

use crate::lints::report::{item_display, production_callees, when_it_panics};

/// The widest word that one atomic operation changes.
const ATOMIC_BITS: u64 = 64;

type SiteKey = (FileId, u32, u32, (u32, u32), Option<ItemId>);

fn key_of(site: &PanicSite) -> SiteKey {
    (site.file, site.line, site.column, site.end, site.holder)
}

/// A panic that runs under the guard of a lock.
#[derive(Clone)]
pub struct Panicking {
    pub holder: String,
    pub at: String,
    pub reason: String,
    pub through: Option<String>,
}

enum Under {
    Panics(Panicking),
    Unclear { reason: String, at: String },
}

#[derive(Clone)]
pub enum Row {
    Panics(Panicking),
    Atomic { fields: Vec<String> },
    Owner { data: String },
    Undecided { reason: String, at: String },
}

impl Row {
    /// The advice.
    pub fn fix(&self) -> String {
        match self {
            Row::Panics(found) => {
                let through = found.through.as_ref().map_or_else(String::new, |callee| {
                    format!(" in `{callee}`, which it calls")
                });
                format!(
                    "`{}` can panic while it holds this lock (`{}`, {}{through}); make the critical section unable to panic: check the input before you take the lock, let that code return an error instead of panicking, and send or notify after the guard drops; `expect` on the lock result can stay",
                    found.holder, found.at, found.reason
                )
            }
            Row::Atomic { fields } => format!(
                "this lock is not necessary: every holder only reads and writes {}; pack them into one atomic word and change it with `fetch_update`, so that one atomic operation replaces each critical section",
                fields.join(", ")
            ),
            Row::Owner { data } => format!(
                "move `{data}` into one task or thread that owns it; other code sends requests to the owner through a channel, so no lock and no shared mutable state remain"
            ),
            Row::Undecided { reason, at } => {
                format!("korsai cannot see all code under this lock: {reason} at `{at}`")
            }
        }
    }

    /// Whether the row has no design change to name.
    pub fn is_undecided(&self) -> bool {
        matches!(self, Row::Undecided { .. })
    }

    fn outcome(&self) -> String {
        match self {
            Row::Panics(found) => format!("a panic can run under the guard at `{}`", found.at),
            Row::Atomic { .. } => {
                "no section can panic, and the guarded data is scalars of at most 64 bits"
                    .to_owned()
            }
            Row::Owner { data } => {
                format!("no section can panic, and `{data}` is not scalars of at most 64 bits")
            }
            Row::Undecided { reason, at } => format!("undecided, {reason} at `{at}`"),
        }
    }
}

/// What the analysis selects for one lock, for the sites that take it.
pub struct Selected {
    pub label: String,
    pub row: Row,
    pub sections: usize,
}

impl Selected {
    pub fn evidence(&self) -> String {
        let plural = if self.sections == 1 { "" } else { "s" };
        format!(
            "{}: {} critical section{plural}; {}",
            self.label,
            self.sections,
            self.row.outcome()
        )
    }
}

#[derive(Default)]
pub struct Locks {
    by_site: HashMap<SiteKey, Selected>,
}

impl Locks {
    pub fn build(program: &Program) -> Locks {
        let poisoned: HashSet<SiteKey> = program
            .panic_sites
            .iter()
            .filter(|site| site.kind == PanicKind::Poisoned && site.macro_body.is_none())
            .map(key_of)
            .collect();
        if poisoned.is_empty() || program.lock_sections.is_empty() {
            return Locks::default();
        }
        let matches_site = |section: &LockSection| {
            section.unwrapped_at.is_some_and(|at| {
                poisoned.contains(&(section.file, at.line, at.column, at.end, section.holder))
            })
        };
        let mut shared: BTreeMap<&CanonicalKey, Vec<&LockSection>> = BTreeMap::new();
        for section in &program.lock_sections {
            if let WireLock::Field { field, .. } = &section.lock {
                shared.entry(field).or_default().push(section);
            }
        }
        let mut finder = Finder::new(program);
        let mut by_site = HashMap::new();
        for section in &program.lock_sections {
            if !matches_site(section) {
                continue;
            }
            let Some(at) = section.unwrapped_at else {
                continue;
            };
            let selected = match &section.lock {
                WireLock::Field { field, name, data } => {
                    let sections = shared.get(field).map_or(&[][..], Vec::as_slice);
                    Selected {
                        label: format!("lock `{name}`"),
                        row: finder.row(program, sections, Some(data)),
                        sections: sections.len(),
                    }
                }
                WireLock::Opaque { .. } => Selected {
                    label: format!("the lock taken at `{}`", place(program, section)),
                    row: finder.row(program, &[section], None),
                    sections: 1,
                },
            };
            let key = (section.file, at.line, at.column, at.end, section.holder);
            match by_site.entry(key) {
                Entry::Vacant(slot) => {
                    slot.insert(selected);
                }
                Entry::Occupied(mut slot) => {
                    slot.insert(Selected {
                        label: "two lock acquisitions".to_owned(),
                        row: Row::Undecided {
                            reason:
                                "two lock acquisitions are written at one place, such as in a macro"
                                    .to_owned(),
                            at: place(program, section),
                        },
                        sections: 2,
                    });
                }
            }
        }
        Locks { by_site }
    }

    pub fn selected(&self, site: &PanicSite) -> Option<&Selected> {
        self.by_site.get(&key_of(site))
    }
}

fn place(program: &Program, section: &LockSection) -> String {
    let path = program
        .file(section.file)
        .map_or("?", |file| file.path.as_str());
    format!("{path}:{}", section.line)
}

struct Finder<'p> {
    program: &'p Program,
    callees: HashMap<ItemId, Vec<ItemId>>,
    by_holder: HashMap<ItemId, Vec<&'p PanicSite>>,
    by_file: HashMap<FileId, Vec<&'p PanicSite>>,
}

impl<'p> Finder<'p> {
    fn new(program: &'p Program) -> Finder<'p> {
        let mut by_holder: HashMap<ItemId, Vec<&PanicSite>> = HashMap::new();
        let mut by_file: HashMap<FileId, Vec<&PanicSite>> = HashMap::new();
        for site in program
            .panic_sites
            .iter()
            .filter(|site| site.kind != PanicKind::Poisoned)
        {
            if let Some(holder) = site.holder {
                by_holder.entry(holder).or_default().push(site);
            }
            by_file.entry(site.file).or_default().push(site);
        }
        Finder {
            program,
            callees: production_callees(program),
            by_holder,
            by_file,
        }
    }

    fn row(
        &mut self,
        program: &Program,
        sections: &[&LockSection],
        data: Option<&WireLockData>,
    ) -> Row {
        let mut panicking: Vec<(String, u32, u32, Panicking)> = Vec::new();
        let mut unclear: Vec<(String, u32, u32, String, String)> = Vec::new();
        for section in sections.iter().filter(|_| data.is_some()) {
            let Some(path) = program.file(section.file).map(|file| file.path.clone()) else {
                continue;
            };
            match self.panic_under(section) {
                Some(Under::Panics(found)) => {
                    panicking.push((path, section.line, section.column, found));
                }
                Some(Under::Unclear { reason, at }) if section.blocker.is_none() => {
                    unclear.push((path, section.line, section.column, reason, at));
                }
                Some(Under::Unclear { .. }) | None => {}
            }
        }
        panicking.sort_by(|a, b| (&a.0, a.1, a.2).cmp(&(&b.0, b.1, b.2)));
        if let Some((_, _, _, found)) = panicking.into_iter().next() {
            return Row::Panics(found);
        }
        let mut undecided: Vec<(String, u32, u32, String, String)> = sections
            .iter()
            .filter_map(|section| {
                let path = program.file(section.file)?.path.clone();
                let (reason, at) = match (&section.lock, &section.blocker) {
                    (WireLock::Opaque { reason }, _) => (reason.clone(), place(program, section)),
                    (WireLock::Field { .. }, Some((reason, at))) => (reason.clone(), at.clone()),
                    (WireLock::Field { .. }, None) => return None,
                };
                Some((path, section.line, section.column, reason, at))
            })
            .collect();
        undecided.extend(unclear);
        undecided.sort();
        if let Some((_, _, _, reason, at)) = undecided.into_iter().next() {
            return Row::Undecided { reason, at };
        }
        let Some(data) = data else {
            return Row::Undecided {
                reason: "the lock has no identity".to_owned(),
                at: sections
                    .first()
                    .map_or_else(String::new, |section| place(program, section)),
            };
        };
        match &data.scalars {
            Some(scalars)
                if scalars
                    .iter()
                    .map(|scalar| u64::from(scalar.bits))
                    .sum::<u64>()
                    <= ATOMIC_BITS =>
            {
                Row::Atomic {
                    fields: scalars
                        .iter()
                        .map(|scalar| {
                            if scalar.name == "the value" {
                                "the value".to_owned()
                            } else {
                                format!("`{}`", scalar.name)
                            }
                        })
                        .collect(),
                }
            }
            _ => Row::Owner {
                data: data.ty.clone(),
            },
        }
    }

    /// A panic that runs while the guard of `section` is live: in its code, or in a
    /// function that code calls, directly or through other functions.
    fn panic_under(&self, section: &LockSection) -> Option<Under> {
        let holder = section
            .holder
            .and_then(|holder| item_display(self.program, holder))
            .or_else(|| {
                self.program
                    .file(section.file)
                    .map(|file| file.path.clone())
            })?;
        let mut unclear: Option<Under> = None;
        let in_scope: Vec<&PanicSite> = section
            .scope
            .and_then(|scope| {
                Some(
                    self.by_file
                        .get(&section.file)?
                        .iter()
                        .filter(|site| {
                            site.holder == section.holder
                                && (site.line, site.column) >= (scope.line, scope.column)
                                && site.end <= scope.end
                        })
                        .copied()
                        .collect(),
                )
            })
            .unwrap_or_default();
        let nested = |site: &PanicSite| {
            section.scope.is_some_and(|scope| {
                site.closure.is_some_and(|closure| {
                    (closure.line, closure.column) >= (scope.line, scope.column)
                        && closure.end <= scope.end
                })
            })
        };
        if let Some(site) = in_scope
            .iter()
            .filter(|site| !nested(site) && site.macro_body.is_none())
            .min_by_key(|site| (site.line, site.column))
        {
            return Some(Under::Panics(self.panicking(holder, site, None)));
        }
        if let Some(site) = in_scope.first() {
            unclear = Some(self.unclear(site));
        }
        let mut seen: BTreeSet<ItemId> = BTreeSet::new();
        let mut queue: VecDeque<ItemId> = VecDeque::new();
        for &callee in &section.callees {
            if seen.insert(callee) {
                queue.push_back(callee);
            }
        }
        let mut best: Option<(usize, &PanicSite)> = None;
        let mut depth = 0;
        while !queue.is_empty() && best.is_none() {
            let mut reached: Vec<&PanicSite> = Vec::new();
            let mut hidden: Vec<&PanicSite> = Vec::new();
            for _ in 0..queue.len() {
                let Some(current) = queue.pop_front() else {
                    break;
                };
                for &site in self.by_holder.get(&current).into_iter().flatten() {
                    if site.closure.is_some() || site.macro_body.is_some() {
                        hidden.push(site);
                    } else {
                        reached.push(site);
                    }
                }
                for &next in self.callees.get(&current).into_iter().flatten() {
                    if seen.insert(next) {
                        queue.push_back(next);
                    }
                }
            }
            if let Some(site) = reached
                .into_iter()
                .min_by_key(|site| (site.file, site.line, site.column))
            {
                best = Some((depth, site));
            } else if unclear.is_none()
                && let Some(site) = hidden.into_iter().next()
            {
                unclear = Some(self.unclear(site));
            }
            depth += 1;
        }
        let Some((_, site)) = best else {
            return unclear;
        };
        let through = site
            .holder
            .and_then(|holder| item_display(self.program, holder));
        Some(Under::Panics(self.panicking(holder, site, through)))
    }

    fn unclear(&self, site: &PanicSite) -> Under {
        let path = self
            .program
            .file(site.file)
            .map_or("?", |file| file.path.as_str());
        Under::Unclear {
            reason: if site.closure.is_some() {
                "a closure under the guard holds a panic that may run after the guard drops"
            } else {
                "a macro body under the guard holds a panic that korsai cannot place"
            }
            .to_owned(),
            at: format!("{path}:{}", site.line),
        }
    }

    fn panicking(&self, holder: String, site: &PanicSite, through: Option<String>) -> Panicking {
        let path = self
            .program
            .file(site.file)
            .map_or("?", |file| file.path.as_str());
        Panicking {
            holder,
            at: format!("{path}:{}", site.line),
            reason: format!("`{}` {}", site.call, when_it_panics(site.kind)),
            through,
        }
    }
}
