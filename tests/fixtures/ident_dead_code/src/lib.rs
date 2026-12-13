//! How `dead_code` suppression is classified.

mod flat;

pub fn entry() -> u32 {
    flat::used()
}

/// Bare item-level allow: still reported, as suppressed.
#[allow(dead_code)]
fn bare_allow() -> u32 {
    1
}

/// Bare item-level expect: reported like a bare allow.
#[expect(dead_code)]
fn bare_expect() -> u32 {
    2
}

/// Allow with a reason: justified.
#[allow(dead_code, reason = "kept for the upcoming wire format")]
fn with_reason() -> u32 {
    3
}

/// Platform-gated allow through `cfg_attr`: justified.
#[cfg_attr(not(windows), allow(dead_code))]
fn windows_only_helper() -> u32 {
    4
}

#[cfg(windows)]
pub fn on_windows() -> u32 {
    windows_only_helper()
}

/// Bare allow on an impl block covers its methods: reported.
struct Engine;

#[allow(dead_code)]
impl Engine {
    fn idle(&self) -> u32 {
        5
    }
}

/// Nothing suppresses it: reported as never referenced.
fn plain_dead() -> u32 {
    6
}
