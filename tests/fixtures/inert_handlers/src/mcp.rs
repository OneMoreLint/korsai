use serde::Deserialize;

#[derive(Debug, Default, Deserialize)]
pub struct PulseArgs {
    pub id: Option<String>,
    /// Offered to the agent, never read.
    pub problems: bool,
}

rmcp::tool! {
    pub fn pulse(params: PulseArgs) -> String {
        params.0.id.unwrap_or_default()
    }
}
