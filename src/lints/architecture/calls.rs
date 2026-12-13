use std::collections::BTreeMap;

use crate::facts::{BoolArg, BoolArgVia, ItemId, Program};
use crate::lints::report::{
    HELD_IN_MIND, counted, handwritten, item_display, item_location, legit, listed,
};
use crate::lints::{Diagnostic, Lint};

/// `bool` parameters of workspace functions that production calls fill with a value written in
/// the code, where the function's name does not say what the value means.
pub fn check(program: &Program) -> Vec<Diagnostic> {
    let mut by_param: BTreeMap<(ItemId, u32), Vec<&BoolArg>> = BTreeMap::new();
    for arg in &program.bool_args {
        if program.file(arg.file).generated {
            continue;
        }
        by_param
            .entry((arg.callee, arg.param_index))
            .or_default()
            .push(arg);
    }
    by_param
        .into_values()
        .filter_map(|args| report(program, args))
        .collect()
}

fn report(program: &Program, mut args: Vec<&BoolArg>) -> Option<Diagnostic> {
    let first = args.first()?;
    let callee = first.callee;
    if !handwritten(program, program.item(callee)) {
        return None;
    }
    let location = item_location(program, callee)?;
    let name = item_display(program, callee);
    let param = first.param_name.clone();
    args.sort_by(|a, b| {
        let at = |arg: &BoolArg| (program.file(arg.file).path.as_str(), arg.line, arg.column);
        at(a).cmp(&at(b))
    });
    let mut codes: Vec<String> = args.iter().map(|arg| format!("`{}`", arg.code)).collect();
    codes.sort();
    codes.dedup();
    let mut evidence: Vec<String> = args
        .iter()
        .take(HELD_IN_MIND)
        .map(|arg| {
            let what = match arg.via {
                BoolArgVia::Literal => "",
                BoolArgVia::Local => ", a local bound to a literal",
                BoolArgVia::Const => ", a constant set to a literal",
            };
            format!(
                "{}:{}:{}: passes `{}`{what}",
                program.file(arg.file).path,
                arg.line,
                arg.column,
                arg.code
            )
        })
        .collect();
    if args.len() > HELD_IN_MIND {
        evidence.push(format!(
            "and {}",
            counted(args.len() - HELD_IN_MIND, "more call")
        ));
    }
    Some(Diagnostic {
        lint: Lint::BoolLiteralArgument,
        key: format!("{name}({param})"),
        message: format!(
            "calls of `{name}` pass {} for the `bool` parameter `{param}`, which the call does not name",
            listed(&codes)
        ),
        location: Some(location),
        evidence,
        fix: format!(
            "replace `{param}: bool` of `{name}` with an enum whose variants name both cases, or split `{name}` into two functions named after them"
        ),
        legit_if: legit(
            Lint::BoolLiteralArgument,
            &format!("the code around every call already says what `{param}` means"),
        ),
    })
}
