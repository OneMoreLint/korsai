fn main() {
    let mut engine = core_lib::Engine::new();
    let report = engine.run(3);
    println!("{engine} {report:?} {}", core_lib::stride(2));
}
