pub struct State {
    pub level: u32,
}

#[cfg(test)]
pub fn sample() -> State {
    State { level: 7 }
}
