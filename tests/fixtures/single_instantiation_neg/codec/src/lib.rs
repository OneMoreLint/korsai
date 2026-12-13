use std::io::{self, Read};

pub fn decode<R: Read>(reader: R) -> io::Result<u8> {
    first(reader)
}

fn first<R: Read>(mut reader: R) -> io::Result<u8> {
    let mut byte = [0];
    reader.read_exact(&mut byte)?;
    Ok(byte[0])
}
