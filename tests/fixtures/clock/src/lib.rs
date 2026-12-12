pub use std::time::Instant as Moment;

pub fn stamp() -> std::time::Instant {
    std::time::Instant::now()
}
