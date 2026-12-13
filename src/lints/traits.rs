use std::collections::HashMap;

use super::report::item_display;
use super::{Diagnostic, Lint, Location};
use crate::facts::{ItemId, Program};

#[derive(Default)]
struct ImplStats {
    prod_impls: usize,
    test_impls: usize,
    has_blanket: bool,
    has_foreign: bool,
}

pub fn check(program: &Program) -> Vec<Diagnostic> {
    let mut stats: HashMap<ItemId, ImplStats> = HashMap::new();
    for imp in &program.trait_impls {
        let entry = stats.entry(imp.trait_item).or_default();
        if imp.is_blanket {
            entry.has_blanket = true;
        } else if !imp.self_is_local_adt {
            entry.has_foreign = true;
        }
        if imp.test {
            entry.test_impls += 1;
        } else {
            entry.prod_impls += 1;
        }
    }

    let mut diagnostics = Vec::new();
    for info in &program.traits {
        if !info.has_members || info.is_supertrait {
            continue;
        }
        let item = program.item(info.item);
        if item.is_test() {
            continue;
        }
        if info
            .file
            .is_some_and(|f| program.file(f).generated || program.file(f).test)
        {
            continue;
        }
        let is_pub_lib = program
            .tree
            .package_of(item.owner)
            .is_some_and(|pkg| program.publishable_packages.contains(&pkg));
        if info.exported && is_pub_lib {
            continue;
        }

        let trait_stats = stats.get(&info.item).map_or(
            (0, 0, false, false),
            |s| (s.prod_impls, s.test_impls, s.has_blanket, s.has_foreign),
        );
        let (prod_impls, test_impls, has_blanket, has_foreign) = trait_stats;
        if has_blanket || has_foreign {
            continue;
        }
        if prod_impls == 0 || (prod_impls == 1 && test_impls == 0) {
            let name = item_display(program, info.item);
            let location = info.file.map(|f| Location {
                file: program.file(f).path.clone(),
                line: info.line,
                column: info.column,
            });
            let message = if prod_impls == 0 {
                format!("trait `{name}` has no production implementations")
            } else {
                format!("trait `{name}` has only 1 implementation and no test doubles")
            };
            let note = if prod_impls == 0 {
                "remove the unused trait or wire an implementation".to_owned()
            } else {
                "inline the methods onto the concrete type unless polymorphism is needed".to_owned()
            };
            diagnostics.push(Diagnostic {
                lint: Lint::SingleImplTrait,
                key: name,
                message,
                location,
                notes: vec![note],
            });
        }
    }
    diagnostics
}
