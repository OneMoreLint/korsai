pub struct Q {
    pub name: String,
    pub bits: u8,
    pub items: Vec<u32>,
}

impl Q {
    pub fn new() -> Q {
        Q { name: String::new(), bits: 1, items: Vec::new() }
    }

    pub fn name(&self) -> String {
        self.name.clone()
    }

    pub fn bits(&self) -> u8 {
        return self.bits;
    }

    pub fn items(&self) -> &[u32] {
        &self.items
    }

    pub fn set_bits(&mut self, bits: u8) {
        self.bits = bits;
    }
}
