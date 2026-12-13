pub struct Q {
    bits: u8,
    items: Vec<u32>,
    name: String,
}

impl Q {
    pub fn new() -> Q {
        Q { bits: 1, items: Vec::new(), name: String::new() }
    }

    pub fn bits(&self) -> u8 {
        self.bits
    }

    pub fn len(&self) -> usize {
        self.items.len()
    }

    pub fn count(&self) -> usize {
        self.items.len()
    }

    pub fn push(&mut self, value: u32) {
        self.items.push(value);
    }

    pub fn add(&mut self, value: u32) {
        self.items.push(value)
    }

    pub fn name(&self) -> &str {
        self.name.as_str()
    }

    pub fn label(&self) -> &str {
        self.name.as_str()
    }
}

pub mod east {
    pub fn total(q: &super::Q) -> usize {
        q.count()
    }
}

pub mod west {
    pub fn total(q: &super::Q) -> usize {
        q.count()
    }
}

pub struct R {
    items: Vec<u32>,
}

impl R {
    pub fn len(&self) -> usize {
        self.items.len()
    }

    pub fn count(&self) -> usize {
        self.items.len()
    }
}
