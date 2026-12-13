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

pub fn is_busy(name: &str) -> bool {
    let result = open(name);
    match result {
        Err(e) => {
            let text = e.to_string();
            text.contains("busy")
        }
        Ok(_) => false,
    }
}

async fn fetch(name: &str) -> Result<u32, StoreError> {
    open(name)
}

pub async fn fetch_quiet(name: &str) -> Result<u32, StoreError> {
    let Err(e) = fetch(name).await else {
        return Ok(1);
    };
    let message = e.to_string();
    match message.trim() {
        "busy" => Ok(0),
        _ => Err(e),
    }
}

pub struct Gone;

pub fn lookup_or(name: &str) -> Result<u32, Gone> {
    let found = lookup(name);
    found.or_else(|e| if e.to_lowercase().starts_with("no entry") { Ok(0) } else { Err(Gone) })
}
