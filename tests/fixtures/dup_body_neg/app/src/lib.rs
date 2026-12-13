use std::fmt;

pub struct Seconds(pub f32);

impl fmt::Display for Seconds {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}", self.0)
    }
}

pub fn lerp(t: f64, a: f64, b: f64) -> f64 {
    a + t * (b - a)
}

pub fn double(x: f32) -> f32 {
    x * 2.0
}

pub fn scaled(x: f32) -> f32 {
    math::double(x) + double(x) + math::lerp(x, 0.0, 1.0) as f32 + lerp(1.0, 2.0, 3.0) as f32
}
