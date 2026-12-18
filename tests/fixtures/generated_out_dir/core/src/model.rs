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

pub struct Window {
    size: u32,
}

impl Window {
    pub fn new(size: u32) -> Window {
        Window { size }
    }

    pub fn size(&self) -> u32 {
        self.size
    }
}
