pub struct State {
    pub level: u32,
}

#[cfg(test)]
pub(crate) fn sample() -> State {
    State { level: 7 }
}
