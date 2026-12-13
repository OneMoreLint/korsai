#![deny(warnings)]

use std::fmt;

#[deprecated]
pub fn old() -> u32 {
    1
}

#[allow(deprecated)]
pub fn entry() -> u32 {
    let unused = 2;
    old() + helper()
}

pub fn calls_deprecated() -> u32 {
    old()
}

fn helper() -> u32 {
    3
}

fn never_called() -> u32 {
    4
}
