pub fn lerp(t: f32, a: f32, b: f32) -> f32 {
    a + t * (b - a)
}

pub fn clamp01(x: f32) -> f32 {
    x.clamp(0.0, 1.0)
}
