#[derive(Default)]
pub struct Repo {
    rows: Vec<u32>,
}

impl Repo {
    pub fn get(&self, index: usize) -> Option<&u32> {
        self.rows.get(index)
    }

    pub fn put(&mut self, row: u32) {
        self.rows.push(row);
    }

    pub fn count(&self) -> usize {
        self.rows.len()
    }
}

pub struct Store(Repo);

impl Store {
    pub fn new(repo: Repo) -> Self {
        Store(repo)
    }

    pub fn get(&self, index: usize) -> Option<&u32> {
        self.0.get(index)
    }

    pub fn put(&mut self, row: u32) {
        self.0.put(row);
    }

    pub fn count(&self) -> usize {
        self.0.count()
    }
}
