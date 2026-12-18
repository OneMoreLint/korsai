pub fn parse(text: &str) -> Result<u32, ()> {
    text.parse().map_err(|_| ())
}

pub fn lookup(name: &str) -> Result<u32, ()> {
    std::env::var(name).map_err(|_| ())?.parse().map_err(|_| ())
}
