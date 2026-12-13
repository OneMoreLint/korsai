use std::collections::HashMap;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct NodeId(u32);

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum NodeKind {
    Workspace,
    Package,
    Module,
}

#[derive(Debug, Clone)]
pub struct Node {
    pub name: String,
    pub kind: NodeKind,
    parent: Option<NodeId>,
    pub test: bool,
}

#[derive(Debug, Clone)]
pub struct Tree {
    nodes: Vec<Node>,
    children: HashMap<NodeId, HashMap<String, NodeId>>,
}

impl Default for Tree {
    fn default() -> Self {
        Tree::new()
    }
}

impl Tree {
    pub fn new() -> Tree {
        let root = Node {
            name: String::new(),
            kind: NodeKind::Workspace,
            parent: None,
            test: false,
        };
        Tree {
            nodes: vec![root],
            children: HashMap::new(),
        }
    }

    pub fn root() -> NodeId {
        NodeId(0)
    }

    pub fn child(&mut self, parent: NodeId, kind: NodeKind, name: &str) -> NodeId {
        if let Some(&id) = self
            .children
            .get(&parent)
            .and_then(|by_name| by_name.get(name))
        {
            return id;
        }
        let id = NodeId(u32::try_from(self.nodes.len()).unwrap_or(u32::MAX));
        self.nodes.push(Node {
            name: name.to_owned(),
            kind,
            parent: Some(parent),
            test: false,
        });
        self.children
            .entry(parent)
            .or_default()
            .insert(name.to_owned(), id);
        id
    }

    pub fn node(&self, id: NodeId) -> Option<&Node> {
        self.nodes.get(id.index())
    }

    pub fn set_test(&mut self, id: NodeId, test: bool) {
        if let Some(node) = self.nodes.get_mut(id.index()) {
            node.test = test;
        }
    }

    pub fn ids(&self) -> impl Iterator<Item = NodeId> + use<> {
        (0..u32::try_from(self.nodes.len()).unwrap_or(u32::MAX)).map(NodeId)
    }

    pub fn parent(&self, id: NodeId) -> Option<NodeId> {
        self.node(id)?.parent
    }

    pub fn ancestors(&self, id: NodeId) -> impl Iterator<Item = NodeId> + '_ {
        std::iter::successors(Some(id), |&id| self.parent(id))
    }

    pub fn common_ancestor(&self, a: NodeId, b: NodeId) -> NodeId {
        let above_a: Vec<NodeId> = self.ancestors(a).collect();
        self.ancestors(b)
            .find(|node| above_a.contains(node))
            .unwrap_or(Self::root())
    }

    pub fn is_within(&self, id: NodeId, ancestor: NodeId) -> bool {
        self.ancestors(id).any(|a| a == ancestor)
    }

    pub fn package_of(&self, id: NodeId) -> Option<NodeId> {
        self.ancestors(id).find(|&a| {
            self.node(a)
                .is_some_and(|node| node.kind == NodeKind::Package)
        })
    }

    pub fn is_test(&self, id: NodeId) -> bool {
        self.ancestors(id)
            .any(|a| self.node(a).is_some_and(|node| node.test))
    }

    pub fn display(&self, id: NodeId) -> String {
        let mut names: Vec<&str> = self
            .ancestors(id)
            .filter_map(|node| self.node(node))
            .filter(|node| node.kind != NodeKind::Workspace)
            .map(|node| node.name.as_str())
            .collect();
        if names.is_empty() {
            return ".".to_owned();
        }
        names.reverse();
        names.join("::")
    }
}

impl NodeId {
    fn index(self) -> usize {
        self.0 as usize
    }
}
