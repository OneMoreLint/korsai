fn main() {
    println!("{}", used());
}

fn used() -> u32 {
    0
}

// korsai-ignore[unwired-code, no-such-rule]: a typo
#[allow(dead_code)]
fn unused() -> u32 {
    1
}
