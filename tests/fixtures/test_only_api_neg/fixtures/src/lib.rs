use core_lib::model::State;

#[cfg(feature = "sample")]
pub fn sample_state() -> State {
    State { level: 3 }
}
