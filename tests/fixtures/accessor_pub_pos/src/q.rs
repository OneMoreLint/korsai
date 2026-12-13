pub struct Q {
    pub bits: u8,
    pub(crate) tag: u32,
    limit: usize,
}

impl Q {
    pub fn new() -> Q {
        Q { bits: 1, tag: 0, limit: 8 }
    }

    pub fn bits(&self) -> u8 {
        self.bits
    }

    pub(crate) fn tag(&self) -> u32 {
        self.tag
    }

    pub fn full(&self) -> bool {
        self.tag as usize >= self.limit
    }
}
