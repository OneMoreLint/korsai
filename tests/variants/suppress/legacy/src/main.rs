fn main() {
    println!("{}", used());
}

fn used() -> u32 {
    0
}

// korsai: allow(unwired-code) — kept for the plugin ABI
#[allow(dead_code)]
fn unused() -> u32 {
    1
}
