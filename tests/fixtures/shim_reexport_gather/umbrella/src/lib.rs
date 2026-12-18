//! Gathers the API of three packages: ten re-exports for one function of its own.

pub use alpha::{A1, A2, A3, A4};
pub use beta::{B1, B2, B3};
pub use gamma::{G1, G2, G3};

pub fn version() -> u32 {
    1
}
