use std::collections::{BTreeMap, HashSet};

use crate::diagnostic::Location;
use crate::facts::{Item, ItemId, NodeId, Program, Reexport, ReexportKind, TargetKind};
use crate::lints::report::{clickable, item_display, item_location, key_path, legit};
use crate::lints::{Diagnostic, Lint};
use crate::settings::ShimReexportOptions;

/// `pub use` and `pub type` names for another workspace package's item that the re-exporting
/// package's own API does not need, or that leave callers two paths to one item.
pub fn check(program: &Program, options: &ShimReexportOptions) -> Vec<Diagnostic> {
    let facades: HashSet<String> = options
        .facades
        .iter()
        .map(|name| name.replace('-', "_"))
        .collect();
    let named = named_by_signatures(program);
    let mut diagnostics = Vec::new();
    for reexport in &program.reexports {
        let (Some(alias), Some(target)) = (&reexport.alias, reexport.target) else {
            continue;
        };
        let Some(package) = program.tree.package_of(reexport.owner) else {
            continue;
        };
        if program
            .tree
            .node(package)
            .is_some_and(|node| facades.contains(&node.name))
            || program.tree.is_test(reexport.owner)
            || program.item(target).is_none_or(Item::is_test)
        {
            continue;
        }
        let unused = !named.contains(&(package, target));
        let paths = import_paths(program, target, package);
        let two_paths = paths.contains_key(&package) && paths.len() > 1;
        if unused || two_paths {
            let shim = Shim {
                reexport,
                alias: key_path(alias),
                target,
                package,
            };
            diagnostics.extend(shim.diagnostic(program, unused, two_paths.then_some(&paths)));
        }
    }
    diagnostics
}

struct Shim<'a> {
    reexport: &'a Reexport,
    alias: String,
    target: ItemId,
    package: NodeId,
}

impl Shim<'_> {
    fn diagnostic(
        &self,
        program: &Program,
        unused: bool,
        paths: Option<&BTreeMap<NodeId, Site>>,
    ) -> Option<Diagnostic> {
        let tree = &program.tree;
        let here = &tree.node(self.package)?.name;
        let target_path = item_display(program, self.target)?;
        let name = &program.item(self.target)?.name;
        let mut evidence = vec![item_location(program, self.target).map_or_else(
            || format!("the item is `{target_path}`"),
            |at| format!("the item is `{target_path}` at {}", clickable(&at)),
        )];
        let mut reasons = Vec::new();
        if unused {
            evidence.push(format!(
                "no public function of `{here}` that is called from outside `{here}` takes or returns `{name}`"
            ));
            reasons.push(format!("no public signature of `{here}` names it"));
        }
        if let Some(paths) = paths {
            for site in paths.values() {
                evidence.push(format!(
                    "imported as `{}` at {}",
                    site.written,
                    clickable(&site.location)
                ));
            }
            reasons.push("callers import it through more than one path".to_owned());
        }
        Some(Diagnostic {
            edits: Vec::new(),
            lint: Lint::ShimReexport,
            key: self.alias.clone(),
            message: format!(
                "`{}` {} `{target_path}`, but {}",
                self.alias,
                match self.reexport.kind {
                    ReexportKind::TypeAlias => "is an alias of",
                    ReexportKind::Use | ReexportKind::Glob => "re-exports",
                },
                reasons.join(", and ")
            ),
            location: self.location(program),
            evidence,
            fix: format!(
                "delete the re-export `{}` and import `{target_path}` from its own crate where it is used",
                self.alias
            ),
            legit_if: legit(
                Lint::ShimReexport,
                &format!(
                    "`{here}` gathers the API of its dependencies for its users on purpose (list it under `facades` in `[rules.shim-reexport]` to exempt the whole package)"
                ),
            ),
        })
    }

    fn location(&self, program: &Program) -> Option<Location> {
        self.reexport.file.and_then(|file| {
            Some(Location {
                file: program.file(file)?.path.clone(),
                line: self.reexport.line,
                column: self.reexport.column,
                end: None,
            })
        })
    }
}

/// `(package, item)` for each item named by the signature of an exported function of that
/// package which production code outside the package's library calls.
fn named_by_signatures(program: &Program) -> HashSet<(NodeId, ItemId)> {
    let mut called_outside: HashSet<ItemId> = HashSet::new();
    for reference in program.references.iter().filter(|r| !r.test) {
        let Some(owner) = program.item(reference.item).map(|item| item.owner) else {
            continue;
        };
        if reference.unit != TargetKind::Lib
            || program.tree.package_of(reference.from) != program.tree.package_of(owner)
        {
            called_outside.insert(reference.item);
        }
    }
    let mut named = HashSet::new();
    for function in program.layer_fns.iter().filter(|f| f.exported) {
        let Some(&id) = program.item_ids.get(&function.item) else {
            continue;
        };
        if !called_outside.contains(&id) {
            continue;
        }
        let Some(package) = program
            .item(id)
            .and_then(|item| program.tree.package_of(item.owner))
        else {
            continue;
        };
        for key in &function.sig_types {
            if let Some(&named_id) = program.item_ids.get(key) {
                named.insert((package, named_id));
            }
        }
    }
    named
}

struct Site {
    written: String,
    location: Location,
}

/// The first production import of `target` through each package, outside `package` itself.
fn import_paths(program: &Program, target: ItemId, package: NodeId) -> BTreeMap<NodeId, Site> {
    let mut paths: BTreeMap<NodeId, Site> = BTreeMap::new();
    for import in &program.import_paths {
        if import.target != target
            || import.test
            || program.tree.package_of(import.from) == Some(package)
        {
            continue;
        }
        let Some(file) = import.file.and_then(|file| program.file(file)) else {
            continue;
        };
        paths.entry(import.via).or_insert_with(|| Site {
            written: import.written.join("::"),
            location: Location {
                file: file.path.clone(),
                line: import.line,
                column: import.column,
                end: None,
            },
        });
    }
    paths
}
