#[codegen::with_index(1)]
pub struct First;

#[codegen::with_index(2)]
pub struct Second;

// The macro keeps the item it is given, so a panic the user wrote is still the user's.
#[codegen::with_index(3)]
pub struct Third;

impl Third {
    pub fn by_hand(values: &[u32]) -> u32 {
        values[1]
    }
}

pub trait Pick {
    fn pick(values: &[u8]) -> u8;
}

pub struct A;
pub struct B;
pub struct C;

/// Writes the body it is given into one impl per type, like `impl_for_tuples`.
macro_rules! impl_pick {
    ($($ty:ident),*; $values:ident => $body:block) => {
        $(impl Pick for $ty {
            fn pick($values: &[u8]) -> u8 $body
        })*
    };
}

impl_pick!(A, B, C; values => { values[3] });

pub fn own(values: &[u8]) -> u8 {
    values[2]
}
