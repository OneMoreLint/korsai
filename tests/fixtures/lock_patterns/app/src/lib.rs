//! Struct patterns around a lock: `_` and `..` take nothing out of the struct, a binding does.

use std::sync::Mutex;

pub struct Skipped(u32, Mutex<u32>);

impl Skipped {
    pub fn bump(&self, at: &[u32]) -> u32 {
        let mut count = self.1.lock().expect("skipped");
        *count = count.saturating_add(1);
        drop(count);
        at[self.0 as usize]
    }

    pub fn first(&self) -> u32 {
        let Self(first, _) = self;
        *first
    }

    pub fn rest(&self) -> u32 {
        let Self(first, ..) = self;
        *first
    }
}

pub struct Named {
    count: Mutex<u32>,
    cap: u32,
}

impl Named {
    pub fn bump(&self, at: &[u32]) -> u32 {
        let mut count = self.count.lock().expect("named");
        *count = count.saturating_add(1);
        drop(count);
        at[self.cap as usize]
    }

    pub fn cap(&self) -> u32 {
        let Self { count: _, cap } = self;
        *cap
    }
}

pub struct Bound(u32, Mutex<u32>);

impl Bound {
    pub fn bump(&self, at: &[u32]) -> u32 {
        let mut count = self.1.lock().expect("bound");
        *count = count.saturating_add(1);
        drop(count);
        at[self.0 as usize]
    }

    pub fn lock_of(&self) -> &Mutex<u32> {
        let Self(.., lock) = self;
        lock
    }
}

pub struct BoundNamed {
    count: Mutex<u32>,
    cap: u32,
}

impl BoundNamed {
    pub fn bump(&self, at: &[u32]) -> u32 {
        let mut count = self.count.lock().expect("bound named");
        *count = count.saturating_add(1);
        drop(count);
        at[self.cap as usize]
    }

    pub fn lock_of(&self) -> &Mutex<u32> {
        let Self { count, .. } = self;
        count
    }
}
