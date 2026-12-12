pub struct Queue {
    pub(crate) items: Vec<u32>,
    pub(crate) spare: Vec<u32>,
    limit: usize,
}

impl Queue {
    pub fn new(limit: usize) -> Self {
        Self { items: Vec::new(), spare: Vec::new(), limit }
    }

    pub fn full(&self) -> bool {
        self.items.len() + self.spare.len() >= self.limit
    }
}
