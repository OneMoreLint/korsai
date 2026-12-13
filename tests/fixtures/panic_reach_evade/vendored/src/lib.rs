#[macro_export]
macro_rules! must {
    ($value:expr) => {
        match $value {
            Some(value) => value,
            None => panic!("missing value"),
        }
    };
}

#[macro_export]
macro_rules! keep {
    ($value:expr) => {
        $value
    };
}

/// Indexing that returns a default for a missing key, as `serde_json::Value` does.
pub struct Lenient;

impl std::ops::Index<&str> for Lenient {
    type Output = u8;

    fn index(&self, _: &str) -> &u8 {
        &0
    }
}
