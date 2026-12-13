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

    #[cfg(feature = "test-support")]
    pub fn replace_state(&mut self, state: State) {
        self.state = state;
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn keeps_the_level() {
        let state = crate::model::sample();
        assert_eq!(state.level, 7);
    }
}
