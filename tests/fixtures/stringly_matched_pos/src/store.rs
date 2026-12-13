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

fn probe(name: &str) -> Result<u32, StoreError> {
    open(name)
}

fn lookup(name: &str) -> Result<u32, String> {
    name.parse().map_err(|_| format!("no entry {name}"))
}

fn find(name: &str) -> Result<u32, String> {
    lookup(name)
}

fn resolve(name: &str) -> Result<u32, String> {
    lookup(name)
}

pub fn open_again(name: &str) -> Result<u32, StoreError> {
    match open(name) {
        Err(e) if e.to_string().starts_with("busy") => open(name),
        other => other,
    }
}

pub fn is_busy(name: &str) -> bool {
    if let Err(e) = probe(name) {
        return e.to_string().contains("busy");
    }
    false
}

#[derive(Debug)]
pub enum Kind {
    Empty,
    Loud,
    Quiet,
}

pub fn lookup_kind(name: &str) -> Result<u32, Kind> {
    match lookup(name) {
        Ok(value) => Ok(value),
        Err(e) => match e.as_str() {
            "no entry " => Err(Kind::Empty),
            _ => Err(Kind::Quiet),
        },
    }
}

pub fn lookup_loud(name: &str) -> Result<u32, Kind> {
    find(name).map_err(|e| if e.ends_with('!') { Kind::Loud } else { Kind::Quiet })
}

pub fn lookup_gone(name: &str) -> Result<u32, Kind> {
    if let Err(e) = resolve(name) {
        if e == "gone" {
            return Err(Kind::Empty);
        }
        return Err(Kind::Quiet);
    }
    Ok(0)
}
