mod kinds;
mod legacy;
mod socket;

// korsai: allow(silent-error) — nothing is swallowed here
fn main() {
    if let Some(mut stream) = socket::listen(4) {
        println!("{}", stream.accept());
    }
}

#[allow(dead_code)]
fn reported() -> u32 {
    1
}

// korsai: allow(unwired-code) — kept for the plugin ABI
#[allow(dead_code)]
fn allowed_above() -> u32 {
    2
}

#[allow(dead_code)]
fn allowed_inline() -> u32 { // korsai: allow(unwired-code) -- looked up by symbol name
    3
}

// korsai: allow(unwired-code)
#[allow(dead_code)]
fn missing_reason() -> u32 {
    4
}

// korsai: allow(no-such-rule): a typo
#[allow(dead_code)]
fn typo() -> u32 {
    5
}
