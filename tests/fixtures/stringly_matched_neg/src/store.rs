use std::fmt;

#[derive(Debug)]
pub enum StoreError {
    Missing(String),
    Busy,
}

impl fmt::Display for StoreError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            StoreError::Missing(name) => write!(f, "missing {name}"),
            StoreError::Busy => f.write_str("busy"),
        }
    }
}

impl std::error::Error for StoreError {}

pub fn open(name: &str) -> Result<u32, StoreError> {
    if name.is_empty() {
        return Err(StoreError::Busy);
    }
    name.parse()
        .map_err(|_| StoreError::Missing(name.to_owned()))
}

fn lookup(name: &str) -> Result<u32, String> {
    name.parse().map_err(|_| format!("no entry {name}"))
}

pub fn open_again(name: &str) -> Result<u32, StoreError> {
    match open(name) {
        Err(e) if matches!(e, StoreError::Busy) => open(name),
        other => other,
    }
}

pub fn temporary(name: &str) -> bool {
    match open(name) {
        Err(StoreError::Missing(missing)) => missing.contains("tmp"),
        _ => false,
    }
}

pub fn open_logged(name: &str) -> Result<u32, StoreError> {
    open(name).inspect_err(|e| eprintln!("open {name}: {e}"))
}

pub fn parse_kind(text: &str) -> Result<u8, std::num::ParseIntError> {
    match text.parse::<u8>() {
        Err(e) if e.to_string().contains("empty") => Ok(0),
        other => other,
    }
}

pub fn lookup_len(name: &str) -> usize {
    lookup(name).map_or_else(|e| e.len(), |_| 0)
}

#[cfg(test)]
mod tests {
    #[test]
    fn busy_text() {
        assert!(super::open("").unwrap_err().to_string().contains("busy"));
        assert_eq!(super::lookup("x").unwrap_err(), "no entry x");
    }
}
