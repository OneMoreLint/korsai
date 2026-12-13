use crate::model::State;

pub struct Engine {
    state: State,
}

impl Engine {
    pub fn new() -> Engine {
        Engine {
            state: State { level: 0 },
        }
    }

    pub fn level(&self) -> u32 {
        self.state.level
    }

    #[doc(hidden)]
    pub fn replace_state(&mut self, state: State) {
        self.state = state;
    }
}
