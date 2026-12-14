fn main() {
    println!("{}", fixme::run());
    fixme::engine::clean();
    // Builds the gauge field by field: making `level` private breaks this, so it goes back.
    let gauge = fixme::engine::Gauge { level: 2 };
    println!("{}", gauge.level());
    let meter = fixme::engine::Meter::new();
    println!("{} {}", meter.count(), meter.total());
}
