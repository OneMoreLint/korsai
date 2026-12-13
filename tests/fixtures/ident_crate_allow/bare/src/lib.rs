#![allow(dead_code)]
//! A bare crate-root allow hides every unused item below: reported once, at the attribute.

mod inner {
    #![allow(dead_code)]

    // Covered by its own module-level allow, not by the crate root: justified, not counted.
    fn module_level() -> u32 {
        0
    }
}

pub fn entry() -> u32 {
    used()
}

fn used() -> u32 {
    1
}

fn dead_00() -> u32 {
    0
}

fn dead_01() -> u32 {
    1
}

fn dead_02() -> u32 {
    2
}

fn dead_03() -> u32 {
    3
}

fn dead_04() -> u32 {
    4
}

fn dead_05() -> u32 {
    5
}

fn dead_06() -> u32 {
    6
}

fn dead_07() -> u32 {
    7
}

fn dead_08() -> u32 {
    8
}

fn dead_09() -> u32 {
    9
}

fn dead_10() -> u32 {
    10
}

fn dead_11() -> u32 {
    11
}
