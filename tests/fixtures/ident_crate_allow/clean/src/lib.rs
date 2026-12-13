#![allow(unused)]
//! Bare crate-root allow, but nothing is unused: no finding.

pub fn entry() -> u32 {
    helper()
}

fn helper() -> u32 {
    1
}
