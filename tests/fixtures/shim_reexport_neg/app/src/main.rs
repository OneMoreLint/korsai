use facade::Error;
use prelude::Compression;

fn report(error: &Error) -> u32 {
    error.line
}

fn main() {
    let compression = Compression::new(1);
    match facade::parse("7") {
        Ok(value) => println!("{value} {}", compression.level()),
        Err(error) => println!("{}", report(&error)),
    }
}
