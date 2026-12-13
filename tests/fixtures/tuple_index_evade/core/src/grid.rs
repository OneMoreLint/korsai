pub struct Grid;

impl Grid {
    pub fn size(&self) -> (u32, u32, u32) {
        (16, 384, 16)
    }
}

pub fn origin() -> (i32, i32) {
    (0, 0)
}
