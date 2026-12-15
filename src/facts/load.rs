use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

use serde::Deserialize;

use super::cargo::CargoCheck;
use super::toolchain::{cargo_path, find_driver, resolve_sysroot, tool_path};
use crate::config::Configuration;
use crate::diagnostic::Error;
use crate::wire::{
    BUG_REPORT_URL, CrateFacts, PackageInfo, Role, StableHash, TargetInfo, TargetKind,
    WorkspacePlan,
};

#[derive(Deserialize)]
struct Metadata {
    workspace_root: String,
    workspace_members: HashSet<String>,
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
    description: Option<String>,
    #[serde(default)]
    license: Option<String>,
    #[serde(default)]
    license_file: Option<String>,
    #[serde(default)]
    dependencies: Vec<MetaDep>,
    targets: Vec<MetaTarget>,
    #[serde(default)]
    features: BTreeMap<String, Vec<String>>,
}

#[derive(Deserialize)]
struct MetaDep {
    name: String,
    #[serde(default)]
    kind: Option<String>,
    #[serde(default)]
    rename: Option<String>,
    #[serde(default)]
    features: Vec<String>,
    #[serde(default = "enabled")]
    uses_default_features: bool,
}

fn enabled() -> bool {
    true
}

pub(super) struct LoadedWorkspace {
    pub(super) crates: Vec<CrateFacts>,
    pub(super) publishable_packages: HashSet<String>,
    /// Publishable libraries that a registry would accept: `publish` names a registry, or the
    /// package has the `description` and `license` (or `license-file`) crates.io requires.
    pub(super) registry_packages: HashSet<String>,
    pub(super) dev_only_packages: HashSet<String>,
    pub(super) build_only_packages: HashSet<String>,
    pub(super) dependencies: Dependencies,
}

/// Facts about the dependency edges between workspace packages, by crate name.
#[derive(Debug, Default)]
pub(super) struct Dependencies {
    /// The workspace packages each package depends on as a normal dependency.
    pub(super) workspace_deps: BTreeMap<String, BTreeSet<String>>,
    /// The features of a package that a dev-dependency edge switches on and no build without
    /// dev-dependencies does.
    pub(super) dev_only_features: BTreeMap<String, BTreeSet<String>>,
}

#[derive(Deserialize)]
struct MetaTarget {
    name: String,
    kind: Vec<String>,
    src_path: String,
}

/// A workspace as Cargo sees it, found before anything is compiled.
pub struct Located {
    sysroot: PathBuf,
    cargo_bin: PathBuf,
    rustc_bin: PathBuf,
    driver_bin: PathBuf,
    metadata: Metadata,
    workspace_root: PathBuf,
}

impl Located {
    /// The canonical directory of the workspace's root `Cargo.toml`, as
    /// `cargo metadata` reports it; facts paths are relative to it.
    pub fn workspace_root(&self) -> &Path {
        &self.workspace_root
    }

    /// The directory of the workspace member named `xtask`, relative to the workspace root:
    /// by the cargo-xtask convention, the build and release scripts of the workspace, which
    /// ship to no one. `None` without one, or when it is the root package.
    pub fn xtask_dir(&self) -> Option<String> {
        let root = Path::new(&self.metadata.workspace_root);
        self.metadata
            .packages
            .iter()
            .find(|pkg| pkg.name == "xtask" && self.metadata.workspace_members.contains(&pkg.id))
            .and_then(|pkg| {
                Path::new(&pkg.manifest_path)
                    .parent()?
                    .strip_prefix(root)
                    .ok()
            })
            .map(|dir| dir.to_string_lossy().replace('\\', "/"))
            .filter(|dir| !dir.is_empty())
    }
}

/// Resolves the toolchain and the driver and asks Cargo for the workspace.
pub(super) fn locate(configuration: &Configuration) -> Result<Located, Error> {
    let root = canonical(&configuration.root)?;
    let sysroot = resolve_sysroot()?;
    let cargo_bin = cargo_path(&sysroot);
    let rustc_bin = tool_path(&sysroot, "rustc");
    let driver_bin = find_driver()?;

    let metadata = query_metadata(&cargo_bin, &rustc_bin, &root)?;
    let workspace_root = canonical(Path::new(&metadata.workspace_root))?;
    Ok(Located {
        sysroot,
        cargo_bin,
        rustc_bin,
        driver_bin,
        metadata,
        workspace_root,
    })
}

