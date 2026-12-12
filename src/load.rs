use std::path::Path;

use ra_ap_ide_db::RootDatabase;
use ra_ap_load_cargo::{LoadCargoConfig, ProcMacroServerChoice, load_workspace};
use ra_ap_paths::{AbsPathBuf, Utf8PathBuf};
use ra_ap_project_model::{
    CargoConfig, CargoFeatures, ProjectManifest, ProjectWorkspace, ProjectWorkspaceKind,
    RustLibSource,
};
use ra_ap_base_db::TargetKind;
use ra_ap_vfs::Vfs;

use crate::config::Configuration;

pub struct Loaded {
    pub db: RootDatabase,
    pub vfs: Vfs,
    pub root: AbsPathBuf,
    pub targets: Vec<Target>,
}

pub struct Target {
    pub root: AbsPathBuf,
    pub package: String,
    pub role: Role,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Role {
    Normal,
    Test,
    Bench,
}

pub fn load(configuration: &Configuration) -> Result<Loaded, String> {
    let root = absolute(&configuration.root)?;
    let manifest = ProjectManifest::discover_single(&root).map_err(|e| e.to_string())?;
    let cargo = cargo_config(configuration);
    let workspace =
        ProjectWorkspace::load(manifest, &cargo, &|_| {}).map_err(|e| format!("{e:#}"))?;
    let ProjectWorkspaceKind::Cargo {
        cargo: packages,
        error,
        ..
    } = &workspace.kind
    else {
        return Err(format!("`{root}` is not a Cargo workspace"));
    };
    if let Some(error) = error {
        return Err(format!("cargo metadata failed, so features and dependencies are unknown: {error:#}"));
    }
    let workspace_root = packages.workspace_root().to_path_buf();
    let targets = targets(packages);
    let threads = std::thread::available_parallelism().map_or(4, std::num::NonZero::get);
    let load = LoadCargoConfig {
        load_out_dirs_from_check: false,
        with_proc_macro_server: ProcMacroServerChoice::None,
        prefill_caches: false,
        num_worker_threads: threads,
        proc_macro_processes: 0,
    };
    let (db, vfs, _) =
        load_workspace(workspace, &cargo.extra_env, &load).map_err(|e| format!("{e:#}"))?;
    Ok(Loaded {
        db,
        vfs,
        root: workspace_root,
        targets,
    })
}

fn absolute(path: &Path) -> Result<AbsPathBuf, String> {
    let path = std::path::absolute(path).map_err(|e| format!("`{}`: {e}", path.display()))?;
    let path = Utf8PathBuf::from_path_buf(path)
        .map_err(|path| format!("`{}` is not UTF-8", path.display()))?;
    AbsPathBuf::try_from(path).map_err(|path| format!("`{path}` is not absolute"))
}

fn cargo_config(configuration: &Configuration) -> CargoConfig {
    let features = if configuration.all_features {
        CargoFeatures::All
    } else {
        CargoFeatures::Selected {
            features: configuration.features.clone(),
            no_default_features: configuration.no_default_features,
        }
    };
    CargoConfig {
        all_targets: true,
        features,
        target: configuration.target.clone(),
        sysroot: Some(RustLibSource::Discover),
        set_test: true,
        // Cargo runs `rustc -vV` through the wrappers only to learn the host. A wrapper
        // can reject the toolchain path that rust-analyzer pins, and then metadata
        // falls back to `--no-deps` without features or dependencies.
        extra_env: ["RUSTC_WRAPPER", "RUSTC_WORKSPACE_WRAPPER"]
            .into_iter()
            .map(|name| (name.to_owned(), Some(String::new())))
            .collect(),
        ..CargoConfig::default()
    }
}

fn targets(packages: &ra_ap_project_model::CargoWorkspace) -> Vec<Target> {
    let mut targets = Vec::new();
    for package in packages.packages() {
        let data = &packages[package];
        if !data.is_member {
            continue;
        }
        let mut own: Vec<(u8, &ra_ap_project_model::TargetData)> = data
            .targets
            .iter()
            .map(|&target| &packages[target])
            .map(|target| (rank(target.kind), target))
            .collect();
        own.sort_by_key(|&(rank, target)| (rank, target.root.clone()));
        let package_name = own
            .iter()
            .find(|(_, target)| matches!(target.kind, TargetKind::Lib { .. }))
            .map_or(data.name.as_str(), |(_, target)| target.name.as_str())
            .replace('-', "_");
        for (_, target) in own {
            let role = match target.kind {
                TargetKind::Test => Role::Test,
                TargetKind::Bench => Role::Bench,
                _ => Role::Normal,
            };
            targets.push(Target {
                root: target.root.clone(),
                package: package_name.clone(),
                role,
            });
        }
    }
    targets
}

fn rank(kind: TargetKind) -> u8 {
    match kind {
        TargetKind::Lib { .. } => 0,
        TargetKind::Bin => 1,
        TargetKind::BuildScript => 2,
        TargetKind::Example => 3,
        TargetKind::Test => 4,
        TargetKind::Bench => 5,
        TargetKind::Other => 6,
    }
}
