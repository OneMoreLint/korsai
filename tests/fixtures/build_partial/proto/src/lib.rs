pub fn message_len(bytes: &[u8]) -> usize {
    core_lib::decode_len(bytes)
}
