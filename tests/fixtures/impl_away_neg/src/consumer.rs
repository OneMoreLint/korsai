use std::fmt;

use crate::state::State;
use crate::step::Step;

impl fmt::Display for State {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}", self.total())
    }
}

impl Step for u32 {
    fn step(&self) -> u32 {
        *self + 1
    }
}

pub fn report(state: &State) -> String {
    format!("{state} {}", 2u32.step())
}
