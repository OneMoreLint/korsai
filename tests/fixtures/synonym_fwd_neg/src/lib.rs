#[derive(Default)]
pub struct A {
    items: Vec<u32>,
}

#[derive(Default)]
pub struct B {
    items: Vec<u32>,
}

impl A {
    pub fn len(&self) -> usize {
        self.items.len()
    }

    pub fn diff(&self, x: u32, y: u32) -> u32 {
        x.wrapping_sub(y).wrapping_add(self.items.len() as u32)
    }

    pub fn sub(&self, x: u32, y: u32) -> u32 {
        self.diff(x, y)
    }

    pub fn rsub(&self, x: u32, y: u32) -> u32 {
        self.diff(y, x)
    }
}

impl B {
    pub fn len(&self) -> usize {
        self.items.len()
    }
}

pub fn count_bytes(values: &Vec<u8>) -> usize {
    values.len()
}

pub fn count_words(values: &Vec<u16>) -> usize {
    values.len()
}

pub fn make_a() -> A {
    Default::default()
}

pub fn make_b() -> B {
    Default::default()
}

pub fn four() -> [u8; 4] {
    Default::default()
}

pub fn eight() -> [u8; 8] {
    Default::default()
}

pub trait Left {}

pub trait Right {}

pub fn run<T: ?Sized>(_value: &T) -> usize {
    0
}

pub fn run_left(value: &dyn Left) -> usize {
    run(value)
}

pub fn run_right(value: &dyn Right) -> usize {
    run(value)
}

pub fn tick() -> u64 {
    7
}

impl A {
    pub fn now() -> u64 {
        tick()
    }
}

impl B {
    pub fn now() -> u64 {
        tick()
    }
}
