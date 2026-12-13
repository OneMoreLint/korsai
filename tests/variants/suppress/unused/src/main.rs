fn main() {
    println!("{}", used());
}

// korsai-ignore[silent-error]: nothing is swallowed here
fn used() -> u32 {
    0
}

#[allow(dead_code)]
fn unused() -> u32 {
    1
}
