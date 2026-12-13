use std::ops::{Index, RangeFull};

use dep::Codec;

pub fn load(bytes: &[u8]) -> u8 {
    dep::first(bytes)
}

pub fn parse(text: &str) -> u32 {
    digits(text)
}

fn digits(text: &str) -> u32 {
    text.parse().unwrap()
}

struct Wire;

impl Codec for Wire {
    fn decode(bytes: &[u8]) -> u8 {
        *bytes.first().expect("a byte")
    }
}

pub fn read(bytes: &[u8]) -> u8 {
    Wire::decode(bytes)
}

struct Grid(Vec<u8>);

impl Index<usize> for Grid {
    type Output = u8;

    fn index(&self, at: usize) -> &u8 {
        &self.0[at]
    }
}

pub fn corner(cells: Vec<u8>) -> u8 {
    let grid = Grid(cells);
    grid[0]
}

pub fn mode(code: u8) -> &'static str {
    match code {
        0 => "off",
        1 => "on",
        _ => fail(),
    }
}

fn fail() -> ! {
    unreachable!("codes are checked upstream")
}

pub fn bounded(level: u8) -> u8 {
    assert!(level < 16, "a level fits in four bits");
    level
}

struct Rows(Vec<u8>);

impl Index<RangeFull> for Rows {
    type Output = [u8];

    fn index(&self, _: RangeFull) -> &[u8] {
        &self.0[1..]
    }
}

pub fn tail(cells: Vec<u8>) -> usize {
    Rows(cells)[..].len()
}
