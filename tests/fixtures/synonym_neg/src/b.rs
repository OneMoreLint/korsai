pub struct B {
    len: usize,
}

impl B {
    pub fn new() -> B {
        B { len: 0 }
    }

    pub fn len(&self) -> usize {
        self.len
    }
}
