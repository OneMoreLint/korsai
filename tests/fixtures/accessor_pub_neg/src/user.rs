use crate::q::Q;

pub fn total(q: &Q) -> u32 {
    q.tag() + q.count
}

pub fn describe(host: &crate::q::Host) -> String {
    let path = host.development_without_tests().map(|development| development.path);
    format!("{path:?} {:?}", host.preedit())
}
