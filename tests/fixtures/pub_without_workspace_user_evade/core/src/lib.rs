mod inner;

pub use inner::scale;

pub struct Engine {
    ticks: u32,
}

impl Engine {
    pub fn new() -> Engine {
        Engine { ticks: 0 }
    }

    pub fn run(&mut self, steps: u32) -> u32 {
        self.ticks += steps;
        scale(self.ticks)
    }
}
