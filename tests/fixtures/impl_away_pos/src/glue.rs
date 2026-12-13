use crate::state::State;
use crate::step::Step;

impl Step for State {
    fn step(&mut self) -> u32 {
        self.advance()
    }
}
