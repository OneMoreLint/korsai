pub use core_lib::model::Error;

pub fn parse(input: &str) -> Result<u8, Error> {
    input.parse().map_err(|_| Error { line: 1 })
}
