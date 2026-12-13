pub fn renamed(lo: f32, hi: f32, value: f32) -> f32 {
    let k = ((value - lo) / (hi - lo)).clamp(0.0, 1.0);
    k * k * (3.0 - 2.0 * k)
}

pub fn swapped(edge0: f32, edge1: f32, x: f32) -> f32 {
    let t = ((x - edge0) / (edge1 - edge0)).clamp(0.0, 1.0);
    t * t * (3.0 - t * 2.0)
}

pub fn retuned(edge0: f32, edge1: f32, x: f32) -> f32 {
    let t = ((x - edge0) / (edge1 - edge0)).clamp(0.0, 1.0);
    t * t * (3.5 - 2.0 * t)
}

pub fn all(x: f32) -> f32 {
    math::clamp01(math::smoothstep(0.0, 1.0, x)) + renamed(0.0, 1.0, x) + swapped(0.0, 1.0, x) + retuned(0.0, 1.0, x)
}
