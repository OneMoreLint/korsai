use std::collections::{HashMap, HashSet, hash_map::DefaultHasher};
use std::fs;
use std::hash::{Hash, Hasher};
use std::path::{Path, PathBuf};
use std::process::Command;

use serde::Deserialize;

use crate::config::Configuration;
use crate::diagnostic::Error;
use crate::wire::{CrateFacts, PackageInfo, Role, TargetInfo, WorkspacePlan};

const BUILD_SYSROOT: &str = env!("KORSAI_BUILD_SYSROOT");
const TOOLCHAIN: &str = env!("KORSAI_TOOLCHAIN");
const HOST: &str = env!("KORSAI_HOST");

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
    #[serde(default)]
    dependencies: Vec<MetaDep>,
    targets: Vec<MetaTarget>,
}

#[derive(Deserialize)]
struct MetaDep {
    name: String,
    #[serde(default)]
    kind: Option<String>,
}

pub struct LoadedWorkspace {
    pub crates: Vec<CrateFacts>,
    pub publishable_packages: HashSet<String>,
    pub dev_only_packages: HashSet<String>,
}

#[derive(Deserialize)]
struct MetaTarget {
    name: String,
    kind: Vec<String>,
    src_path: String,
}

pub fn setup() -> Result<(), Error> {
    if bundled_sysroot().is_some() {
        eprintln!("korsai: bundled rustc sysroot is already present; no setup needed");
        return Ok(());
    }
    eprintln!("korsai: installing `{TOOLCHAIN}` with `rustc-dev` via rustup...");
    let status = Command::new("rustup")
        .args([
            "toolchain",
            "install",
            TOOLCHAIN,
            "--profile",
            "minimal",
            "--component",
            "rustc-dev",
            "--component",
            "llvm-tools-preview",
        ])
        .status()
        .map_err(|e| Error::new(format!("failed to execute `rustup`: {e}")))?;
    if !status.success() {
        return Err(Error::new(format!(
            "rustup failed to install `{TOOLCHAIN}` (exit status {status})"
        )));
    }
    Ok(())
}

pub fn load(configuration: &Configuration) -> Result<LoadedWorkspace, Error> {
    let root = canonical(&configuration.root)?;
    let sysroot = resolve_sysroot()?;
    let cargo_bin = cargo_path(&sysroot);
    let rustc_bin = tool_path(&sysroot, "rustc");
    let driver_bin = find_driver()?;

    let metadata = query_metadata(&cargo_bin, &rustc_bin, &root)?;
    let workspace_root = canonical(Path::new(&metadata.workspace_root))?;
    let (packages, publishable_packages, cargo_pkg_names, targets) =
        collect_workspace_targets(&metadata, &workspace_root)?;
    let dev_only_packages = collect_dev_only_packages(&metadata);

    let target_dir = workspace_root.join("target").join("korsai");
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
        &sysroot,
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
    if crates.is_empty() && !plan.targets.is_empty() {
        return Err(Error::new(
            "korsai-driver produced no crate facts; try removing target/korsai and re-running",
        ));
    }
    Ok(LoadedWorkspace {
        crates,
        publishable_packages,
        dev_only_packages,
    })
}

fn collect_dev_only_packages(metadata: &Metadata) -> HashSet<String> {
    let mut pkg_name_to_crate: HashMap<&str, String> = HashMap::new();
    let mut has_bin: HashSet<String> = HashSet::new();
    let mut ws_members: Vec<&MetaPackage> = Vec::new();
    for pkg in &metadata.packages {
        if !metadata.workspace_members.contains(&pkg.id) {
            continue;
        }
        ws_members.push(pkg);
        let crate_name = pkg
            .targets
            .iter()
            .find(|t| is_lib(&t.kind))
            .map_or_else(|| pkg.name.replace('-', "_"), |t| t.name.replace('-', "_"));
        if pkg.targets.iter().any(|t| t.kind.iter().any(|k| k == "bin")) {
            has_bin.insert(crate_name.clone());
        }
        pkg_name_to_crate.insert(pkg.name.as_str(), crate_name);
    }

    let mut dependents: HashMap<String, Vec<(String, bool)>> = HashMap::new();
    for pkg in &ws_members {
        let Some(parent) = pkg_name_to_crate.get(pkg.name.as_str()) else {
            continue;
        };
        for dep in &pkg.dependencies {
            if let Some(child) = pkg_name_to_crate.get(dep.name.as_str()) {
                let is_dev = dep.kind.as_deref() == Some("dev");
                dependents
                    .entry(child.clone())
                    .or_default()
                    .push((parent.clone(), is_dev));
            }
        }
    }

    let mut dev_only: HashSet<String> = HashSet::new();
    let mut changed = true;
    while changed {
        changed = false;
        for crate_name in pkg_name_to_crate.values() {
            if dev_only.contains(crate_name) || has_bin.contains(crate_name) {
                continue;
            }
            if let Some(deps) = dependents.get(crate_name)
                && !deps.is_empty()
                && deps
                    .iter()
                    .all(|(parent, is_dev)| *is_dev || dev_only.contains(parent))
            {
                dev_only.insert(crate_name.clone());
                changed = true;
            }
        }
    }
    dev_only
}

type CollectedWorkspace = (
    Vec<PackageInfo>,
    HashSet<String>,
    Vec<String>,
    Vec<TargetInfo>,
);