pub(super) fn load(
    located: Located,
    configuration: &Configuration,
) -> Result<LoadedWorkspace, Error> {
    let Located {
        sysroot,
        cargo_bin,
        rustc_bin,
        driver_bin,
        metadata,
        workspace_root,
    } = located;
    let WorkspaceTargets {
        packages,
        targets,
        publishable_packages,
        registry_packages,
    } = collect_workspace_targets(&metadata, &workspace_root, &configuration.exclude)?;
    let dev_only_packages = collect_dev_only_packages(&metadata);
    let build_only_packages =
        collect_build_only_packages(&metadata, &registry_packages, &dev_only_packages);
    let dependencies = collect_dependencies(&metadata, &dev_only_packages);

    let target_dir = workspace_root.join("target").join("korsai");
    let config_hash = fingerprint(configuration);
    let facts_dir = target_dir.join("facts").join(format!("{config_hash:016x}"));
    fs::create_dir_all(&facts_dir)
        .map_err(|e| format!("failed to create facts dir `{}`: {e}", facts_dir.display()))?;
    mark_cache_dir(&target_dir);

    let plan = WorkspacePlan {
        workspace_root: path_string(&workspace_root)?,
        facts_dir: path_string(&facts_dir)?,
        packages,
        targets,
    };
    let plan_path = facts_dir.join("plan.json");
    let plan_bytes = serde_json::to_vec(&plan)
        .map_err(|e| format!("failed to serialize workspace plan: {e}"))?;
    fs::write(&plan_path, &plan_bytes)
        .map_err(|e| format!("failed to write workspace plan: {e}"))?;

    // Units of excluded members match no plan target and are skipped by `Build::units`.
    let members: HashMap<String, String> = metadata
        .packages
        .iter()
        .filter(|pkg| metadata.workspace_members.contains(&pkg.id))
        .map(|pkg| (pkg.id.clone(), package_crate_name(pkg)))
        .collect();
    let check = CargoCheck {
        lockfile: seed_lockfile(&workspace_root, &target_dir)?,
        plan_hash: format!("{:016x}", hash_bytes(&plan_bytes)),
        driver_stamp: driver_stamp(&driver_bin),
        sysroot,
        cargo_bin,
        rustc_bin,
        driver_bin,
        workspace_root,
        target_dir,
        plan_path,
        configuration,
    };

    let mut found = check.facts(&plan, &members, &facts_dir)?;
    if !found.stale.is_empty() {
        // A fresh unit without valid facts (deleted facts dir, facts from another
        // wire version): drop its outputs so Cargo runs the driver on it again.
        for unit in &found.stale {
            unit.invalidate(&check.target_dir)?;
        }
        found = check.facts(&plan, &members, &facts_dir)?;
        if let Some(unit) = found.stale.first() {
            return Err(Error::new(format!(
                "korsai-driver wrote no valid facts for `{}` ({}); please report this at {BUG_REPORT_URL}",
                unit.crate_name, unit.target_src
            )));
        }
    }
    found.prune(&facts_dir);
    Ok(LoadedWorkspace {
        crates: found.crates,
        publishable_packages,
        registry_packages,
        dev_only_packages,
        build_only_packages,
        dependencies,
    })
}

/// A package's name in the plan and in facts: its lib target's crate name, else the package
/// name, with `-` as `_`. `Build::units` matches Cargo units to plan targets by it.
fn package_crate_name(pkg: &MetaPackage) -> String {
    pkg.targets
        .iter()
        .find(|t| is_lib(&t.kind))
        .map_or_else(|| pkg.name.replace('-', "_"), |t| t.name.replace('-', "_"))
}

