fn main() {
    println!("{}", used());
}

fn used() -> u32 {
    0
}

#[allow(dead_code)]
fn unused() -> u32 { // korsai-ignore[unwired-code]: looked up by symbol name
    1
}
