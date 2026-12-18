//! `pass-through-layer`: a type or module whose public functions mostly forward, unchanged, to
//! one other type, trait or module.
//!
//! `forwarding-wrapper`: a one-field tuple struct whose methods forward to its field, built
//! without a check. A type it reports is left out of `pass-through-layer`.

use std::collections::{BTreeMap, BTreeSet, HashMap};

use crate::facts::{Callee, Forwarder, ItemFlags, ItemId, ItemKind, Program, Visibility};
use crate::lints::report::{counted, key_path, legit, listed, module_location};
use crate::lints::{Diagnostic, Lint, Location};
use crate::wire::{
    CanonicalKey, ConversionTrait, LayerFnFlags, RawConversion, RawLayerFn, RawLayerType, WireLayer,
};

/// Fewer public functions than this make an adapter, not a layer.
const MIN_FUNCTIONS: usize = 3;
/// Share of the public functions, in percent, that forward to the same layer.
const FORWARDING_PERCENT: usize = 70;

#[allow(clippy::too_many_lines)]
pub fn check(program: &Program, selected: &BTreeSet<Lint>) -> Vec<Diagnostic> {
    let generated: BTreeSet<&str> = program
        .files
        .iter()
        .filter(|file| file.generated)
        .map(|file| file.path.as_str())
        .collect();
    let in_generated =
        |file: &Option<String>| file.as_deref().is_some_and(|file| generated.contains(file));
    let wrapper_diagnostics = forwarding_wrappers(program, &in_generated);
    if !selected.contains(&Lint::PassThroughLayer) {
        return wrapper_diagnostics;
    }
    let mut layers: BTreeMap<&WireLayer, Vec<&RawLayerFn>> = BTreeMap::new();
    for function in &program.layer_fns {
        if function.flags.contains(LayerFnFlags::VISIBLE)
            && !function.flags.contains(LayerFnFlags::CONSTRUCTOR)
            && !in_generated(&function.file)
        {
            layers.entry(&function.layer).or_default().push(function);
        }
    }
    let wrappers: BTreeSet<String> = wrapper_diagnostics
        .iter()
        .map(|diagnostic| diagnostic.key.clone())
        .collect();
    let mut diagnostics = if selected.contains(&Lint::ForwardingWrapper) {
        wrapper_diagnostics
    } else {
        Vec::new()
    };
    for (&layer, functions) in &layers {
        if functions.len() < MIN_FUNCTIONS {
            continue;
        }
        if let WireLayer::Type(key) = layer
            && wrappers.contains(&key_path(key))
        {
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
                Some(format!("`{}` → `{}`", function.item.name, callee.name))
            })
            .collect();
        diagnostics.push(Diagnostic {
            edits: Vec::new(),
            lint: Lint::PassThroughLayer,
            key: name.clone(),
            message: format!("`{name}` is a pass-through layer over `{target_name}`"),
            location: location(program, layer, functions),
            fix: format!(
                "have callers use `{target_name}` directly and delete the forwarding functions of `{name}`, or give `{name}` real work such as validation, caching or error mapping"
            ),
            legit_if: legit(
                Lint::PassThroughLayer,
                &format!(
                    "`{name}` is a boundary callers must go through, such as the stable API over an internal `{target_name}`"
                ),
            ),
            evidence: vec![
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

/// One-field tuple structs whose visible methods forward to the field or do no work of their
/// own (`LayerFnFlags::OWN_WORK`), with at
/// least one forwarder; that some construction builds without a check; and that no function
/// of theirs checks its input.
fn forwarding_wrappers(
    program: &Program,
    in_generated: &impl Fn(&Option<String>) -> bool,
) -> Vec<Diagnostic> {
    let mut functions: BTreeMap<&CanonicalKey, Vec<&RawLayerFn>> = BTreeMap::new();
    for function in &program.layer_fns {
        if let WireLayer::Type(key) = &function.layer {
            functions.entry(key).or_default().push(function);
        }
    }
    let mut conversions_by_target: HashMap<&CanonicalKey, Vec<&RawConversion>> = HashMap::new();
    for conversion in &program.conversions {
        conversions_by_target
            .entry(&conversion.target)
            .or_default()
            .push(conversion);
    }
    let methods = Methods::new(program);
    let mut diagnostics = Vec::new();
    for (&key, functions) in &functions {
        let Some(own) = program.layer_types.get(key) else {
            continue;
        };
        if !own.newtype || in_generated(&own.file) {
            continue;
        }
        let Some(field) = program
            .item_ids
            .get(key)
            .and_then(|&parent| single_field(program, parent))
        else {
            continue;
        };
        let conversions = conversions_by_target
            .get(key)
            .map_or(&[][..], Vec::as_slice);
        let checked = functions
            .iter()
            .any(|function| function.flags.contains(LayerFnFlags::VALIDATES))
            || conversions
                .iter()
                .any(|conversion| conversion.validates || conversion.via != ConversionTrait::From);
        if checked {
            continue;
        }
        let Some(forwarded) = methods.forwarded(program, functions, field) else {
            continue;
        };
        let mut built: Vec<String> = functions
            .iter()
            .filter(|function| {
                function
                    .flags
                    .contains(LayerFnFlags::VISIBLE | LayerFnFlags::CONSTRUCTOR)
            })
            .map(|function| format!("`{}`", function.item.name))
            .collect();
        if conversions
            .iter()
            .any(|conversion| conversion.via == ConversionTrait::From)
        {
            built.push("`From`".to_owned());
        }
        if program
            .item(field)
            .is_some_and(|field| field.visibility != Visibility::Private)
        {
            built.push("the visible field".to_owned());
        }
        if built.is_empty() {
            continue;
        }
        diagnostics.push(wrapper_diagnostic(own, &forwarded, &built));
    }
    diagnostics
}

/// What `forwarding-wrapper` reads about methods.
struct Methods<'a> {
    forwarders: HashMap<ItemId, &'a Forwarder>,
}

impl<'a> Methods<'a> {
    fn new(program: &'a Program) -> Methods<'a> {
        Methods {
            forwarders: program
                .forwarders
                .iter()
                .map(|forwarder| (forwarder.item, forwarder))
                .collect(),
        }
    }

    /// The visible methods that forward to `field`, written as `name → callee`; `None` when
    /// there is none, or when another visible method does work of its own.
    fn forwarded(
        &self,
        program: &Program,
        functions: &[&RawLayerFn],
        field: ItemId,
    ) -> Option<Vec<String>> {
        let mut pairs = Vec::new();
        for function in functions {
            if !function.flags.contains(LayerFnFlags::VISIBLE)
                || function.flags.contains(LayerFnFlags::CONSTRUCTOR)
            {
                continue;
            }
            let item = *program.item_ids.get(&function.item)?;
            match self.forwarders.get(&item) {
                Some(forwarder)
                    if forwarder.fields.first() == Some(&field)
                        && program
                            .item(item)
                            .is_some_and(|item| !item.flags.contains(ItemFlags::FROM_MACRO)) =>
                {
                    let callee = match &forwarder.target {
                        Callee::Workspace(target) => program.item(*target)?.name.clone(),
                        Callee::External(path) => path.clone(),
                    };
                    pairs.push(format!("`{}` → `{callee}`", function.item.name));
                }
                _ if function.flags.contains(LayerFnFlags::OWN_WORK) => {
                    return None;
                }
                _ => {}
            }
        }
        (!pairs.is_empty()).then_some(pairs)
    }
}

/// The sole field of a one-field type, or `None` when it has zero or multiple fields.
fn single_field(program: &Program, parent: ItemId) -> Option<ItemId> {
    let mut fields = program.children(parent).iter().copied().filter(|&child| {
        program
            .item(child)
            .is_some_and(|item| item.kind == ItemKind::Field)
    });
    let only = fields.next()?;
    fields.next().is_none().then_some(only)
}

fn wrapper_diagnostic(own: &RawLayerType, forwarded: &[String], built: &[String]) -> Diagnostic {
    let name = key_path(&own.key);
    Diagnostic {
        edits: Vec::new(),
        lint: Lint::ForwardingWrapper,
        key: name.clone(),
        message: format!("`{name}` only forwards to its field and holds no invariant"),
        location: own
            .file
            .clone()
            .map(|file| Location::at(file, own.line, own.column)),
        fix: format!(
            "delete `{name}` and use the type of its field directly, or make `{name}` hold an invariant: a private field and a constructor that rejects bad input"
        ),
        legit_if: legit(
            Lint::ForwardingWrapper,
            &format!(
                "`{name}` keeps apart values that mean different things, such as a unit or an id, or exists to implement a trait of another crate for its field"
            ),
        ),
        evidence: vec![
            format!("forwards {}", listed(forwarded)),
            format!("built without a check by {}", listed(built)),
            "no function of it branches on or rejects its input".to_owned(),
        ],
    }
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
            own.file
                .clone()
                .map(|file| Location::at(file, own.line, own.column))
        }),
        WireLayer::Module { .. } => program
            .layer_modules
            .get(layer)
            .and_then(|&module| module_location(program, module)),
        WireLayer::Trait(_) => None,
    };
    defined.or_else(|| {
        functions.iter().find_map(|function| {
            function
                .file
                .clone()
                .map(|file| Location::at(file, function.line, function.column))
        })
    })
}

fn display(layer: &WireLayer) -> String {
    match layer {
        WireLayer::Type(key) | WireLayer::Trait(key) => key_path(key),
        WireLayer::Module { package, path } if path.is_empty() => package.clone(),
        WireLayer::Module { package, path } => format!("{package}::{}", path.join("::")),
    }
}
