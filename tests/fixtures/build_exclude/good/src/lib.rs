pub fn used() -> u32 {
    unused_helper()
}

fn unused_helper() -> u32 {
    1
}

pub fn never_called() -> u32 {
    2
}
