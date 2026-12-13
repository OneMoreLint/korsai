use std::ops::Deref;

pub struct Inner {
    pub count: u32,
}

pub struct Q {
    pub(crate) tag: u32,
    limit: usize,
    inner: Inner,
}

impl Q {
    pub fn new() -> Q {
        Q { tag: 0, limit: 8, inner: Inner { count: 3 } }
    }

    pub fn tag(&self) -> u32 {
        self.tag
    }

    pub fn limit(&self) -> usize {
        self.limit
    }

    pub fn count(&self) -> u32 {
        self.inner.count
    }
}

impl Deref for Q {
    type Target = Inner;

    fn deref(&self) -> &Inner {
        &self.inner
    }
}
