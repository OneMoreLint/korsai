pub use core_lib::model::Error;

pub type Wrapped = core_lib::model::Boxed<u8>;

#[doc(hidden)]
pub use core_lib::model::Hidden;

pub mod __private {
    pub use core_lib::model::Support;
}

pub fn parse(input: &str) -> Result<u8, Error> {
    input.parse().map_err(|_| Error { line: 1 })
}
