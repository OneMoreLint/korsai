pub struct A {
    len: usize,
    bits: u8,
}

impl A {
    pub fn new() -> A {
        A { len: 0, bits: 0 }
    }

    pub fn len(&self) -> usize {
        self.len
    }

    pub fn bits(&self) -> u8 {
        self.bits
    }

    pub fn set_bits(&mut self, bits: u8) {
        self.bits = bits;
    }

    pub fn bits_mut(&mut self) -> &mut u8 {
        &mut self.bits
    }

    pub fn into_bits(self) -> u8 {
        self.bits
    }
}