fn collect_dev_only_packages(metadata: &Metadata) -> HashSet<String> {
    let mut ws_members: Vec<&MetaPackage> = Vec::new();
    let mut pkg_name_to_crate: HashMap<&str, String> = HashMap::new();
    for pkg in &metadata.packages {
        if metadata.workspace_members.contains(&pkg.id) {
            ws_members.push(pkg);
            pkg_name_to_crate.insert(pkg.name.as_str(), package_crate_name(pkg));
        }
    }

    let mut has_bin: HashSet<&str> = HashSet::new();
    let mut dependents: HashMap<&str, Vec<(&str, bool)>> = HashMap::new();
    for pkg in &ws_members {
        let Some(parent) = pkg_name_to_crate.get(pkg.name.as_str()).map(String::as_str) else {
            continue;
        };
        if pkg
            .targets
            .iter()
            .any(|t| t.kind.iter().any(|k| k == "bin"))
        {
            has_bin.insert(parent);
        }
        for dep in &pkg.dependencies {
            if let Some(child) = pkg_name_to_crate.get(dep.name.as_str()).map(String::as_str) {
                let is_dev = dep.kind.as_deref() == Some("dev");
                dependents.entry(child).or_default().push((parent, is_dev));
            }
        }
    }

    let mut dev_only: HashSet<&str> = HashSet::new();
    let mut changed = true;
    while changed {
        changed = false;
        for crate_name in pkg_name_to_crate.values().map(String::as_str) {
            if dev_only.contains(crate_name) || has_bin.contains(crate_name) {
                continue;
            }
            if let Some(deps) = dependents.get(crate_name)
                && !deps.is_empty()
                && deps
                    .iter()
                    .all(|&(parent, is_dev)| is_dev || dev_only.contains(parent))
            {
                dev_only.insert(crate_name);
                changed = true;
            }
        }
    }
    dev_only.into_iter().map(str::to_owned).collect()
}

/// Non-registry library crates with no binary whose workspace dependents only use them as
/// build (or dev) dependencies: they run strictly at build time (inside `build.rs`).
fn collect_build_only_packages(
    metadata: &Metadata,
    registry_packages: &HashSet<String>,
    dev_only_packages: &HashSet<String>,
) -> HashSet<String> {
    let mut ws_members: Vec<&MetaPackage> = Vec::new();
    let mut pkg_name_to_crate: HashMap<&str, String> = HashMap::new();
    for pkg in &metadata.packages {
        if metadata.workspace_members.contains(&pkg.id) {
            ws_members.push(pkg);
            pkg_name_to_crate.insert(pkg.name.as_str(), package_crate_name(pkg));
        }
    }

    let mut has_bin: HashSet<&str> = HashSet::new();
    let mut dependents: HashMap<&str, Vec<(&str, Option<&str>)>> = HashMap::new();
    for pkg in &ws_members {
        let Some(parent) = pkg_name_to_crate.get(pkg.name.as_str()).map(String::as_str) else {
            continue;
        };
        if pkg
            .targets
            .iter()
            .any(|t| t.kind.iter().any(|k| k == "bin"))
        {
            has_bin.insert(parent);
        }
        for dep in &pkg.dependencies {
            if let Some(child) = pkg_name_to_crate.get(dep.name.as_str()).map(String::as_str) {
                dependents
                    .entry(child)
                    .or_default()
                    .push((parent, dep.kind.as_deref()));
            }
        }
    }

    let mut build_only: HashSet<&str> = HashSet::new();
    let mut changed = true;
    while changed {
        changed = false;
        for crate_name in pkg_name_to_crate.values().map(String::as_str) {
            if build_only.contains(crate_name)
                || has_bin.contains(crate_name)
                || registry_packages.contains(crate_name)
                || dev_only_packages.contains(crate_name)
            {
                continue;
            }
            if let Some(deps) = dependents.get(crate_name)
                && !deps.is_empty()
                && deps.iter().all(|&(parent, kind)| {
                    matches!(kind, Some("build" | "dev"))
                        || build_only.contains(parent)
                        || dev_only_packages.contains(parent)
                })
            {
                build_only.insert(crate_name);
                changed = true;
            }
        }
    }
    build_only.into_iter().map(str::to_owned).collect()
}

struct WorkspaceTargets {
    packages: Vec<PackageInfo>,
    targets: Vec<TargetInfo>,
    publishable_packages: HashSet<String>,
    registry_packages: HashSet<String>,
}

