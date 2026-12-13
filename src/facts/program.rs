use std::collections::{HashMap, HashSet};

use super::tree::{NodeId, Tree};
use crate::wire::{
    CanonicalKey, RawConfigField, RawConfigUse, RawLayerFn, RawLayerType, WireLayer,
};

#[derive(Debug, Default)]
pub struct Program {
    pub tree: Tree,
    pub files: Vec<File>,
    pub items: Vec<Item>,
    pub references: Vec<Reference>,
    pub wrappers: HashMap<ItemId, Wrapper>,
    pub clock_uses: Vec<ClockUse>,
    pub publishable_packages: HashSet<NodeId>,
    pub dev_only_packages: HashSet<NodeId>,
    pub swallowed_errors: Vec<SwallowedError>,
    pub blocking_calls: Vec<BlockingCall>,
    pub traits: Vec<TraitInfo>,
    pub trait_impls: Vec<TraitImpl>,
    pub derive_used: HashSet<ItemId>,
    pub log_swallows: Vec<LogSwallow>,
    pub source_erasures: Vec<SourceErasure>,
    pub detached_tasks: Vec<DetachedTask>,
    pub stub_fns: Vec<StubFn>,
    /// Fields filled in by a derived `Deserialize` or clap parser, by field key.
    pub config_fields: Vec<ConfigField>,
    /// Reads of workspace fields outside derive-generated code, by field key.
    pub field_reads: HashMap<CanonicalKey, FieldReads>,
    /// Types production code deserializes (`false`) or serializes (`true`).
    pub config_uses: HashSet<RawConfigUse>,
    /// Production inherent methods and free functions, by item key.
    pub layer_fns: Vec<RawLayerFn>,
    pub layer_types: HashMap<CanonicalKey, RawLayerType>,
    /// The tree node of every module layer.
    pub layer_modules: HashMap<WireLayer, NodeId>,
    /// Layer functions exported by a publishable library.
    pub public_layer_fns: HashSet<CanonicalKey>,
}

