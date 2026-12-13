use crate::state::State;

pub trait Step {
    fn step(&self) -> u32;
}

impl Step for State {
    fn step(&self) -> u32 {
        self.total()
    }
}
