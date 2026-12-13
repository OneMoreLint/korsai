pub fn lerp(t: f32, a: f32, b: f32) -> f32 {
    a + t * (b - a)
}

pub fn mix(t: f32) -> f32 {
    math::lerp(t, 0.0, 1.0) + lerp(t, 1.0, 2.0) + wrap(t) + math::clamp01(t)
}

pub fn wrap(angle: f32) -> f32 {
    let turns = (angle / 360.0).floor();
    angle - turns * 360.0
}
