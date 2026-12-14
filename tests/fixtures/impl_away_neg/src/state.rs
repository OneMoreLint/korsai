mod reset;

pub struct State {
    count: u32,
}

impl State {
    pub fn new() -> State {
        State { count: 0 }
    }

    pub fn total(&self) -> u32 {
        self.count + 1
    }
}

#[cfg(feature = "extra")]
impl State {
    pub fn doubled(&self) -> u32 {
        self.count * 2
    }
}

#[cfg(test)]
mod tests {
    use super::State;

    impl State {
        fn probe(&self) -> u32 {
            self.count
        }
    }

    #[test]
    fn probes() {
        assert_eq!(State::new().probe(), 0);
    }
}
