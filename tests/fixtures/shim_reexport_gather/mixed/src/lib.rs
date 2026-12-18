pub mod prelude {
    pub use alpha::A1;
    pub use beta::B1;
}

pub mod testing_prelude {
    pub use gamma::G1;
}

pub mod compat {
    pub use alpha::A2;
}

pub fn first() -> u32 {
    1
}

pub fn second() -> u32 {
    2
}
