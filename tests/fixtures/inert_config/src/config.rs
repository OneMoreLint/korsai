use serde::Deserialize;

#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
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

#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
pub struct DatabaseConfig {
    pub url: String,
    pub pool_size: u32,
}

#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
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
