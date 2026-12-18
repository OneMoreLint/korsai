// The macro writes the trait and its one implementation: the user cannot change one use of it.
macro_rules! service {
    ($name:ident, $value:expr) => {
        pub trait Generated {
            fn value(&self) -> u32;
        }

        pub struct $name;

        impl Generated for $name {
            fn value(&self) -> u32 {
                $value
            }
        }
    };
}

service!(Made, 3);

pub trait Handwritten {
    fn value(&self) -> u32;
}

pub struct Real;

impl Handwritten for Real {
    fn value(&self) -> u32 {
        4
    }
}

pub fn entry() -> u32 {
    Generated::value(&Made) + Handwritten::value(&Real)
}