/// Excluded packages stay out of the plan: the driver compiles them like any
/// other dependency and the lints see them as external crates.
fn collect_workspace_targets(
    metadata: &Metadata,
    workspace_root: &Path,
    exclude: &[String],
) -> Result<WorkspaceTargets, String> {
    let mut packages = Vec::new();
    let mut publishable_packages = HashSet::new();
    let mut registry_packages = HashSet::new();
    let mut targets = Vec::new();
    for pkg in &metadata.packages {
        if !metadata.workspace_members.contains(&pkg.id) || exclude.contains(&pkg.name) {
            continue;
        }
        let manifest_path = Path::new(&pkg.manifest_path);
        let manifest_dir = manifest_path
            .parent()
            .map(canonical)
            .transpose()?
            .unwrap_or_else(|| workspace_root.to_path_buf());

        let mut own: Vec<(TargetKind, &MetaTarget)> = pkg
            .targets
            .iter()
            .map(|target| (target_kind(&target.kind), target))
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
            let crates_io_ready =
                pkg.description.is_some() && (pkg.license.is_some() || pkg.license_file.is_some());
            if pkg.publish.is_some() || crates_io_ready {
                registry_packages.insert(package_name.clone());
            }
        }

        packages.push(PackageInfo {
            package: package_name.clone(),
            manifest_dir: path_string(&manifest_dir)?,
            lib_crate,
            publishable_lib,
        });

        for (kind, target) in own {
            let src_path = canonical(Path::new(&target.src_path))?;
            targets.push(TargetInfo {
                src_path: path_string(&src_path)?,
                package: package_name.clone(),
                crate_name: target.name.replace('-', "_"),
                role: target_role(&target.kind),
                target_kind: kind,
            });
        }
    }
    Ok(WorkspaceTargets {
        packages,
        targets,
        publishable_packages,
        registry_packages,
    })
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

/// korsai's nightly Cargo may rewrite or create `Cargo.lock` (a newer lockfile
/// version), so Cargo uses a copy in `target/korsai` and the user's file stays
/// byte-identical, or absent.
fn seed_lockfile(workspace_root: &Path, target_dir: &Path) -> Result<PathBuf, String> {
    let ours = target_dir.join("Cargo.lock");
    let theirs = workspace_root.join("Cargo.lock");
    if theirs.is_file() {
        fs::copy(&theirs, &ours)
            .map_err(|e| format!("failed to copy `{}`: {e}", theirs.display()))?;
    }
    Ok(ours)
}

fn mark_cache_dir(target_dir: &Path) {
    let tag = target_dir.join("CACHEDIR.TAG");
    if !tag.exists()
        && let Err(err) = fs::write(&tag, "Signature: 8a477f597d28d172789f06886806bc55\n")
    {
        eprintln!("korsai: failed to write `{}`: {err}", tag.display());
    }
}

fn hash_bytes(bytes: &[u8]) -> u64 {
    StableHash::new().bytes(bytes).finish()
}

fn canonical(path: &Path) -> Result<PathBuf, String> {
    crate::wire::canonicalize(path).map_err(|e| format!("`{}`: {e}", path.display()))
}

fn path_string(path: &Path) -> Result<String, String> {
    path.to_str()
        .map(str::to_owned)
        .ok_or_else(|| format!("`{}` is not valid UTF-8", path.display()))
}

