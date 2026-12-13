pub struct State {
    pub level: u32,
}

#[cfg(feature = "extra")]
pub fn boosted(state: &State) -> u32 {
    state.level * 2
}

#[cfg(test)]
fn sample() -> State {
    State { level: 7 }
}

#[cfg(test)]
mod tests {
    #[test]
    fn boosts() {
        assert_eq!(super::boosted(&super::sample()), 14);
    }
}
