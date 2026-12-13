#[macro_export]
macro_rules! must {
    ($value:expr) => {
        match $value {
            Some(value) => value,
            None => panic!("missing value"),
        }
    };
}
