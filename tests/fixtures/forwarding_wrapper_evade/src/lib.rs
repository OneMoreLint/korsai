pub struct Ids(Vec<u32>);

impl Ids {
    pub fn len(&self) -> usize {
        self.0.len()
    }

    pub fn get(&self, index: usize) -> Option<&u32> {
        self.0.get(index.clone())
    }

    pub fn is_empty(&self) -> bool {
        self.0.len() == 0
    }

    pub fn ends(&self) -> (Option<&u32>, Option<&u32>) {
        (self.0.first(), self.0.last())
    }
}

impl From<Vec<u32>> for Ids {
    fn from(ids: Vec<u32>) -> Self {
        Ids(ids)
    }
}

pub fn run() -> usize {
    let ids = Ids::from(vec![1]);
    let (first, _) = ids.ends();
    ids.len() + usize::from(ids.is_empty()) + usize::from(first.is_some()) + usize::from(ids.get(0).is_some())
}
