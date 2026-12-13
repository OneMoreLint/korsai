use std::collections::HashMap;

use crate::facts::{GenericParam, InstanceArg, ItemKind, ParamDecl, Program};
use crate::lints::report::{counted, handwritten, item_display, legit};
use crate::lints::{Diagnostic, Lint, Location};

/// Type parameters of workspace functions and types that production code fills with one
/// concrete type only, directly or through other generics. Fillers beside that type
/// (`PhantomData`, marker types, `()` for a parameter of a type) do not count.
pub fn check(program: &Program) -> Vec<Diagnostic> {
    let mut direct: HashMap<GenericParam, usize> = HashMap::new();
    for instantiation in &program.instantiations {
        *direct.entry(instantiation.param).or_default() += 1;
    }
    program
        .generic_params
        .iter()
        .filter_map(|(&param, decl)| report(program, param, decl, &direct))
        .collect()
}

fn report(
    program: &Program,
    param: GenericParam,
    decl: &ParamDecl,
    direct: &HashMap<GenericParam, usize>,
) -> Option<Diagnostic> {
    let owner = program.item(param.owner)?;
    if !matches!(owner.kind, ItemKind::Function | ItemKind::Type)
        || !handwritten(program, owner)
        || program.filled_by_dispatch(param.owner)
        || program.used_outside(param.owner)
    {
        return None;
    }
    let set = program.instance_sets.get(&param).filter(|set| !set.open)?;
    let (only, ignored) = match (set.counted.len(), set.fillers.len()) {
        (1, _) => (set.counted.values().next()?, set.fillers.values().collect()),
        (0, 1) => (set.fillers.values().next()?, Vec::new()),
        _ => return None,
    };
    let name = item_display(program, param.owner)?;
    let file = program.file(decl.file?)?;
    let mut evidence = vec![format!(
        "production code gives `{}` of `{name}` only `{}`: {}",
        decl.name,
        only.text,
        origin(program, only)
    )];
    if !ignored.is_empty() {
        let texts: Vec<String> = ignored
            .iter()
            .map(|arg| format!("`{}`", arg.text))
            .collect();
        evidence.push(format!(
            "these types beside it fill the parameter without a use of their own and do not count: {}",
            texts.join(", ")
        ));
    }
    evidence.push(format!(
        "production code gives the parameter an argument directly in {}",
        counted(direct.get(&param).copied().unwrap_or(0), "place")
    ));
    Some(Diagnostic {
        lint: Lint::SingleInstantiationGeneric,
        key: format!("{name}<{}>", decl.name),
        message: format!(
            "type parameter `{}` of `{name}` takes one type only, `{}`",
            decl.name, only.text
        ),
        location: Some(Location::at(file.path.clone(), decl.line, decl.column)),
        evidence,
        fix: format!(
            "replace `{}` with `{}` in `{name}` and delete the parameter",
            decl.name, only.text
        ),
        legit_if: legit(
            Lint::SingleInstantiationGeneric,
            "the parameter is an extension point that a second type fills soon, or that crates outside this workspace fill",
        ),
    })
}

fn origin(program: &Program, arg: &InstanceArg) -> String {
    if let Some((file, line, column)) = arg.site
        && let Some(file) = program.file(file)
    {
        return format!("at {}:{line}:{column}", file.path);
    }
    let through = arg.via.and_then(|via| {
        let owner = item_display(program, via.owner)?;
        let name = &program.generic_params.get(&via)?.name;
        Some(format!("through `{name}` of `{owner}`"))
    });
    through.unwrap_or_else(|| "through another generic item".to_owned())
}
