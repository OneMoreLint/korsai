pub fn shared() -> u32 {
    1
}

#[cfg(feature = "runtime")]
pub fn runtime_only_unused() -> u32 {
    2
}

#[cfg(not(feature = "runtime"))]
pub fn build_only_unused() -> u32 {
    3
}
