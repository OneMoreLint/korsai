use facade::Range;

fn main() {
    let range = Range::new(0, 10);
    println!("{} {}", range.clamp(12), facade::limit(11));
}