/// Names the facts directory of one build configuration, the same for every korsai build.
fn fingerprint(configuration: &Configuration) -> u64 {
    let mut hash = match &configuration.target {
        Some(target) => StableHash::new().bytes(&[1]).field(target.as_bytes()),
        None => StableHash::new().bytes(&[0]),
    };
    hash = hash.bytes(&[
        u8::from(configuration.all_features),
        u8::from(configuration.no_default_features),
    ]);
    for feature in &configuration.features {
        hash = hash.field(feature.as_bytes());
    }
    hash.finish()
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

fn target_kind(kinds: &[String]) -> TargetKind {
    let has = |kind: &str| kinds.iter().any(|k| k == kind);
    if is_lib(kinds) {
        TargetKind::Lib
    } else if has("bin") {
        TargetKind::Bin
    } else if has("custom-build") {
        TargetKind::BuildScript
    } else if has("example") {
        TargetKind::Example
    } else if has("test") {
        TargetKind::Test
    } else if has("bench") {
        TargetKind::Bench
    } else {
        TargetKind::Other
    }
}

fn collect_dependencies(metadata: &Metadata, dev_only_packages: &HashSet<String>) -> Dependencies {
    let members: HashMap<&str, (&MetaPackage, String)> = metadata
        .packages
        .iter()
        .filter(|pkg| metadata.workspace_members.contains(&pkg.id))
        .map(|pkg| (pkg.name.as_str(), (pkg, package_crate_name(pkg))))
        .collect();
    let mut workspace_deps: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
    for (pkg, crate_name) in members.values() {
        let deps = pkg
            .dependencies
            .iter()
            .filter(|dep| dep.kind.is_none())
            .filter_map(|dep| members.get(dep.name.as_str()))
            .map(|(_, dep_crate)| dep_crate.clone());
        workspace_deps
            .entry(crate_name.clone())
            .or_default()
            .extend(deps);
    }
    let production = enabled_features(&members, dev_only_packages, EdgeKinds::Production);
    let with_dev = enabled_features(&members, dev_only_packages, EdgeKinds::WithDev);
    let mut dev_only_features: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
    for (crate_name, feature) in with_dev.difference(&production) {
        dev_only_features
            .entry((*crate_name).to_owned())
            .or_default()
            .insert((*feature).to_owned());
    }
    Dependencies {
        workspace_deps,
        dev_only_features,
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum EdgeKinds {
    Production,
    WithDev,
}

/// The `(crate name, feature)` pairs of workspace packages that some build switches on: each
/// package's own `default`, the features its workspace dependents ask for, and what those
/// features imply. A feature asked for through an optional dependency counts as switched on.
fn enabled_features<'a>(
    members: &'a HashMap<&str, (&'a MetaPackage, String)>,
    dev_only_packages: &HashSet<String>,
    edges: EdgeKinds,
) -> BTreeSet<(&'a str, &'a str)> {
    let follows = |dep: &MetaDep| edges == EdgeKinds::WithDev || dep.kind.as_deref() != Some("dev");
    let feature_of = |crate_name: &'a str, pkg: &'a MetaPackage, name: &str| {
        pkg.features
            .get_key_value(name)
            .map(|(name, _)| (crate_name, name.as_str()))
    };
    let mut enabled: BTreeSet<(&str, &str)> = BTreeSet::new();
    let mut pending: Vec<(&str, &str)> = Vec::new();
    for (pkg, crate_name) in members.values() {
        if edges == EdgeKinds::Production && dev_only_packages.contains(crate_name) {
            continue;
        }
        pending.extend(feature_of(crate_name, pkg, "default"));
        for dep in pkg.dependencies.iter().filter(|dep| follows(dep)) {
            let Some((dep_pkg, dep_crate)) = members.get(dep.name.as_str()) else {
                continue;
            };
            let defaults = dep.uses_default_features.then_some("default");
            for name in dep.features.iter().map(String::as_str).chain(defaults) {
                pending.extend(feature_of(dep_crate, dep_pkg, name));
            }
        }
    }
    while let Some((crate_name, feature)) = pending.pop() {
        if !enabled.insert((crate_name, feature)) {
            continue;
        }
        let Some((pkg, _)) = members
            .values()
            .find(|(_, name)| name.as_str() == crate_name)
        else {
            continue;
        };
        for implied in pkg.features.get(feature).into_iter().flatten() {
            match implied.split_once('/') {
                None => pending.extend(feature_of(crate_name, pkg, implied)),
                Some((dep_name, dep_feature)) => {
                    let dep_name = dep_name.trim_end_matches('?');
                    for dep in pkg.dependencies.iter().filter(|dep| {
                        follows(dep) && dep.rename.as_deref().unwrap_or(&dep.name) == dep_name
                    }) {
                        if let Some((dep_pkg, dep_crate)) = members.get(dep.name.as_str()) {
                            pending.extend(feature_of(dep_crate, dep_pkg, dep_feature));
                        }
                    }
                }
            }
        }
    }
    enabled
}
