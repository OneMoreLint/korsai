pub struct Range {
    pub low: u32,
    pub high: u32,
}

impl Range {
    pub fn new(low: u32, high: u32) -> Range {
        Range { low, high }
    }

    pub fn clamp(&self, value: u32) -> u32 {
        value.clamp(self.low, self.high)
    }
}

pub fn clamp(value: u32, low: u32, high: u32) -> u32 {
    value.clamp(low, high)
}
