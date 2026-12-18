mod cargo;
mod fold;
mod instances;
mod load;
mod merge;
pub mod models;
mod program;
mod toolchain;
mod tree;

use crate::config::Configuration;
use crate::diagnostic::Error;
use models::schema::ModelsConfig;

pub use crate::wire::TargetKind;
pub use load::Located;
pub use program::{
    BlockingCall, BodyHash, BoolArg, BoolArgVia, BoundKind, BoundSite, Callee, ClockContextKind,
    ClockUse, CrateAllow, DetachedTask, ErrorTextMatch, File, FileId, Forwarder, Gate,
    GenericParam, HeldAcrossAwait, ImportPath, InstanceArg, Item, ItemFlags, ItemId, ItemKind,
    JsonAccess, LockSection, LogSwallow, PanicKind, PanicSite, ParamDecl, Program, Reexport,
    ReexportKind, RefFlags, Reference, SourceErasure, StubFn, SwallowedError, TestInstance,
    TupleIndex, TyArg, Visibility, Wrapper,
};
pub(crate) use toolchain::rustc_path;
pub use tree::{NodeId, NodeKind, Tree};

/// Finds the workspace through `cargo metadata` without compiling anything.
pub fn locate(configuration: &Configuration) -> Result<Located, Error> {
    load::locate(configuration)
}

pub fn analyze(
    located: Located,
    configuration: &Configuration,
    models: &ModelsConfig,
) -> Result<Program, Error> {
    let loaded = load::load(located, configuration, models)?;
    Ok(merge::merge(
        loaded.crates,
        &loaded.publishable_packages,
        &loaded.registry_packages,
        &loaded.dev_only_packages,
        &loaded.build_only_packages,
        &loaded.dependencies,
    ))
}

pub fn setup(target: Option<&str>) -> Result<(), Error> {
    toolchain::setup(target)
}
