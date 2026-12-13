use std::collections::HashSet;

use super::report::counted;
use super::{Diagnostic, Lint, Location};
use crate::facts::{ItemId, ItemKind, Program};

pub fn check(program: &Program) -> Vec<Diagnostic> {
    let trait_ids: HashSet<ItemId> = program.traits.iter().map(|t| t.item).collect();
    let (prod_refs, test_refs) = count_references(program);

    let mut diagnostics = Vec::new();
    for (index, item) in program.items.iter().enumerate() {
        if item.is_test() {
            continue;
        }
        if !matches!(
            item.kind,
            ItemKind::Function | ItemKind::Type | ItemKind::Constant
        ) {
            continue;
        }
        if item.trait_impl
            || item.is_entry_or_ffi
            || item.from_macro
            || item.dead_code_justified
            || item
                .name
                .rsplit("::")
                .next()
                .is_some_and(|leaf| leaf.starts_with('_'))
        {
            continue;
        }
        let id = ItemId::new(index);
        if trait_ids.contains(&id)
            || item.parent.is_some_and(|parent| trait_ids.contains(&parent))
        {
            continue;
        }
        if item
            .file
            .is_some_and(|f| program.file(f).generated || program.file(f).test)
        {
            continue;
        }
        let pkg_node = program.tree.package_of(item.owner);
        let is_pub_lib = pkg_node.is_some_and(|pkg| program.publishable_packages.contains(&pkg));
        let is_dev_only = pkg_node.is_some_and(|pkg| program.dev_only_packages.contains(&pkg));
        if ((item.exported && is_pub_lib) || is_dev_only) && !item.allow_dead_code {
            continue;
        }
        if prod_refs[index] > 0 {
            continue;
        }

        let name = item_display(program, id);
        let location = item.file.map(|f| Location {
            file: program.file(f).path.clone(),
            line: item.line,
        });
        let test_count = test_refs[index];
        let message = if item.allow_dead_code {
            format!("`{name}` is unused in production and suppressed with `#[allow(dead_code)]`")
        } else if test_count > 0 {
            format!(
                "`{name}` is only referenced from tests ({})",
                counted(test_count, "test reference")
            )
        } else {
            format!("`{name}` is never referenced in production code")
        };
        diagnostics.push(Diagnostic {
            lint: Lint::UnwiredCode,
            key: name,
            message,
            location,
            notes: Vec::new(),
        });
    }

    diagnostics
}

fn count_references(program: &Program) -> (Vec<usize>, Vec<usize>) {
    let count = program.items.len();
    let mut prod_refs = vec![0usize; count];
    let mut test_refs = vec![0usize; count];

    for reference in &program.references {
        let is_prod = !reference.test
            && reference
                .holder
                .is_none_or(|holder| !program.item(holder).is_test());
        if reference.holder == Some(reference.item) {
            continue;
        }
        // Ignore a member referencing its own parent type (e.g. `fn dead(&self)` mentioning `Self`).
        if let Some(holder) = reference.holder
            && is_ancestor(program, holder, reference.item)
        {
            continue;
        }

        let bucket = if is_prod {
            &mut prod_refs
        } else {
            &mut test_refs
        };
        mark_with_parents(program, bucket, reference.item);
    }

    for &id in &program.derive_used {
        mark_with_parents(program, &mut prod_refs, id);
    }

    (prod_refs, test_refs)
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
