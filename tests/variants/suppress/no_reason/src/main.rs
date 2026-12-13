fn main() {
    println!("{}", used());
}

fn used() -> u32 {
    0
}

// korsai-ignore[unwired-code]
#[allow(dead_code)]
fn unused() -> u32 {
    1
}
