pub struct Q {
    bits: u8,
    name: String,
}

impl Q {
    pub fn new() -> Q {
        Q { bits: 1, name: String::new() }
    }

    pub fn bits(&self) -> u8 {
        self.bits
    }

    pub fn direct_bits(&self) -> u8 {
        self.bits
    }

    pub fn name(&self) -> &str {
        &self.name
    }

    pub fn label(&self) -> &str {
        &self.name
    }

    pub fn title(&self) -> &str {
        self.name.as_str()
    }
}
