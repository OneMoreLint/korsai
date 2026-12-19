//! `unwrap-on-lookup`: an `unwrap` or an `expect` on what a lookup in a collection returns, in
//! any production code, libraries and binaries alike, with the shape of the code that lets the
//! compiler hold the value instead.

use std::collections::{BTreeMap, BTreeSet};

use super::{lookup_fix, path_to, reach_from_public_api, when_it_panics};
use crate::facts::{FileId, ItemId, LookupKind, PanicSite, Program};
use crate::lints::report::{
    Site, is_production_node, item_display, legit, production_callees, summarize_sites,
};
use crate::lints::{Diagnostic, Lint};

/// An `unwrap` or an `expect` of a lookup that this rule reports. Constant input has the fix
/// of `panic-reachable-from-pub`, and a workspace macro writes its sites into its callers.
pub(super) fn is_lookup(site: &PanicSite) -> bool {
    site.lookup.is_some() && !site.const_input && site.macro_body.is_none()
}

pub fn check(program: &Program) -> Vec<Diagnostic> {
    let mut sites: BTreeMap<(ItemId, FileId), Vec<&PanicSite>> = BTreeMap::new();
    for site in program.panic_sites.iter().filter(|site| is_lookup(site)) {
        let Some(file) = program.file(site.file) else {
            continue;
        };
        if let Some(holder) = site.holder
            && !file.generated
            && !file.test
            && is_production_node(program, holder)
        {
            sites.entry((holder, site.file)).or_default().push(site);
        }
    }
    if sites.is_empty() {
        return Vec::new();
    }
    let reached = reach_from_public_api(program, &production_callees(program));
    sites
        .into_iter()
        .filter_map(|((holder, file), mut found)| {
            found.sort_by_key(|site| (site.line, site.column));
            found.dedup_by_key(|site| (site.line, site.column));
            report(
                program,
                file,
                holder,
                path_to(&reached, holder).as_deref(),
                &found,
            )
        })
        .collect()
}

fn report(
    program: &Program,
    file: FileId,
    holder: ItemId,
    path: Option<&[ItemId]>,
    found: &[&PanicSite],
) -> Option<Diagnostic> {
    let name = item_display(program, holder)?;
    let sites = found
        .iter()
        .filter_map(|site| {
            let lookup = site.lookup.as_ref()?;
            Some(Site {
                line: site.line,
                column: site.column,
                end: site.end,
                label: lookup.method.as_str(),
                here: format!("`{}` {}", site.call, when_it_panics(site)),
            })
        })
        .collect();
    let mut summary = summarize_sites(&program.file(file)?.path, sites, "more lookup");
    match path {
        Some([_]) => summary.notes.insert(0, format!("`{name}` is public API")),
        Some(path) => {
            let names = path
                .iter()
                .map(|&id| item_display(program, id))
                .collect::<Option<Vec<String>>>()?;
            summary
                .notes
                .insert(0, format!("call path: {}", names.join(" -> ")));
        }
        None => {}
    }
    let kinds: BTreeSet<LookupKind> = found
        .iter()
        .filter_map(|site| site.lookup.as_ref().map(|lookup| lookup.kind))
        .collect();
    let fixes: Vec<&str> = kinds.into_iter().map(lookup_fix).collect();
    Some(Diagnostic {
        edits: Vec::new(),
        lint: Lint::UnwrapOnLookup,
        key: name.clone(),
        message: format!(
            "`{name}` unwraps what a lookup returns ({}): the item is there only because the code says so",
            summary.labels
        ),
        location: summary.location,
        evidence: summary.notes,
        fix: format!("in `{name}`, {}", fixes.join("; ")),
        legit_if: legit(
            Lint::UnwrapOnLookup,
            "the item is there by a contract of another crate that no type of this code can carry (a framework that registers the key before it calls this code); a check elsewhere in this code is a reason to restructure, not to suppress",
        ),
    })
}
