use std::collections::{HashSet, hash_map::DefaultHasher};
use std::fs;
use std::hash::{Hash, Hasher};
use std::path::{Path, PathBuf};
use std::process::Command;

use serde::Deserialize;

use crate::config::Configuration;
use crate::diagnostic::Error;
use crate::wire::{CrateFacts, PackageInfo, Role, TargetInfo, WorkspacePlan};

const SYSROOT: &str = env!("ONEMORELINT_SYSROOT");

#[derive(Deserialize)]
struct Metadata {
    workspace_root: String,
    workspace_members: Vec<String>,
    packages: Vec<MetaPackage>,
}

#[derive(Deserialize)]
struct MetaPackage {
    id: String,
    name: String,
    manifest_path: String,
    #[serde(default)]
    publish: Option<Vec<String>>,
    targets: Vec<MetaTarget>,
}

#[derive(Deserialize)]
struct MetaTarget {
    name: String,
    kind: Vec<String>,
    src_path: String,
}

pub fn load(configuration: &Configuration) -> Result<(Vec<CrateFacts>, HashSet<String>), Error> {
    let root = canonical(&configuration.root)?;
    let cargo_bin = tool_path("cargo");
    let rustc_bin = tool_path("rustc");
    let driver_bin = find_driver()?;

    let metadata = query_metadata(&cargo_bin, &rustc_bin, &root)?;
    let workspace_root = canonical(Path::new(&metadata.workspace_root))?;

    let mut packages = Vec::new();
    let mut publishable_packages = HashSet::new();
    let mut cargo_pkg_names = Vec::new();
    let mut targets = Vec::new();
    for pkg in &metadata.packages {
        if !metadata.workspace_members.contains(&pkg.id) {
            continue;
        }
        cargo_pkg_names.push(pkg.name.clone());
        let manifest_path = Path::new(&pkg.manifest_path);
        let manifest_dir = manifest_path
            .parent()
            .map(canonical)
            .transpose()?
            .unwrap_or_else(|| workspace_root.clone());

        let mut own: Vec<(u8, &MetaTarget)> = pkg
            .targets
            .iter()
            .map(|target| (target_rank(&target.kind), target))
            .collect();
        own.sort_by(|(ra, a), (rb, b)| ra.cmp(rb).then_with(|| a.src_path.cmp(&b.src_path)));

        let lib_target = own.iter().find(|(_, target)| is_lib(&target.kind));
        let lib_crate = lib_target.map(|(_, target)| target.name.replace('-', "_"));
        let package_name = lib_crate
            .clone()
            .unwrap_or_else(|| pkg.name.replace('-', "_"));
        let publishable_lib =
            lib_crate.is_some() && !matches!(&pkg.publish, Some(list) if list.is_empty());
        if publishable_lib {
            publishable_packages.insert(package_name.clone());
        }

        packages.push(PackageInfo {
            package: package_name.clone(),
            manifest_dir: path_string(&manifest_dir)?,
            lib_crate,
            publishable_lib,
        });

        for (rank, target) in own {
            let src_path = canonical(Path::new(&target.src_path))?;
            targets.push(TargetInfo {
                src_path: path_string(&src_path)?,
                package: package_name.clone(),
                crate_name: target.name.replace('-', "_"),
                role: target_role(&target.kind),
                rank,
            });
        }
    }

    let target_dir = workspace_root.join("target").join("onemorelint");
    let config_hash = fingerprint(configuration);
    let facts_dir = target_dir.join("facts").join(format!("{config_hash:016x}"));
    fs::create_dir_all(&facts_dir)
        .map_err(|e| format!("failed to create facts dir `{}`: {e}", facts_dir.display()))?;

    invalidate_if_driver_changed(
        &cargo_bin,
        &rustc_bin,
        &driver_bin,
        &workspace_root,
        &target_dir,
        &facts_dir,
        &cargo_pkg_names,
    );

    let plan = WorkspacePlan {
        workspace_root: path_string(&workspace_root)?,
        facts_dir: path_string(&facts_dir)?,
        packages,
        targets,
    };
    let plan_path = facts_dir.join("plan.json");
    let plan_bytes = serde_json::to_vec(&plan)
        .map_err(|e| format!("failed to serialize workspace plan: {e}"))?;
    fs::write(&plan_path, plan_bytes)
        .map_err(|e| format!("failed to write workspace plan: {e}"))?;

    let check_err = run_cargo_check(
        &cargo_bin,
        &rustc_bin,
        &driver_bin,
        &workspace_root,
        &target_dir,
        &plan_path,
        configuration,
    )
    .err();

    let crates = read_facts(&facts_dir, &plan)?;
    if let Some(err) = check_err
        && (crates.is_empty() || missing_primary_targets(&plan, &workspace_root, &crates))
    {
        return Err(Error::new(err));
    }
    Ok((crates, publishable_packages))
}

