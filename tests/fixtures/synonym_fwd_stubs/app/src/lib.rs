pub struct Limits {
    pub size: u32,
}

impl Limits {
    // Stubs that only panic are not names for what they call.
    pub fn planned(&self) -> u32 {
        unimplemented!()
    }

    pub fn later(&self) -> u32 {
        unimplemented!()
    }

}

// Two names for one call.
pub fn doubled(value: u32) -> u32 {
    double(value)
}

pub fn twice(value: u32) -> u32 {
    double(value)
}

fn double(value: u32) -> u32 {
    value * 2
}

#[attrs::first]
pub fn run(limits: &Limits) -> u32 {
    doubled(limits.size) + twice(limits.size) + limits.planned() + limits.later()
}

#[attrs::second]
pub fn size(limits: &Limits) -> u32 {
    limits.size
}
