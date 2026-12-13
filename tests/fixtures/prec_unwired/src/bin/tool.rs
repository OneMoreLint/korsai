fn main() {
    let mut meter = prec_unwired::Meter::new();
    meter.add(1);
    println!("{meter} {}", prec_unwired::classify("x"));
}