fn missing_primary_targets(
    plan: &WorkspacePlan,
    workspace_root: &Path,
    crates: &[CrateFacts],
) -> bool {
    plan.targets.iter().filter(|t| t.rank <= 1).any(|t| {
        let rel = Path::new(&t.src_path)
            .strip_prefix(workspace_root)
            .map_or_else(
                |_| t.src_path.clone(),
                |p| p.to_string_lossy().replace('\\', "/"),
            );
        !crates
            .iter()
            .any(|c| c.package == t.package && c.target_src == rel && !c.is_test_harness)
    })
}

fn invalidate_if_driver_changed(
    cargo_bin: &Path,
    rustc_bin: &Path,
    driver_bin: &Path,
    workspace_root: &Path,
    target_dir: &Path,
    facts_dir: &Path,
    cargo_pkg_names: &[String],
) {
    let stamp = driver_stamp(driver_bin);
    let stamp_path = facts_dir.join(".driver-stamp");
    if fs::read_to_string(&stamp_path).ok().as_deref() == Some(stamp.as_str()) {
        return;
    }
    // Remove stale fact JSON files and clean only workspace member packages so
    // external crates.io dependencies stay cached in `target/onemorelint`.
    if let Ok(entries) = fs::read_dir(facts_dir) {
        for entry in entries.flatten() {
            let path = entry.path();
            if path.extension().and_then(|e| e.to_str()) == Some("json")
                && let Err(err) = fs::remove_file(&path)
            {
                eprintln!("onemorelint: failed to remove stale facts `{}`: {err}", path.display());
            }
        }
    }
    if !cargo_pkg_names.is_empty() && target_dir.exists() {
        let cachedir_tag = target_dir.join("CACHEDIR.TAG");
        if !cachedir_tag.exists()
            && let Err(err) = fs::write(
                &cachedir_tag,
                "Signature: 8a477f597d28d172789f06886806bc55\n",
            )
        {
            eprintln!("onemorelint: failed to write CACHEDIR.TAG: {err}");
        }
        let mut cmd = Command::new(cargo_bin);
        cmd.current_dir(workspace_root)
            .arg("clean")
            .arg("--target-dir")
            .arg(target_dir)
            .env("RUSTC", rustc_bin)
            .env("RUSTC_WRAPPER", "")
            .env("RUSTC_WORKSPACE_WRAPPER", "");
        for pkg_name in cargo_pkg_names {
            cmd.arg("-p").arg(pkg_name);
        }
        if let Err(err) = cmd.output() {
            eprintln!("onemorelint: failed to clean workspace cache: {err}");
        }
    }
    if let Err(err) = fs::write(&stamp_path, stamp) {
        eprintln!("onemorelint: failed to write driver stamp: {err}");
    }
}

fn driver_stamp(driver_bin: &Path) -> String {
    let Ok(meta) = fs::metadata(driver_bin) else {
        return env!("CARGO_PKG_VERSION").to_owned();
    };
    let len = meta.len();
    let mtime = meta
        .modified()
        .ok()
        .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
        .map_or(0, |d| d.as_nanos());
    format!("{}-{len}-{mtime}", env!("CARGO_PKG_VERSION"))
}

fn query_metadata(cargo_bin: &Path, rustc_bin: &Path, root: &Path) -> Result<Metadata, String> {
    let mut cmd = Command::new(cargo_bin);
    cmd.args(["metadata", "--format-version=1", "--no-deps"])
        .env("RUSTC", rustc_bin)
        .env("RUSTC_WRAPPER", "")
        .env("RUSTC_WORKSPACE_WRAPPER", "");
    if root.is_file() {
        cmd.arg("--manifest-path").arg(root);
    } else {
        cmd.current_dir(root);
    }
    let output = cmd
        .output()
        .map_err(|e| format!("failed to execute cargo metadata: {e}"))?;
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        return Err(format!("cargo metadata failed:\n{}", stderr.trim()));
    }
    serde_json::from_slice(&output.stdout)
        .map_err(|e| format!("failed to parse cargo metadata: {e}"))
}

fn run_cargo_check(
    cargo_bin: &Path,
    rustc_bin: &Path,
    driver_bin: &Path,
    workspace_root: &Path,
    target_dir: &Path,
    plan_path: &Path,
    configuration: &Configuration,
) -> Result<(), String> {
    let mut cmd = Command::new(cargo_bin);
    cmd.current_dir(workspace_root)
        .args(["check", "--workspace", "--all-targets", "--keep-going"])
        .arg("--target-dir")
        .arg(target_dir);

    if let Some(target) = &configuration.target {
        cmd.arg("--target").arg(target);
    }
    if configuration.all_features {
        cmd.arg("--all-features");
    } else {
        if configuration.no_default_features {
            cmd.arg("--no-default-features");
        }
        if !configuration.features.is_empty() {
            cmd.arg("--features").arg(configuration.features.join(","));
        }
    }

    cmd.env("RUSTC", rustc_bin)
        .env("RUSTC_WRAPPER", "")
        .env("RUSTC_WORKSPACE_WRAPPER", driver_bin)
        .env("ONEMORELINT_PLAN", plan_path)
        .env("CARGO_TERM_COLOR", "never");

    apply_library_path(&mut cmd);

    let output = cmd
        .output()
        .map_err(|e| format!("failed to execute cargo check: {e}"))?;
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        return Err(format!("cargo check failed:\n{}", stderr.trim()));
    }
    Ok(())
}

