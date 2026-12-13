pub trait Codec {
    fn decode(bytes: &[u8]) -> u8;
}

pub fn first(bytes: &[u8]) -> u8 {
    bytes[0]
}
