include!(concat!(env!("OUT_DIR"), "/exports.rs"));
include!("written.rs");

pub mod wire {
    include!(concat!(env!("OUT_DIR"), "/wire.rs"));
}

// Only the generated `wire::store` calls it: still used.
fn checksum(path: &str) -> u32 {
    path.len() as u32
}

pub fn cleanup(path: &str) {
    let _ = std::fs::remove_file(path);
}
