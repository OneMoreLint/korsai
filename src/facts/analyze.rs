use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicUsize, Ordering};

use ra_ap_hir::Semantics;
use ra_ap_vfs::FileId as VfsFileId;

use super::access::Access;
use super::body::Forwarder;
use super::items::{self, Index};
use super::program::{File, FileId, ItemId, ItemKind, Program, Reference, Wrapper};
use super::walk::{Found, Place, Walker};
use crate::load::Loaded;

pub fn analyze(loaded: &Loaded) -> Program {
    let (mut program, index) = items::build(loaded);
    let found = walk_all(loaded, &program, &index);
    let mut included: HashMap<VfsFileId, FileId> = HashMap::new();
    for found in &found {
        for file in &found.included {
            if included.contains_key(&file.file) {
                continue;
            }
            let Some(path) = loaded.vfs.file_path(file.file).as_path().map(ra_ap_paths::AbsPath::to_path_buf) else {
                continue;
            };
            let Some(relative) = path.strip_prefix(&loaded.root) else {
                continue;
            };
            let lines = std::fs::read(&path)
                .map_or(0, |bytes| String::from_utf8_lossy(&bytes).lines().count());
            included.insert(file.file, FileId::new(program.files.len()));
            program.files.push(File {
                path: relative.as_str().replace('\\', "/"),
                module: file.module,
                test: file.test,
                lines,
            });
        }
    }
    let resolve = |place: &Place| match place {
        Place::Known(file) => Some(*file),
        Place::Included(file) => included.get(file).copied(),
    };
    let mut references: Vec<(Reference, Access)> = Vec::new();
    let mut forwarders: Vec<Forwarder> = Vec::new();
    let mut accessors: Vec<(ItemId, Wrapper)> = Vec::new();
    let mut unresolved = Vec::new();
    for found in found {
        for raw in found.references {
            let Some(file) = resolve(&raw.place) else {
                continue;
            };
            let copies = field_copies(&program, raw.item, raw.access);
            let reference = Reference {
                file,
                line: raw.line,
                from: raw.from,
                holder: raw.holder,
                item: raw.item,
                copies,
                test: raw.test,
            };
            references.push((reference, raw.result.unwrap_or(raw.access)));
        }
        for (place, mut clock) in found.clocks {
            if let Some(file) = resolve(&place) {
                clock.file = file;
                program.clock_uses.push(clock);
            }
        }
        forwarders.extend(found.forwarders);
        accessors.extend(found.accessors);
        unresolved.extend(found.unresolved);
    }
    references.sort_by_key(|(reference, _)| (reference.file, reference.line));
    program.wrappers = wrappers(forwarders, accessors);
    let (references, accesses): (Vec<Reference>, Vec<Access>) = references.into_iter().unzip();
    program.references = references;
    relax(&mut program, &accesses);
    super::escape::mark(&mut program, &unresolved);
    program
        .clock_uses
        .sort_by(|a, b| (a.file, a.line, a.call).cmp(&(b.file, b.line, b.call)));
    program
}

fn walk_all(loaded: &Loaded, program: &Program, index: &Index) -> Vec<Found> {
    let threads = std::thread::available_parallelism().map_or(4, std::num::NonZero::get);
    let mut order: Vec<usize> = (0..index.sources.len()).collect();
    order.sort_by_key(|&at| std::cmp::Reverse(program.file(index.sources[at].file).lines));
    let next = AtomicUsize::new(0);
    let mut results: Vec<(usize, Found)> = std::thread::scope(|scope| {
        let workers: Vec<_> = (0..threads)
            .map(|_| {
                let db = loaded.db.clone();
                let order = &order;
                let next = &next;
                scope.spawn(move || {
                    let sema = Semantics::new(&db);
                    let mut done = Vec::new();
                    loop {
                        let at = next.fetch_add(1, Ordering::Relaxed);
                        let Some(&source) = order.get(at) else {
                            break;
                        };
                        let mut walker = Walker::new(&sema, index, program);
                        walker.walk(index.sources[source]);
                        done.push((source, walker.found));
                    }
                    done
                })
            })
            .collect();
        workers
            .into_iter()
            .filter_map(|worker| worker.join().ok())
            .flatten()
            .collect()
    });
    results.sort_by_key(|(source, _)| *source);
    results.into_iter().map(|(_, found)| found).collect()
}

fn wrappers(mut forwarders: Vec<Forwarder>, accessors: Vec<(ItemId, Wrapper)>) -> HashMap<ItemId, Wrapper> {
    forwarders.sort_by_key(|forwarder| forwarder.item);
    let mut wrappers = HashMap::new();
    for forwarder in forwarders {
        if reaches(&wrappers, forwarder.target, forwarder.item) {
            continue;
        }
        wrappers.insert(
            forwarder.item,
            Wrapper::Forwarder {
                target: forwarder.target,
                fields: forwarder.fields,
            },
        );
    }
    for (item, accessor) in accessors {
        wrappers.entry(item).or_insert(accessor);
    }
    let read: HashSet<ItemId> = wrappers
        .values()
        .filter_map(|wrapper| match wrapper {
            Wrapper::Accessor {
                lent, copied, stored, ..
            } => Some(lent.iter().chain(copied).filter(move |field| !stored.contains(field))),
            Wrapper::Forwarder { .. } => None,
        })
        .flatten()
        .copied()
        .collect();
    for wrapper in wrappers.values_mut() {
        if let Wrapper::Accessor {
            lent, copied, stored, ..
        } = wrapper
        {
            for field in stored.iter().filter(|field| read.contains(field)) {
                copied.retain(|other| other != field);
                lent.push(*field);
            }
        }
    }
    wrappers
}

fn reaches(wrappers: &HashMap<ItemId, Wrapper>, from: ItemId, to: ItemId) -> bool {
    let mut at = from;
    let mut seen = HashSet::new();
    loop {
        if at == to {
            return true;
        }
        if !seen.insert(at) {
            return false;
        }
        match wrappers.get(&at) {
            Some(Wrapper::Forwarder { target, .. }) => at = *target,
            _ => return false,
        }
    }
}

pub fn field_copies(program: &Program, field: ItemId, access: Access) -> bool {
    program.item(field).kind == ItemKind::Field && fields_copy(program, &[field], access)
}

fn fields_copy(program: &Program, fields: &[ItemId], access: Access) -> bool {
    match access {
        Access::CopyOrRead => true,
        Access::Work => false,
        Access::SharedBorrow => fields.iter().all(|&field| program.field(field).plain()),
        Access::MethodCall => fields.iter().all(|&field| program.field(field).scalar()),
    }
}

fn relax(program: &mut Program, accesses: &[Access]) {
    for (index, &access) in accesses.iter().enumerate() {
        let Some(reference) = program.references.get(index) else {
            continue;
        };
        let mut item = reference.item;
        for _ in 0..256 {
            match program.wrappers.get(&item) {
                Some(Wrapper::Forwarder { target, .. }) => item = *target,
                _ => break,
            }
        }
        let copies = match program.wrappers.get(&item) {
            Some(Wrapper::Accessor {
                lent,
                to_read: true,
                ..
            }) if !lent.is_empty() => Some(fields_copy(program, lent, access)),
            _ => None,
        };
        if let Some(copies) = copies
            && let Some(reference) = program.references.get_mut(index)
        {
            reference.copies = copies;
        }
    }
}
