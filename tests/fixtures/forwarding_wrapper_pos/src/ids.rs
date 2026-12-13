pub struct Ids(Vec<u32>);

impl Ids {
    pub fn len(&self) -> usize {
        self.0.len()
    }

    pub fn push(&mut self, id: u32) {
        self.0.push(id);
    }
}

impl From<Vec<u32>> for Ids {
    fn from(ids: Vec<u32>) -> Self {
        Ids(ids)
    }
}

pub struct Name(pub String);

impl Name {
    pub fn len(&self) -> usize {
        self.0.len()
    }
}
