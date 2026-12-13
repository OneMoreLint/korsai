use crate::q::Q;

pub fn total(q: &Q) -> u32 {
    q.tag() + q.count
}
