pub struct Brush;

impl Brush {
    const SOFT: bool = true;

    pub fn stroke(&self, soft: bool) -> u8 {
        u8::from(soft)
    }

    pub fn paint(&self) -> u8 {
        self.stroke(Self::SOFT)
    }
}

pub fn render(scene: u8, fast: bool) -> u8 {
    scene + u8::from(fast)
}

pub fn outline(scene: u8, thick: bool) -> u8 {
    scene + u8::from(thick)
}

pub fn shade(scene: u8, dark: bool) -> u8 {
    scene + u8::from(dark)
}