/// A bare crate-root `#![allow(dead_code)]` (no reason, not through `cfg_attr`).
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub struct CrateAllow {
    pub file: Option<String>,
    pub line: u32,
    pub column: u32,
    pub lint: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct FileId(pub u32);

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct ItemId(pub u32);

#[derive(Debug)]
pub struct File {
    pub path: String,
    pub module: NodeId,
    pub test: bool,
    pub generated: bool,
    pub prod_lines: usize,
}

#[allow(clippy::struct_excessive_bools)]
#[derive(Debug)]
pub struct Item {
    pub name: String,
    pub owner: NodeId,
    pub kind: ItemKind,
    pub parent: Option<ItemId>,
    pub file: Option<FileId>,
    pub line: u32,
    pub column: u32,
    pub trait_impl: bool,
    pub takes_self: bool,
    pub exported: bool,
    pub allow_dead_code: bool,
    pub dead_code_justified: bool,
    pub is_entry_or_ffi: bool,
    pub is_async: bool,
    pub async_like: bool,
    pub stringly_error: bool,
    pub from_macro: bool,
    pub is_cli_dto: bool,
    pub gate: Gate,
    pub field: Option<FieldFacts>,
    /// The crate-root allow that silences this item.
    pub crate_allow: Option<CrateAllow>,
}

impl Item {
    pub fn is_test(&self) -> bool {
        self.gate != Gate::Production
    }

    pub fn in_test_scope(&self) -> bool {
        self.gate == Gate::TestScope
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum Gate {
    #[default]
    Production,
    TestItem,
    TestScope,
}

#[derive(Debug, Clone, Copy, Default)]
pub struct FieldFacts {
    pub shape: Shape,
    pub may_escape: bool,
}

impl FieldFacts {
    pub fn holds_nothing(self) -> bool {
        self.shape == Shape::Nothing
    }

    pub fn plain(self) -> bool {
        matches!(self.shape, Shape::Scalar | Shape::Plain)
    }

    pub fn scalar(self) -> bool {
        self.shape == Shape::Scalar
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum Shape {
    Nothing,
    Scalar,
    Plain,
    #[default]
    Other,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ItemKind {
    Type,
    Impl,
    Function,
    Field,
    Variant,
    Constant,
}

#[allow(clippy::struct_excessive_bools)]
#[derive(Debug, Clone)]
pub struct Reference {
    pub file: FileId,
    pub line: u32,
    pub column: u32,
    pub from: NodeId,
    pub holder: Option<ItemId>,
    pub item: ItemId,
    pub copies: bool,
    pub test: bool,
    pub offloaded: bool,
    /// Written by another package's macro: counts for liveness, not for module structure.
    pub foreign_macro: bool,
}

#[derive(Debug, Clone)]
pub struct ClockUse {
    pub file: FileId,
    pub line: u32,
    pub column: u32,
    pub holder: Option<ItemId>,
    pub call: &'static str,
}

#[derive(Debug, Clone)]
pub struct SwallowedError {
    pub file: FileId,
    pub line: u32,
    pub column: u32,
    pub holder: Option<ItemId>,
    pub kind: String,
}

#[derive(Debug, Clone)]
pub struct BlockingCall {
    pub file: FileId,
    pub line: u32,
    pub column: u32,
    pub holder: Option<ItemId>,
    pub call: String,
    pub in_async: bool,
}

#[derive(Debug, Clone)]
pub struct TraitInfo {
    pub item: ItemId,
    pub file: Option<FileId>,
    pub line: u32,
    pub column: u32,
    pub exported: bool,
    pub has_members: bool,
    pub is_supertrait: bool,
}

#[derive(Debug, Clone)]
pub struct TraitImpl {
    pub trait_item: ItemId,
    pub self_is_local_adt: bool,
    pub is_blanket: bool,
    pub test: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Wrapper {
    Forwarder {
        target: ItemId,
        fields: Vec<ItemId>,
    },
    Accessor {
        lent: Vec<ItemId>,
        copied: Vec<ItemId>,
        stored: Vec<ItemId>,
        to_read: bool,
    },
}

/// An error handled only by logging it (`log-and-swallow`); fields as in `RawLogSwallow`.
#[derive(Debug, Clone)]
pub struct LogSwallow {
    pub file: FileId,
    pub line: u32,
    pub column: u32,
    pub holder: Option<ItemId>,
    pub shape: String,
    pub error: String,
    pub call: Option<String>,
    pub logger: String,
    pub outcome: String,
    pub returns: String,
}

/// An error converted without its `source()` chain (`error-source-erasure`); fields as in
/// `RawSourceErasure`.
#[derive(Debug, Clone)]
pub struct SourceErasure {
    pub file: FileId,
    pub line: u32,
    pub column: u32,
    pub holder: Option<ItemId>,
    pub error: String,
    pub call: Option<String>,
    pub target: String,
    pub via: String,
    pub holds: String,
    /// Where the conversion is written: "`map_err`", "the `Err` arm", "the `if let Err` branch".
    pub shape: String,
}

/// A spawned task or thread with a fallible output whose handle is dropped.
#[derive(Debug, Clone)]
pub struct DetachedTask {
    pub file: FileId,
    pub line: u32,
    pub column: u32,
    pub holder: Option<ItemId>,
    pub spawner: String,
    pub output: String,
    pub dropped: String,
    pub runs: Option<String>,
    pub option_failure: Option<u32>,
}

/// A function whose body is a constant "success" value while it ignores parameters.
#[derive(Debug, Clone)]
pub struct StubFn {
    pub file: FileId,
    pub line: u32,
    pub column: u32,
    pub item: ItemId,
    pub returns: String,
    pub unused: Vec<String>,
    pub marker: String,
    pub trait_impl: bool,
}

impl Program {
    pub fn item(&self, id: ItemId) -> &Item {
        &self.items[id.index()]
    }

    pub fn file(&self, id: FileId) -> &File {
        &self.files[id.index()]
    }

    pub fn field(&self, id: ItemId) -> FieldFacts {
        self.item(id).field.unwrap_or_default()
    }
}

impl ItemId {
    pub fn new(index: usize) -> ItemId {
        ItemId(u32::try_from(index).unwrap_or(u32::MAX))
    }

    pub fn index(self) -> usize {
        self.0 as usize
    }
}

impl FileId {
    pub fn new(index: usize) -> FileId {
        FileId(u32::try_from(index).unwrap_or(u32::MAX))
    }

    pub fn index(self) -> usize {
        self.0 as usize
    }
}

#[derive(Debug, Clone)]
pub struct ConfigField {
    pub raw: RawConfigField,
    /// The owner is exported by a library a registry would accept: its users may read the field.
    pub public_api: bool,
}

/// Where a field is first read: in production code, and in test code.
#[derive(Debug, Clone, Default)]
pub struct FieldReads {
    pub production: Option<(String, u32, u32)>,
    pub test: Option<(String, u32, u32)>,
}
