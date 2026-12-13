#[test]
fn boosts_a_sample() {
    let state = fixtures::sample_state();
    assert_eq!(core_lib::model::boosted(&state), 6);
}