fn collect_workspace_targets(
    metadata: &Metadata,
    workspace_root: &Path,
) -> Result<CollectedWorkspace, String> {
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
            .unwrap_or_else(|| workspace_root.to_path_buf());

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
    Ok((packages, publishable_packages, cargo_pkg_names, targets))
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
    // external crates.io dependencies stay cached in `target/korsai`.
    if let Ok(entries) = fs::read_dir(facts_dir) {
        for entry in entries.flatten() {
            let path = entry.path();
            if path.extension().and_then(|e| e.to_str()) == Some("json")
                && let Err(err) = fs::remove_file(&path)
            {
                eprintln!("korsai: failed to remove stale facts `{}`: {err}", path.display());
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
            eprintln!("korsai: failed to write CACHEDIR.TAG: {err}");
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
            eprintln!("korsai: failed to clean workspace cache: {err}");
        }
    }
    if let Err(err) = fs::write(&stamp_path, stamp) {
        eprintln!("korsai: failed to write driver stamp: {err}");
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

#[allow(clippy::too_many_arguments)]
fn run_cargo_check(
    sysroot: &Path,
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
        .env("KORSAI_PLAN", plan_path)
        .env("KORSAI_RUNTIME_SYSROOT", sysroot)
        .env("CARGO_TERM_COLOR", "never");
    if workspace_uses_codegen_backend(workspace_root) {
        cmd.env("CARGO_PROFILE_DEV_CODEGEN_BACKEND", "llvm");
    }

    apply_library_path(&mut cmd, sysroot);

    let output = cmd
        .output()
        .map_err(|e| format!("failed to execute cargo check: {e}"))?;
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        return Err(format!("cargo check failed:\n{}", stderr.trim()));
    }
    Ok(())
}

fn workspace_uses_codegen_backend(workspace_root: &Path) -> bool {
    for rel in [".cargo/config.toml", ".cargo/config"] {
        let Ok(text) = fs::read_to_string(workspace_root.join(rel)) else {
            continue;
        };
        if text.lines().any(|line| {
            let trimmed = line.trim();
            !trimmed.starts_with('#') && trimmed.contains("codegen-backend") && trimmed.contains("true")
        }) {
            return true;
        }
    }
    false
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
    Ok(crates)
}

fn find_driver() -> Result<PathBuf, String> {
    if let Ok(explicit) = std::env::var("KORSAI_DRIVER")
        && !explicit.is_empty()
    {
        return Ok(PathBuf::from(explicit));
    }
    let name = if cfg!(windows) {
        "korsai-driver.exe"
    } else {
        "korsai-driver"
    };
    if let Ok(exe) = std::env::current_exe() {
        let resolved = fs::canonicalize(&exe).unwrap_or(exe);
        for dir in resolved.ancestors().skip(1).take(6) {
            let candidate = dir.join(name);
            if candidate.is_file() {
                return Ok(candidate);
            }
        }
    }
    Err(format!(
        "could not locate `{name}` next to the `korsai` executable (set KORSAI_DRIVER to override)"
    ))
}

fn resolve_sysroot() -> Result<PathBuf, String> {
    if let Ok(explicit) = std::env::var("KORSAI_SYSROOT")
        && !explicit.is_empty()
    {
        let path = PathBuf::from(explicit);
        if is_valid_sysroot(&path) {
            return Ok(path);
        }
        return Err(format!(
            "KORSAI_SYSROOT `{}` does not contain `bin/rustc`",
            path.display()
        ));
    }
    if let Some(bundled) = bundled_sysroot() {
        return Ok(bundled);
    }
    if !BUILD_SYSROOT.is_empty() {
        let build_sysroot = PathBuf::from(BUILD_SYSROOT);
        if is_valid_sysroot(&build_sysroot) {
            return Ok(build_sysroot);
        }
    }
    if let Some(via_rustup) = rustup_sysroot(TOOLCHAIN) {
        return Ok(via_rustup);
    }
    Err(format!(
        "could not locate the `{TOOLCHAIN}` rustc sysroot; run `korsai setup` (requires rustup) or install a standalone release bundle"
    ))
}

fn bundled_sysroot() -> Option<PathBuf> {
    let exe = std::env::current_exe().ok()?;
    let resolved = fs::canonicalize(&exe).unwrap_or(exe);
    let prefix = resolved.parent()?.parent()?;
    is_valid_sysroot(prefix).then(|| prefix.to_path_buf())
}

fn is_valid_sysroot(dir: &Path) -> bool {
    tool_path(dir, "rustc").is_file() && dir.join("lib").is_dir()
}

fn rustup_sysroot(toolchain: &str) -> Option<PathBuf> {
    let output = Command::new("rustup")
        .args(["run", toolchain, "rustc", "--print", "sysroot"])
        .output()
        .ok()?;
    if !output.status.success() {
        return None;
    }
    let path = PathBuf::from(String::from_utf8_lossy(&output.stdout).trim());
    is_valid_sysroot(&path).then_some(path)
}

fn cargo_path(sysroot: &Path) -> PathBuf {
    let bundled = tool_path(sysroot, "cargo");
    if bundled.is_file() {
        bundled
    } else {
        PathBuf::from(if cfg!(windows) { "cargo.exe" } else { "cargo" })
    }
}

fn tool_path(sysroot: &Path, name: &str) -> PathBuf {
    let file = if cfg!(windows) {
        format!("{name}.exe")
    } else {
        name.to_owned()
    };
    sysroot.join("bin").join(file)
}

fn apply_library_path(cmd: &mut Command, sysroot: &Path) {
    let sysroot_lib = sysroot.join("lib");
    let var = if cfg!(target_os = "macos") {
        "DYLD_LIBRARY_PATH"
    } else if cfg!(windows) {
        "PATH"
    } else {
        "LD_LIBRARY_PATH"
    };
    let mut paths = vec![sysroot_lib];
    if !HOST.is_empty() {
        let host_lib = sysroot.join("lib").join("rustlib").join(HOST).join("lib");
        if host_lib.is_dir() {
            paths.push(host_lib);
        }
    }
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
