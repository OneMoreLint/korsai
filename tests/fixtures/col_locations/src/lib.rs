use std::fmt;

#[derive(Debug)]
pub struct FetchError;

impl fmt::Display for FetchError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("fetch failed")
    }
}

impl std::error::Error for FetchError {}

fn fetch() -> Result<u32, FetchError> {
    Ok(1)
}

/// Documented, with attributes on the lines above: reported at its name.
#[inline]
#[must_use]
pub fn stringly() -> Result<u32, String> {
    Ok(1)
}

pub fn arm_dropped() -> u32 {
    match fetch() {
        Ok(value) => value,
        Err(_) => return Default::default(),
    }
}

pub fn chained() -> u32 {
    fetch()
        .map(|value| value + 1)
        .unwrap_or_default()
}

pub fn discarded_ok() {
    fetch().ok();
}

pub async fn blocking() -> usize {
    let size =   std::fs::read("data.bin").map_or(0, |bytes| bytes.len());
    size
}

#[allow(dead_code)]
enum Mode {
    Fast,
    /// Documented variant.
    Slow,
}

#[allow(dead_code)]
trait Shape {
    fn area(&self) -> u32;
}

pub struct Config {
    pub name: String,
    pub(crate) retries: u32,
}

pub struct Pair(pub u8, u16);

pub fn pair(config: &Config) -> (Pair, usize) {
    (Pair(1, 2), config.name.len() + config.retries as usize)
}

#[cfg(test)]
mod tests {
    #[test]
    fn waits() {
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
}
