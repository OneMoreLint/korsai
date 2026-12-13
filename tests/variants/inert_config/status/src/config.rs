use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Config {
    pub host: String,
    pub port: u16,
    /// Added for retries; nothing uses it yet.
    pub retry_backoff_ms: u64,
    pub verbose_logging: bool,
    /// Written by `main`, never read.
    pub timeout_secs: u64,
    #[serde(default)]
    pub database: DatabaseConfig,
    #[serde(skip)]
    pub cache: Vec<String>,
    #[serde(flatten)]
    pub extra: Extra,
    #[allow(dead_code, reason = "kept so old config files still parse")]
    pub legacy_mode: bool,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct DatabaseConfig {
    pub url: String,
    pub pool_size: u32,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Extra {
    pub region: String,
}

/// Derives `Deserialize` but is never deserialized: `unwired-code` territory.
#[derive(Debug, Default, Deserialize)]
pub struct Unloaded {
    pub knob: u32,
}

pub fn load(text: &str) -> Result<Config, serde_json::Error> {
    serde_json::from_str(text)
}

/// The service's status as its API reports it. A client crate deserializes it; this one only
/// writes it, so every field of the config inside reaches the output.
#[derive(Debug, Serialize, Deserialize)]
pub struct Status {
    pub uptime_secs: u64,
    pub config: Config,
}

pub fn show(config: &Config) -> String {
    let status = Status { uptime_secs: 0, config: config.clone() };
    serde_json::to_string_pretty(&status).unwrap_or_default()
}

pub fn unloaded() -> Unloaded {
    Unloaded::default()
}

#[cfg(test)]
mod tests {
    #[test]
    fn reads_verbose_logging() {
        let config = super::load(r#"{"host":"h","port":1,"retry_backoff_ms":0,"verbose_logging":true,"timeout_secs":0,"region":"eu","legacy_mode":false}"#).unwrap();
        assert!(config.verbose_logging);
    }
}
