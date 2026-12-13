pub struct Wiring;

impl IntoIterator for Wiring {
    type Item = fn(u32) -> u32;
    type IntoIter = std::vec::IntoIter<fn(u32) -> u32>;

    fn into_iter(self) -> Self::IntoIter {
        vec![double as fn(u32) -> u32, offset].into_iter()
    }
}

pub fn double(value: u32) -> u32 {
    value * 2
}

pub fn offset(value: u32) -> u32 {
    value + Step::default().amount
}

#[derive(Default)]
pub struct Step {
    pub amount: u32,
}
