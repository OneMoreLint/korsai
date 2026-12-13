mod cargo;
mod load;
mod merge;
mod program;
mod toolchain;
mod tree;

use crate::config::Configuration;
use crate::diagnostic::Error;

pub use program::{
    BlockingCall, ClockUse, CrateAllow, File, FileId, ItemId, ItemKind, Program, Reference,
    SwallowedError, Wrapper,
};
pub use program::{DetachedTask, StubFn};
pub use program::{LogSwallow, SourceErasure};
pub use tree::{NodeId, NodeKind, Tree};

pub use load::Located;

/// Finds the workspace through `cargo metadata` without compiling anything.
pub fn locate(configuration: &Configuration) -> Result<Located, Error> {
    load::locate(configuration)
}

pub fn analyze(located: Located, configuration: &Configuration) -> Result<Program, Error> {
    let loaded = load::load(located, configuration)?;
    Ok(merge::merge(
        loaded.crates,
        &loaded.publishable_packages,
        &loaded.registry_packages,
        &loaded.dev_only_packages,
    ))
}

pub fn setup(target: Option<&str>) -> Result<(), Error> {
    toolchain::setup(target)
}
