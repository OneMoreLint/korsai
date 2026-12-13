use serde::{Deserialize, Serialize};
use serde_json::Value;

/// Stored as JSON and edited from the UI: loaded from the store and saved back.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct NotifySettings {
    pub guard_actions: bool,
    /// Loaded and saved back, never read.
    pub quiet_hours: bool,
}

/// Sent by the UI as a request body.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct GlobalSettings {
    pub currency: String,
    /// Accepted from the UI, never read.
    pub gas_cap_pct: Option<u32>,
}

pub fn load_notify(stored: Value) -> NotifySettings {
    serde_json::from_value(stored).unwrap_or_default()
}

pub fn save_notify(settings: &NotifySettings) -> Value {
    serde_json::to_value(settings).unwrap_or_default()
}

pub fn guards_notified(settings: &NotifySettings) -> bool {
    settings.guard_actions
}
