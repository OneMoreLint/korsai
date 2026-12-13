#![feature(rustc_private)]

extern crate rustc_abi;
extern crate rustc_ast;
extern crate rustc_attr_ir;
extern crate rustc_driver;
extern crate rustc_hir;
extern crate rustc_interface;
extern crate rustc_middle;
extern crate rustc_session;
extern crate rustc_span;
extern crate rustc_structures;

mod access;
mod blocking;
mod body;
mod clock;
mod errors;
mod extract;
mod files;
mod keys;
mod types;

use std::collections::hash_map::DefaultHasher;
use std::fs;
use std::hash::{Hash, Hasher};
use std::path::{Path, PathBuf};
use std::process::ExitCode;

use rustc_driver::{Callbacks, Compilation};
use rustc_interface::interface::Compiler;
use rustc_middle::ty::TyCtxt;

use korsai::wire::{TargetInfo, WorkspacePlan};

struct DefaultCallbacks;

impl Callbacks for DefaultCallbacks {}

struct ExtractCallbacks {
    plan: WorkspacePlan,
    target: TargetInfo,
    is_test_harness: bool,
}

impl Callbacks for ExtractCallbacks {
    fn after_analysis(&mut self, _compiler: &Compiler, tcx: TyCtxt<'_>) -> Compilation {
        let facts = extract::extract(tcx, &self.plan, &self.target, self.is_test_harness);
        if let Err(error) = write_facts(&self.plan.facts_dir, &self.target, self.is_test_harness, &facts) {
            eprintln!("korsai-driver: {error}");
        }
        Compilation::Continue
    }
}

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().collect();
    let mut rustc_args: Vec<String> = if args.len() > 1 {
        args[1..].to_vec()
    } else {
        args
    };

    if !is_probe(&rustc_args)
        && !has_sysroot_arg(&rustc_args)
        && let Ok(sysroot) = std::env::var("KORSAI_RUNTIME_SYSROOT")
        && !sysroot.is_empty()
    {
        rustc_args.push("--sysroot".to_owned());
        rustc_args.push(sysroot);
    }

    let plan_and_target = load_context(&rustc_args);

    rustc_driver::catch_with_exit_code(|| {
        if let Some((plan, target, is_test_harness)) = plan_and_target {
            let mut callbacks = ExtractCallbacks {
                plan,
                target,
                is_test_harness,
            };
            rustc_driver::compiler_entrypoint(&rustc_args, &mut callbacks);
        } else {
            let mut callbacks = DefaultCallbacks;
            rustc_driver::compiler_entrypoint(&rustc_args, &mut callbacks);
        }
    })
}

fn load_context(args: &[String]) -> Option<(WorkspacePlan, TargetInfo, bool)> {
    // Skip Cargo probe calls (`rustc -vV`, `--print ...`, `--crate-name ___`).
    if is_probe(args) {
        return None;
    }
    let plan_path = std::env::var_os("KORSAI_PLAN")?;
    let bytes = fs::read(&plan_path).ok()?;
    let plan: WorkspacePlan = serde_json::from_slice(&bytes).ok()?;

    let is_test_harness = args.iter().any(|arg| arg == "--test");
    let crate_name = flag_value(args, "--crate-name");
    let source_path = find_source_arg(args)?;
    let canonical_src = fs::canonicalize(&source_path)
        .ok()
        .and_then(|p| p.to_str().map(str::to_owned))?;

    let target = plan
        .targets
        .iter()
        .find(|t| {
            t.src_path == canonical_src
                && crate_name.as_deref().is_none_or(|name| name == t.crate_name)
        })
        .or_else(|| plan.targets.iter().find(|t| t.src_path == canonical_src))?
        .clone();

    Some((plan, target, is_test_harness))
}

fn has_sysroot_arg(args: &[String]) -> bool {
    args.iter()
        .any(|arg| arg == "--sysroot" || arg.starts_with("--sysroot="))
}

fn is_probe(args: &[String]) -> bool {
    if args.iter().any(|arg| {
        matches!(arg.as_str(), "-vV" | "-V" | "--version" | "--help" | "-h")
            || arg == "--print"
            || arg.starts_with("--print=")
    }) {
        return true;
    }
    flag_value(args, "--crate-name").as_deref() == Some("___")
}

fn flag_value(args: &[String], flag: &str) -> Option<String> {
    let mut iter = args.iter();
    while let Some(arg) = iter.next() {
        if arg == flag {
            return iter.next().cloned();
        }
        if let Some(rest) = arg.strip_prefix(flag).and_then(|r| r.strip_prefix('=')) {
            return Some(rest.to_owned());
        }
    }
    None
}

fn find_source_arg(args: &[String]) -> Option<PathBuf> {
    args.iter()
        .skip(1)
        .find(|arg| {
            !arg.starts_with('-')
                && Path::new(arg)
                    .extension()
                    .is_some_and(|ext| ext.eq_ignore_ascii_case("rs"))
        })
        .map(PathBuf::from)
}

fn write_facts(
    facts_dir: &str,
    target: &TargetInfo,
    is_test_harness: bool,
    facts: &korsai::wire::CrateFacts,
) -> Result<(), String> {
    let mut hasher = DefaultHasher::new();
    target.package.hash(&mut hasher);
    target.src_path.hash(&mut hasher);
    target.crate_name.hash(&mut hasher);
    is_test_harness.hash(&mut hasher);
    let hash = hasher.finish();
    let filename = format!("{}-{hash:016x}.json", target.crate_name);
    let path = Path::new(facts_dir).join(filename);
    let tmp = Path::new(facts_dir).join(format!(".{hash:016x}-{}.tmp", std::process::id()));
    let bytes = serde_json::to_vec(facts)
        .map_err(|e| format!("failed to serialize facts: {e}"))?;
    fs::write(&tmp, bytes).map_err(|e| format!("failed to write `{}`: {e}", tmp.display()))?;
    fs::rename(&tmp, &path).map_err(|e| format!("failed to rename facts file: {e}"))?;
    Ok(())
}
