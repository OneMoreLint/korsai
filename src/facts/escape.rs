use std::collections::HashMap;

use super::program::{ItemId, ItemKind, Program, Wrapper};
use super::walk::Unresolved;

pub fn mark(program: &mut Program, unresolved: &[Unresolved]) {
    let mut by_name: HashMap<&str, Vec<&Unresolved>> = HashMap::new();
    for site in unresolved {
        by_name.entry(site.member.as_str()).or_default().push(site);
    }
    let handed_out = field_wrappers(program);
    for index in 0..program.items.len() {
        let field = ItemId::new(index);
        let item = program.item(field);
        let Some(facts) = item.field else {
            continue;
        };
        if item.kind != ItemKind::Field || facts.holds_nothing() {
            continue;
        }
        let Some(owner_type) = item
            .parent
            .filter(|&parent| program.item(parent).kind == ItemKind::Type)
        else {
            continue;
        };
        let owner = item.owner;
        let named = by_name.get(bare(&item.name)).is_some_and(|sites| {
            sites.iter().any(|site| {
                !site.is_call
                    && site.holder_type != Some(owner_type)
                    && program.tree.is_within(site.from, owner)
            })
        });
        let wrapped = handed_out.get(&field).is_some_and(|names| {
            names.iter().any(|name| {
                by_name.get(name.as_str()).is_some_and(|sites| {
                    sites.iter().any(|site| site.holder_type != Some(owner_type))
                })
            })
        });
        if (named || wrapped)
            && let Some(facts) = program.items.get_mut(index).and_then(|item| item.field.as_mut())
        {
            facts.may_escape = true;
        }
    }
}

fn bare(name: &str) -> &str {
    name.rsplit("::").next().unwrap_or(name)
}

fn field_wrappers(program: &Program) -> HashMap<ItemId, Vec<String>> {
    let mut found: HashMap<ItemId, Vec<String>> = HashMap::new();
    for &wrapper in program.wrappers.keys() {
        let name = bare(&program.item(wrapper).name);
        if name.is_empty() {
            continue;
        }
        let mut at = wrapper;
        for _ in 0..256 {
            match program.wrappers.get(&at) {
                Some(Wrapper::Forwarder { target, fields }) => {
                    for &field in fields {
                        found.entry(field).or_default().push(name.to_owned());
                    }
                    at = *target;
                }
                Some(Wrapper::Accessor { lent, copied, .. }) => {
                    for &field in lent.iter().chain(copied) {
                        found.entry(field).or_default().push(name.to_owned());
                    }
                    break;
                }
                None => break,
            }
        }
    }
    found
}
