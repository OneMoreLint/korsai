pub struct State {
    count: u32,
}

impl State {
    pub fn new() -> State {
        State { count: 0 }
    }

    pub fn bump(&mut self) {
        self.count += 1;
    }

    pub fn total(&self) -> u32 {
        self.count + 1
    }
}
