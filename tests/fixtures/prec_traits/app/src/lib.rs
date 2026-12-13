use base::Tag;
use bevy_tasks::{ComputeTaskPool, IoTaskPool};

/// An extension trait: the orphan rule forbids an inherent impl on `Tag`.
trait TagExt {
    fn doubled(&self) -> u32;
}

impl TagExt for Tag {
    fn doubled(&self) -> u32 {
        self.0 * 2
    }
}

trait DataValue {}

impl DataValue for u8 {}

struct Wrapper<V>(V);

/// One impl over a type parameter covers many types.
trait Codec {
    fn encode(&self) -> u32;
}

impl<V: DataValue> Codec for Wrapper<V> {
    fn encode(&self) -> u32 {
        0
    }
}

/// A concrete local type with one impl is still a single-implementation trait.
trait Lonely {
    fn lonely(&self) -> u32;
}

struct Local;

impl Lonely for Local {
    fn lonely(&self) -> u32 {
        1
    }
}

pub fn io_pool(path: String) {
    drop(IoTaskPool::get().spawn(async move { std::fs::read_to_string(&path).map(|s| s.len()).unwrap_or(0) }));
}

pub fn io_pool_variable(path: String) {
    let pool = IoTaskPool::get();
    drop(pool.spawn(async move { std::fs::read(&path).map(|s| s.len()).unwrap_or(0) }));
}

pub fn compute_pool(path: String) {
    drop(ComputeTaskPool::get().spawn(async move { std::fs::read_to_string(&path).map(|s| s.len()).unwrap_or(0) }));
}

pub fn entry() -> u32 {
    Tag(1).doubled() + Wrapper(0u8).encode() + Local.lonely()
}
