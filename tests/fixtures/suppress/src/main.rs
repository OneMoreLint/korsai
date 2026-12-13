fn main() {
    println!("{}", used());
}

fn used() -> u32 {
    0
}

#[allow(dead_code)]
fn unused() -> u32 {
    1
}
