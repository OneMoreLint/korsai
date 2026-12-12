use std::collections::HashMap;

use super::tree::{NodeId, Tree};

#[derive(Debug, Default)]
pub struct Program {
    pub tree: Tree,
    pub files: Vec<File>,
    pub items: Vec<Item>,
    pub references: Vec<Reference>,
    pub wrappers: HashMap<ItemId, Wrapper>,
    pub clock_uses: Vec<ClockUse>,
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
    pub lines: usize,
}

#[derive(Debug)]
pub struct Item {
    pub name: String,
    pub owner: NodeId,
    pub kind: ItemKind,
    pub parent: Option<ItemId>,
    pub trait_impl: bool,
    pub takes_self: bool,
    pub gate: Gate,
    pub field: Option<FieldFacts>,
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

#[derive(Debug, Clone)]
pub struct Reference {
    pub file: FileId,
    pub line: u32,
    pub from: NodeId,
    pub holder: Option<ItemId>,
    pub item: ItemId,
    pub copies: bool,
    pub test: bool,
}

#[derive(Debug, Clone)]
pub struct ClockUse {
    pub file: FileId,
    pub line: u32,
    pub holder: Option<ItemId>,
    pub call: &'static str,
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
