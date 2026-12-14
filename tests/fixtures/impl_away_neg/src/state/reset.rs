//! A file of `State`'s own module tree: it sees the private `count`, as `state.rs` does.

impl super::State {
    pub fn reset(&mut self) {
        self.count = 0;
    }
}
