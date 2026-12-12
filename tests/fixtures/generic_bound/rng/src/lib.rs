pub trait Random {
    fn a(&mut self) -> u32;
    fn b(&mut self) -> u32;
    fn c(&mut self) -> u32;
    fn d(&mut self) -> u32;
    fn e(&mut self) -> u32;
    fn f(&mut self) -> u32;
    fn g(&mut self) -> u32;
    fn h(&mut self) -> u32;
    fn i(&mut self) -> u32;
}

pub struct Lcg(pub u32);

impl Lcg {
    pub fn step(&mut self) -> u32 {
        self.0 = self.0.wrapping_mul(3).wrapping_add(1);
        self.0
    }
}

impl Random for Lcg {
    fn a(&mut self) -> u32 {
        self.step() ^ 0
    }
    fn b(&mut self) -> u32 {
        self.step() ^ 1
    }
    fn c(&mut self) -> u32 {
        self.step() ^ 2
    }
    fn d(&mut self) -> u32 {
        self.step() ^ 3
    }
    fn e(&mut self) -> u32 {
        self.step() ^ 4
    }
    fn f(&mut self) -> u32 {
        self.step() ^ 5
    }
    fn g(&mut self) -> u32 {
        self.step() ^ 6
    }
    fn h(&mut self) -> u32 {
        self.step() ^ 7
    }
    fn i(&mut self) -> u32 {
        self.step() ^ 8
    }
}
