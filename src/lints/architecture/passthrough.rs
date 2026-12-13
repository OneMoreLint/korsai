//! `pass-through-layer`: a type or module whose public functions mostly forward, unchanged, to
//! one other type, trait or module.

use std::collections::{BTreeMap, BTreeSet};

use crate::lints::report::{counted, listed, module_location};
use crate::lints::{Diagnostic, Lint, Location};
use crate::facts::Program;
use crate::wire::{CanonicalKey, RawLayerFn, WireLayer};

/// Fewer public functions than this make an adapter, not a layer.
const MIN_FUNCTIONS: usize = 3;
/// Share of the public functions, in percent, that forward to the same layer.
const FORWARDING_PERCENT: usize = 70;

pub fn check(program: &Program) -> Vec<Diagnostic> {
    let generated: BTreeSet<&str> = program
        .files
        .iter()
        .filter(|file| file.generated)
        .map(|file| file.path.as_str())
        .collect();
    let mut layers: BTreeMap<&WireLayer, Vec<&RawLayerFn>> = BTreeMap::new();
    for function in &program.layer_fns {
        let in_generated = function
            .file
            .as_deref()
            .is_some_and(|file| generated.contains(file));
        if function.visible && !function.constructor && !in_generated {
            layers.entry(&function.layer).or_default().push(function);
        }
    }
    let mut diagnostics = Vec::new();
    for (&layer, functions) in &layers {
        if functions.len() < MIN_FUNCTIONS {
            continue;
        }
        let mut by_target: BTreeMap<&WireLayer, Vec<&RawLayerFn>> = BTreeMap::new();
        for &function in functions {
            if let Some((_, target)) = &function.target {
                by_target.entry(target).or_default().push(function);
            }
        }
        let Some((&target, forwarders)) = by_target
            .iter()
            .max_by(|(a, x), (b, y)| x.len().cmp(&y.len()).then_with(|| b.cmp(a)))
        else {
            continue;
        };
        if forwarders.len() * 100 < functions.len() * FORWARDING_PERCENT {
            continue;
        }
        if let WireLayer::Type(key) = layer
            && let Some(own) = program.layer_types.get(key)
        {
            let api = layers.get(target).map_or(0, Vec::len);
            let forwarded: BTreeSet<&CanonicalKey> = forwarders
                .iter()
                .filter_map(|function| function.target.as_ref().map(|(callee, _)| callee))
                .collect();
            // `Deref` adapters, and newtypes that expose a subset of a larger API on purpose.
            if own.deref
                || (own.newtype && matches!(target, WireLayer::Type(_)) && api > forwarded.len())
            {
                continue;
            }
        }
        if is_facade(program, forwarders) {
            continue;
        }
        let name = display(layer);
        let target_name = display(target);
        let pairs: Vec<String> = forwarders
            .iter()
            .filter_map(|function| {
                let (callee, _) = function.target.as_ref()?;
                Some(format!("`{}` → `{}`", leaf(&function.item), leaf(callee)))
            })
            .collect();
        diagnostics.push(Diagnostic {
            lint: Lint::PassThroughLayer,
            key: name.clone(),
            message: format!("`{name}` is a pass-through layer over `{target_name}`"),
            location: location(program, layer, functions),
            notes: vec![
                format!(
                    "{} of its {} only forward to `{target_name}`, passing their arguments unchanged",
                    forwarders.len(),
                    counted(functions.len(), "public function")
                ),
                format!("forwards {}", listed(&pairs)),
            ],
        });
    }
    diagnostics
}

/// A publishable library's public API over functions it keeps internal: the layer is what
/// hides them.
fn is_facade(program: &Program, forwarders: &[&RawLayerFn]) -> bool {
    let public = &program.public_layer_fns;
    forwarders.iter().all(|function| {
        public.contains(&function.item)
            && function.target.as_ref().is_some_and(|(callee, layer)| {
                // Targets outside `layer_fns` (trait methods) count as public.
                !matches!(layer, WireLayer::Trait(_)) && !public.contains(callee)
            })
    })
}

fn location(program: &Program, layer: &WireLayer, functions: &[&RawLayerFn]) -> Option<Location> {
    let defined = match layer {
        WireLayer::Type(key) => program.layer_types.get(key).and_then(|own| {
            own.file.clone().map(|file| Location {
                file,
                line: own.line,
                column: own.column,
            })
        }),
        WireLayer::Module { .. } => program
            .layer_modules
            .get(layer)
            .and_then(|&module| module_location(program, module)),
        WireLayer::Trait(_) => None,
    };
    defined.or_else(|| {
        functions.iter().find_map(|function| {
            function.file.clone().map(|file| Location {
                file,
                line: function.line,
                column: function.column,
            })
        })
    })
}

fn leaf(key: &CanonicalKey) -> &str {
    &key.name
}

fn display(layer: &WireLayer) -> String {
    let (package, module, name) = match layer {
        WireLayer::Type(key) | WireLayer::Trait(key) => {
            (&key.package, &key.module, Some(&key.name))
        }
        WireLayer::Module { package, path } => (package, path, None),
    };
    std::iter::once(package.as_str())
        .chain(module.iter().map(String::as_str))
        .chain(name.map(String::as_str))
        .collect::<Vec<_>>()
        .join("::")
}
