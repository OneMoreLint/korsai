use core_lib::engine::Engine;
use core_lib::model::State;

#[test]
fn replaces_the_state() {
    let mut engine = Engine::new();
    engine.replace_state(State { level: 3 });
    assert_eq!(engine.level(), 3);
}
