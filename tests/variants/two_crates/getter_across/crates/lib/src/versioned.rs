pub struct Versioned<T> {
    value: T,
    version: u32,
}

impl<T> Versioned<T> {
    pub fn new(value: T) -> Versioned<T> {
        Versioned { value, version: 0 }
    }

    pub fn value(&self) -> &T {
        &self.value
    }

    pub fn bump(&mut self) {
        self.version += 1;
    }
}
