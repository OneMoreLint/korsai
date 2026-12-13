impl super::state::State {
    pub fn advance(&mut self) -> u32 {
        self.bump();
        self.total()
    }
}
