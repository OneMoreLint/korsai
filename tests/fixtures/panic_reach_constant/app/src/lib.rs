use std::cell::Cell;
use std::net::{Ipv4Addr, SocketAddr};
use std::num::NonZeroU32;

const DEFAULTS: &str = "8080";
const LIMIT: u32 = 5;

pub struct Port(pub u16);

impl std::str::FromStr for Port {
    type Err = std::num::ParseIntError;

    fn from_str(text: &str) -> Result<Self, Self::Err> {
        text.parse().map(Port)
    }
}

// The same input on every run, through functions that are not `const fn`: not reported.

pub fn parse_literal() -> Ipv4Addr {
    "127.0.0.1".parse().unwrap()
}

pub fn parse_with_built_message() -> SocketAddr {
    "0.0.0.0:80"
        .parse::<SocketAddr>()
        .expect(&format!("listen on port {}", 80))
}

pub fn parse_const() -> Port {
    DEFAULTS.parse().unwrap()
}

pub fn convert_arithmetic() -> u8 {
    u8::try_from(LIMIT * 2).unwrap()
}

pub fn convert_local() -> u8 {
    let wide = 300u32 - 100;
    let narrow: u8 = wide.try_into().unwrap();
    narrow
}

pub fn vec_of_literals() -> String {
    String::from_utf8(vec![104, 105]).unwrap()
}

pub fn macro_literal() -> u32 {
    concat!("1", "2").parse().unwrap()
}

pub fn modeled_pure() -> u32 {
    dep::parse(DEFAULTS).unwrap()
}

// Only `const fn`s compute the input: reported, with the fix to compute it in a constant.

pub fn const_unwrap() -> NonZeroU32 {
    NonZeroU32::new(LIMIT).unwrap()
}

pub fn const_local() -> NonZeroU32 {
    let three = 3;
    NonZeroU32::new(three).expect("three is not zero")
}

pub fn const_split() -> (&'static str, &'static str) {
    DEFAULTS.split_at(2)
}

// A constant that is itself optional is left out of some build on purpose: reported as before,
// without a compile-time check that would refuse that build.

#[cfg(feature = "bundled")]
pub const BUNDLED: Option<&[u8]> = Some(b"bundle");
#[cfg(not(feature = "bundled"))]
pub const BUNDLED: Option<&[u8]> = None;

pub fn optional_constant() -> &'static [u8] {
    BUNDLED.expect("built without the bundle; enable the `bundled` feature")
}

// Input that can differ between runs: reported as before.

pub fn parameter(text: &str) -> u32 {
    text.parse().unwrap()
}

pub fn environment() -> String {
    std::env::var("HOME").unwrap()
}

pub fn file() -> String {
    std::fs::read_to_string("settings.toml").unwrap()
}

pub fn not_modeled() -> u32 {
    dep::lookup("PORT").unwrap()
}

pub fn mutable_local(extra: u32) -> NonZeroU32 {
    let mut count = 3;
    count += extra;
    NonZeroU32::new(count).unwrap()
}

pub fn interior_mutability(extra: u32) -> NonZeroU32 {
    let count = Cell::new(3);
    count.set(extra);
    NonZeroU32::new(count.get()).unwrap()
}

pub fn mixed(extra: u32) -> u8 {
    u8::try_from(LIMIT + extra).unwrap()
}
