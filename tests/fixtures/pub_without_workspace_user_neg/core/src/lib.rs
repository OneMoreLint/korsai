use std::fmt;

pub struct Engine {
    ticks: u32,
}

#[derive(Debug)]
pub struct Report {
    pub ticks: Ticks,
}

#[derive(Debug)]
pub struct Ticks {
    pub count: u32,
}

impl Engine {
    pub fn new() -> Engine {
        Engine { ticks: 0 }
    }

    pub fn run(&mut self, steps: u32) -> Report {
        self.ticks += steps;
        Report {
            ticks: Ticks { count: self.ticks },
        }
    }

    pub fn limit() -> u32 {
        LIMIT
    }
}

pub const LIMIT: u32 = 10;

impl fmt::Display for Engine {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}", self.ticks)
    }
}

mod steps {
    pub struct Step {
        pub size: u32,
    }

    pub fn doubled(step: &Step) -> u32 {
        step.size * 2
    }
}

pub fn stride(size: u32) -> u32 {
    steps::doubled(&steps::Step { size })
}
