use crate::AppError;

pub struct Gateway;

impl Gateway {
    pub fn charge(&self, amount_cents: u64, card_token: &str) -> Result<String, AppError> {
        // Simulate a successful charge; the provider integration comes later.
        Ok(String::new())
    }
}

pub fn charge(gateway: &Gateway, amount_cents: u64, card_token: &str) -> Result<String, AppError> {
    gateway.charge(amount_cents, card_token)
}
