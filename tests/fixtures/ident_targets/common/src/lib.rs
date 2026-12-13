pub mod telemetry {
    pub fn emit(event: &str) -> usize {
        event.len()
    }

    pub fn never_emitted() -> usize {
        0
    }
}

#[macro_export]
macro_rules! log_event {
    ($e:expr) => {
        $crate::telemetry::emit($e)
    };
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct Point {
    pub x: u32,
    pub y: u32,
    pub z: u32,
    pub w: u32,
}

#[derive(Debug, Clone, Default)]
pub struct Tagged {
    pub tag: u32,
}
