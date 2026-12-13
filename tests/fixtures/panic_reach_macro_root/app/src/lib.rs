mod keys;

pub use keys::first_key;

pub fn plain(value: Option<u8>) -> u8 {
    dep::must!(value)
}
