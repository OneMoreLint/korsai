use facade::Error;
use prelude::{Compression, DEFAULT_LEVEL};

fn report(error: &Error) -> u32 {
    error.line
}

fn main() {
    let compression = Compression::new(DEFAULT_LEVEL);
    match facade::parse("7") {
        Ok(value) => println!("{value} {}", compression.level()),
        Err(error) => println!("{}", report(&error)),
    }
}
