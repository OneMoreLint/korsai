mod load;
mod merge;
mod program;
mod tree;

use crate::config::Configuration;
use crate::diagnostic::Error;

pub use program::{
    BlockingCall, ClockUse, File, FileId, ItemId, ItemKind, Program, Reference, SwallowedError,
    Wrapper,
};
pub use tree::{NodeId, NodeKind, Tree};

pub fn analyze(configuration: &Configuration) -> Result<Program, Error> {
    let (crates, publishable) = load::load(configuration)?;
    Ok(merge::merge(crates, &publishable))
}

pub fn setup() -> Result<(), Error> {
    load::setup()
}
