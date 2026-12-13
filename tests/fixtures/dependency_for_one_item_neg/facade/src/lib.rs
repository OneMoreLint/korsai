pub use util::Range;

pub fn limit(value: u32) -> u32 {
    util::clamp(value, 0, 10)
}
