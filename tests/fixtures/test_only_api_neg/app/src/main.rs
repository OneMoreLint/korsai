fn main() {
    let state = core_lib::model::State { level: 1 };
    println!("{}", core_lib::model::boosted(&state));
}
