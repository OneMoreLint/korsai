mod cargo;
mod load;
mod merge;
mod program;
mod toolchain;
mod tree;

use crate::config::Configuration;
use crate::diagnostic::Error;

pub use program::{
    BlockingCall, ClockUse, File, FileId, ItemId, ItemKind, Program, Reference, SwallowedError,
    Wrapper,
};
pub use tree::{NodeId, NodeKind, Tree};

pub fn analyze(configuration: &Configuration) -> Result<Program, Error> {
    let loaded = load::load(configuration)?;
    Ok(merge::merge(
        loaded.crates,
        &loaded.publishable_packages,
        &loaded.dev_only_packages,
    ))
}

pub fn setup(target: Option<&str>) -> Result<(), Error> {
    toolchain::setup(target)
}
