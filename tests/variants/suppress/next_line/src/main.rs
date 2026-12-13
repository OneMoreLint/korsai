fn main() {
    println!("{}", used());
}

fn used() -> u32 {
    0
}

// korsai-ignore[unwired-code]: kept for the plugin ABI

/// Looked up by name.
#[allow(dead_code)]
fn unused() -> u32 {
    1
}
