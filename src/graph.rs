use crate::facts::{ItemId, ItemKind, NodeId, Program, Reference, Wrapper};

pub struct Graph {
    pub things: Vec<Thing>,
    pub thing_of: Vec<Option<ThingId>>,
    pub uses: Vec<Use>,
    pub tangles: Vec<Vec<ThingId>>,
    pub tangle_of: Vec<Option<TangleId>>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct ThingId(u32);

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct TangleId(u32);

#[derive(Debug)]
pub struct Thing {
    pub item: ItemId,
    pub home: NodeId,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Use {
    pub reference: usize,
    pub user: Option<ThingId>,
    pub item: ItemId,
    pub through: Option<ItemId>,
    pub copies: bool,
}

impl Graph {
    pub fn new(program: &Program) -> Graph {
        let (things, thing_of) = things(program);
        let uses = uses(program, &thing_of);
        let mut knows: Vec<Vec<usize>> = vec![Vec::new(); things.len()];
        for usage in &uses {
            if program.item(usage.item).kind == ItemKind::Type {
                continue;
            }
            if let (Some(user), Some(used)) = (usage.user, thing_of[usage.item.index()])
                && user != used
            {
                knows[user.index()].push(used.index());
            }
        }
        let tangles: Vec<Vec<ThingId>> = circles(&knows)
            .into_iter()
            .map(|members| members.into_iter().map(ThingId::new).collect())
            .collect();
        let mut tangle_of = vec![None; things.len()];
        for (index, members) in tangles.iter().enumerate() {
            for member in members {
                tangle_of[member.index()] = Some(TangleId::new(index));
            }
        }
        Graph {
            things,
            thing_of,
            uses,
            tangles,
            tangle_of,
        }
    }

    pub fn thing(&self, id: ThingId) -> &Thing {
        &self.things[id.index()]
    }

    pub fn thing_of(&self, item: ItemId) -> Option<ThingId> {
        self.thing_of.get(item.index()).copied().flatten()
    }

    pub fn tangle_of(&self, thing: ThingId) -> Option<TangleId> {
        self.tangle_of.get(thing.index()).copied().flatten()
    }
}

fn things(program: &Program) -> (Vec<Thing>, Vec<Option<ThingId>>) {
    let mut things = Vec::new();
    let mut of_root: Vec<Option<ThingId>> = vec![None; program.items.len()];
    let mut thing_of = vec![None; program.items.len()];
    for (index, part) in thing_of.iter_mut().enumerate() {
        let id = ItemId::new(index);
        let mut root = id;
        for _ in 0..64 {
            match program.item(root).parent {
                Some(parent) => root = parent,
                None => break,
            }
        }
        let item = program.item(root);
        let is_thing = matches!(
            item.kind,
            ItemKind::Type | ItemKind::Function | ItemKind::Constant
        );
        if !is_thing || program.item(id).in_test_scope() || item.in_test_scope() {
            continue;
        }
        let thing = *of_root[root.index()].get_or_insert_with(|| {
            things.push(Thing {
                item: root,
                home: item.owner,
            });
            ThingId::new(things.len() - 1)
        });
        *part = Some(thing);
    }
    (things, thing_of)
}

fn uses(program: &Program, thing_of: &[Option<ThingId>]) -> Vec<Use> {
    let is_wrapper = |id: ItemId| program.wrappers.contains_key(&id);
    let mut uses = Vec::new();
    for (index, reference) in program.references.iter().enumerate() {
        if reference.test || reference.foreign_macro || reference.holder.is_some_and(is_wrapper) {
            continue;
        }
        let from = reference.holder.and_then(|holder| thing_of[holder.index()]);
        let through = Some(reference.item).filter(|&item| is_wrapper(item));
        for (item, copies) in behind(program, reference) {
            if thing_of[item.index()].is_some() {
                uses.push(Use {
                    reference: index,
                    user: from,
                    item,
                    through,
                    copies,
                });
            }
        }
    }
    uses
}

fn behind(program: &Program, reference: &Reference) -> Vec<(ItemId, bool)> {
    let mut used = Vec::new();
    let mut at = reference.item;
    for _ in 0..256 {
        match program.wrappers.get(&at) {
            Some(Wrapper::Forwarder { target, fields }) => {
                used.extend(fields.iter().map(|&field| (field, true)));
                at = *target;
            }
            Some(Wrapper::Accessor { lent, copied, .. }) => {
                used.extend(lent.iter().map(|&field| (field, reference.copies)));
                used.extend(copied.iter().map(|&field| (field, true)));
                return used;
            }
            None => break,
        }
    }
    let direct = at == reference.item;
    used.push((at, direct && reference.copies));
    used
}

pub fn circles(edges: &[Vec<usize>]) -> Vec<Vec<usize>> {
    const UNSEEN: usize = usize::MAX;
    let count = edges.len();
    let mut index = vec![UNSEEN; count];
    let mut low = vec![0; count];
    let mut on_stack = vec![false; count];
    let mut stack = Vec::new();
    let mut next = 0;
    let mut found = Vec::new();
    for start in 0..count {
        if index[start] != UNSEEN {
            continue;
        }
        let mut work = vec![(start, 0)];
        index[start] = next;
        low[start] = next;
        next += 1;
        stack.push(start);
        on_stack[start] = true;
        while let Some(&mut (node, ref mut edge)) = work.last_mut() {
            if let Some(&to) = edges[node].get(*edge) {
                *edge += 1;
                if index[to] == UNSEEN {
                    index[to] = next;
                    low[to] = next;
                    next += 1;
                    stack.push(to);
                    on_stack[to] = true;
                    work.push((to, 0));
                } else if on_stack[to] {
                    low[node] = low[node].min(index[to]);
                }
                continue;
            }
            work.pop();
            if let Some(&(parent, _)) = work.last() {
                low[parent] = low[parent].min(low[node]);
            }
            if low[node] == index[node] {
                let mut component = Vec::new();
                while let Some(member) = stack.pop() {
                    on_stack[member] = false;
                    component.push(member);
                    if member == node {
                        break;
                    }
                }
                if component.len() > 1 {
                    component.sort_unstable();
                    found.push(component);
                }
            }
        }
    }
    found.sort();
    found
}

impl ThingId {
    fn new(index: usize) -> ThingId {
        ThingId(u32::try_from(index).unwrap_or(u32::MAX))
    }

    pub fn index(self) -> usize {
        self.0 as usize
    }
}

impl TangleId {
    fn new(index: usize) -> TangleId {
        TangleId(u32::try_from(index).unwrap_or(u32::MAX))
    }

    pub fn index(self) -> usize {
        self.0 as usize
    }
}
