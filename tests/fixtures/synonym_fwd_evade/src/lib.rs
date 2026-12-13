pub struct Q {
    bits: u8,
    items: Vec<u32>,
}

impl Q {
    pub fn new() -> Q {
        Q { bits: 1, items: Vec::new() }
    }

    pub fn bits(&self) -> u8 {
        self.bits
    }

    pub fn direct_bits(&self) -> u8 {
        self.bits()
    }

    pub fn cloned_bits(&self) -> u8 {
        self.bits().clone()
    }

    pub fn cast_bits(&self) -> u8 {
        self.bits() as u8
    }

    pub fn offset_bits(&self) -> u8 {
        self.bits() + 0
    }

    pub fn push(&mut self, value: u32) {
        self.items.push(value);
    }

    pub fn push_copy(&mut self, value: u32) {
        self.items.push(value.clone());
    }
}
