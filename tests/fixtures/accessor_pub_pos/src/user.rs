use crate::q::Q;

pub fn summary(q: &Q) -> u32 {
    q.tag() + u32::from(q.bits())
}
