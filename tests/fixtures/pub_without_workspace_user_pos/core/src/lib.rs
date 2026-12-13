pub struct Engine {
    ticks: u32,
}

impl Engine {
    pub fn new() -> Engine {
        Engine { ticks: 0 }
    }

    pub fn run(&mut self, steps: u32) -> u32 {
        for _ in 0..steps {
            self.advance();
        }
        scale(self.ticks)
    }

    pub fn advance(&mut self) {
        self.ticks += 1;
    }
}

pub fn scale(ticks: u32) -> u32 {
    ticks * 2
}
