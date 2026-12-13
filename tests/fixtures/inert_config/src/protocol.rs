use serde::Deserialize;

/// A message from a remote API: unread fields document the format.
#[derive(Debug, Deserialize)]
pub struct Quote {
    pub price: f64,
    pub venue: String,
}

/// Limits read from a TOML file: a setting even without a config-like name.
#[derive(Debug, Deserialize)]
pub struct Limits {
    pub max_items: usize,
    pub max_bytes: usize,
}

pub fn price(body: &str) -> Option<f64> {
    serde_json::from_str::<Quote>(body).ok().map(|quote| quote.price)
}

pub fn max_items(text: &str) -> Option<usize> {
    toml::from_str::<Limits>(text).ok().map(|limits| limits.max_items)
}
