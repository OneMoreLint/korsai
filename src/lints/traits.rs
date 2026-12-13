use std::collections::HashMap;

use super::report::{counted, item_display, legit};
use super::{Diagnostic, Lint, Location};
use crate::facts::{ItemId, Program};
use crate::settings::{SelfScope, SingleImplTraitOptions};

#[derive(Clone, Copy, Default)]
struct ImplStats {
    prod_impls: usize,
    test_impls: usize,
    has_blanket: bool,
    has_foreign: bool,
}

pub fn check(program: &Program, options: SingleImplTraitOptions) -> Vec<Diagnostic> {
    let mut stats: HashMap<ItemId, ImplStats> = HashMap::new();
    for imp in &program.trait_impls {
        let foreign = match options.self_scope {
            SelfScope::TraitCrate => !imp.self_in_trait_crate,
            SelfScope::Workspace => imp.self_key.is_none(),
        };
        let entry = stats.entry(imp.trait_item).or_default();
        if imp.is_blanket {
            entry.has_blanket = true;
        } else if foreign {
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
        let Some(item) = program.item(info.item) else {
            continue;
        };
        if item.is_test() {
            continue;
        }
        if info
            .file
            .and_then(|f| program.file(f))
            .is_some_and(|file| file.generated || file.test)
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

        let trait_stats = stats.get(&info.item).copied().unwrap_or_default();
        if trait_stats.has_blanket || trait_stats.has_foreign {
            continue;
        }
        let doubles = if options.count_test_impls {
            trait_stats.test_impls
        } else {
            0
        };
        if !matches!((trait_stats.prod_impls, doubles), (0, _) | (1, 0)) {
            continue;
        }
        let Some(name) = item_display(program, info.item) else {
            continue;
        };
        let location = info
            .file
            .and_then(|f| program.file(f))
            .map(|file| Location::at(file.path.clone(), info.line, info.column));
        let (message, evidence, fix, legit_if) = advice(&name, trait_stats);
        diagnostics.push(Diagnostic {
            lint: Lint::SingleImplTrait,
            key: name,
            message,
            location,
            evidence: vec![evidence],
            fix,
            legit_if,
        });
    }
    diagnostics
}

fn advice(name: &str, trait_stats: ImplStats) -> (String, String, String, String) {
    let test_impls = if trait_stats.test_impls == 0 {
        "no test implements it".to_owned()
    } else {
        format!(
            "only tests implement it ({})",
            counted(trait_stats.test_impls, "implementation")
        )
    };
    let (message, evidence, fix, legit_if) = if trait_stats.prod_impls == 0 {
        (
            format!("trait `{name}` has no production implementations"),
            format!("no production type implements `{name}`; {test_impls}"),
            if trait_stats.test_impls == 0 {
                format!("delete `{name}`, or implement it in production code")
            } else {
                format!(
                    "delete `{name}` with its test implementations, or implement it in production code"
                )
            },
            legit(
                Lint::SingleImplTrait,
                "implementations live outside this workspace, such as in a plugin crate that korsai does not check",
            ),
        )
    } else if trait_stats.test_impls == 0 {
        (
            format!("trait `{name}` has only 1 implementation and no test doubles"),
            format!("one production type implements `{name}`, and {test_impls}"),
            format!(
                "use the implementing type directly, move the methods of `{name}` into its inherent `impl`, and delete the trait"
            ),
            legit(
                Lint::SingleImplTrait,
                "a second implementation is planned soon, or the trait marks a boundary that other crates or a test double will fill",
            ),
        )
    } else {
        (
            format!(
                "trait `{name}` has only 1 production implementation; its test doubles do not count (`count_test_impls = false`)"
            ),
            format!("one production type implements `{name}`, and {test_impls}"),
            format!(
                "use the implementing type directly and test it as it is, move the methods of `{name}` into its inherent `impl`, and delete the trait"
            ),
            legit(
                Lint::SingleImplTrait,
                "production code needs the polymorphism, or the test doubles are the point of the trait; then keep it, or set `count_test_impls = true`",
            ),
        )
    };
    (message, evidence, fix, legit_if)
}
