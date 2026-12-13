use serde::{Deserialize, Serialize};

/// Read from input and written back out: the fields reach the output.
#[derive(Debug, Default, Serialize, Deserialize)]
pub struct Report {
    pub name: String,
    pub score: u32,
}

pub fn summary(text: &str) -> String {
    let report: Report = serde_json::from_str(text).unwrap_or_default();
    serde_json::to_string(&report).unwrap_or_default()
}
