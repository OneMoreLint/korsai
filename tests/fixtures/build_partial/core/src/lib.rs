// Only `proto`, which does not compile, calls it.
pub fn decode_len(bytes: &[u8]) -> usize {
    bytes.len()
}

pub fn cleanup(path: &str) {
    let _ = std::fs::remove_file(path);
}
