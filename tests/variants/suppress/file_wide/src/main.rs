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

// korsai-ignore-file[unwired-code]: v1 clients link these by name