fn read_facts(facts_dir: &Path, plan: &WorkspacePlan) -> Result<Vec<CrateFacts>, String> {
    let mut valid_targets: Vec<(&str, String)> = Vec::new();
    let ws_root = Path::new(&plan.workspace_root);
    for target in &plan.targets {
        let rel = Path::new(&target.src_path)
            .strip_prefix(ws_root)
            .map_or_else(
                |_| target.src_path.clone(),
                |p| p.to_string_lossy().replace('\\', "/"),
            );
        valid_targets.push((target.package.as_str(), rel));
    }

    let entries = fs::read_dir(facts_dir)
        .map_err(|e| format!("failed to read facts dir `{}`: {e}", facts_dir.display()))?;
    let mut crates = Vec::new();
    for entry in entries {
        let entry = entry.map_err(|e| format!("failed to read facts dir entry: {e}"))?;
        let path = entry.path();
        if path.file_name().and_then(|n| n.to_str()) == Some("plan.json")
            || path.extension().and_then(|e| e.to_str()) != Some("json")
        {
            continue;
        }
        let bytes = fs::read(&path)
            .map_err(|e| format!("failed to read facts file `{}`: {e}", path.display()))?;
        let facts: CrateFacts = serde_json::from_slice(&bytes)
            .map_err(|e| format!("failed to parse facts file `{}`: {e}", path.display()))?;
        if valid_targets
            .iter()
            .any(|(pkg, src)| *pkg == facts.package && *src == facts.target_src)
        {
            crates.push(facts);
        }
    }
    if crates.is_empty() && !plan.targets.is_empty() {
        return Err(
            "onemorelint-driver produced no crate facts; try removing target/onemorelint and re-running"
                .to_owned(),
        );
    }
    Ok(crates)
}

fn find_driver() -> Result<PathBuf, String> {
    if let Ok(explicit) = std::env::var("ONEMORELINT_DRIVER")
        && !explicit.is_empty()
    {
        return Ok(PathBuf::from(explicit));
    }
    let name = if cfg!(windows) {
        "onemorelint-driver.exe"
    } else {
        "onemorelint-driver"
    };
    if let Ok(exe) = std::env::current_exe() {
        for dir in exe.ancestors().skip(1).take(6) {
            let candidate = dir.join(name);
            if candidate.is_file() {
                return Ok(candidate);
            }
        }
    }
    Err(format!(
        "could not locate `{name}` next to the `onemorelint` executable (set ONEMORELINT_DRIVER to override)"
    ))
}

fn tool_path(name: &str) -> PathBuf {
    let file = if cfg!(windows) {
        format!("{name}.exe")
    } else {
        name.to_owned()
    };
    Path::new(SYSROOT).join("bin").join(file)
}

fn apply_library_path(cmd: &mut Command) {
    let sysroot_lib = Path::new(SYSROOT).join("lib");
    let var = if cfg!(target_os = "macos") {
        "DYLD_LIBRARY_PATH"
    } else if cfg!(windows) {
        "PATH"
    } else {
        "LD_LIBRARY_PATH"
    };
    let mut paths = vec![sysroot_lib];
    if let Some(existing) = std::env::var_os(var) {
        paths.extend(std::env::split_paths(&existing));
    }
    if let Ok(joined) = std::env::join_paths(paths) {
        cmd.env(var, joined);
    }
}

fn canonical(path: &Path) -> Result<PathBuf, String> {
    fs::canonicalize(path).map_err(|e| format!("`{}`: {e}", path.display()))
}

fn path_string(path: &Path) -> Result<String, String> {
    path.to_str()
        .map(str::to_owned)
        .ok_or_else(|| format!("`{}` is not valid UTF-8", path.display()))
}

fn fingerprint(configuration: &Configuration) -> u64 {
    let mut hasher = DefaultHasher::new();
    configuration.target.hash(&mut hasher);
    configuration.all_features.hash(&mut hasher);
    configuration.no_default_features.hash(&mut hasher);
    configuration.features.hash(&mut hasher);
    hasher.finish()
}

fn is_lib(kinds: &[String]) -> bool {
    kinds.iter().any(|kind| {
        matches!(
            kind.as_str(),
            "lib" | "rlib" | "dylib" | "cdylib" | "staticlib" | "proc-macro"
        )
    })
}

fn target_role(kinds: &[String]) -> Role {
    if kinds.iter().any(|k| k == "test") {
        Role::Test
    } else if kinds.iter().any(|k| k == "bench") {
        Role::Bench
    } else {
        Role::Normal
    }
}

fn target_rank(kinds: &[String]) -> u8 {
    if is_lib(kinds) {
        0
    } else if kinds.iter().any(|k| k == "bin") {
        1
    } else if kinds.iter().any(|k| k == "custom-build") {
        2
    } else if kinds.iter().any(|k| k == "example") {
        3
    } else if kinds.iter().any(|k| k == "test") {
        4
    } else if kinds.iter().any(|k| k == "bench") {
        5
    } else {
        6
    }
}
