pub mod engine;

pub fn run() -> u32 {
    engine::scale(2) + engine::Gauge::new().level()
}
