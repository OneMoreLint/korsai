pub const DEFAULT_LEVEL: u8 = 1;

pub struct Compression {
    level: u8,
}

impl Compression {
    pub fn new(level: u8) -> Compression {
        Compression { level }
    }

    pub fn level(&self) -> u8 {
        self.level
    }
}

#[derive(Debug)]
pub struct Error {
    pub line: u32,
}

pub struct Boxed<T>(pub T);

pub struct Hidden;

pub struct Support;
