pub struct Q {
    name: String,
    tag: u32,
}

impl Q {
    pub fn new() -> Q {
        Q { name: String::new(), tag: 0 }
    }

    pub fn name(&self) -> String {
        self.name.clone()
    }

    pub fn label(&self) -> String {
        return self.name.clone();
    }

    pub fn tag(&self) -> u32 {
        self.tag
    }

    pub fn tag_value(&self) -> u32 {
        let tag = self.tag;
        tag
    }
}
