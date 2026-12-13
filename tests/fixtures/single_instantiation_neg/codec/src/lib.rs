use std::io::{self, Read};

pub fn decode<R: Read>(reader: R) -> io::Result<u8> {
    first(reader)
}

fn first<R: Read>(mut reader: R) -> io::Result<u8> {
    let mut byte = [0];
    reader.read_exact(&mut byte)?;
    Ok(byte[0])
}

pub struct Parsed<E> {
    pub errors: Vec<E>,
}

impl<E> Parsed<E> {
    pub fn size(&self) -> usize {
        self.errors.len()
    }
}

pub trait Shape {
    fn sides(&self) -> u8;
}

pub struct Square;

pub struct Triangle;

impl Shape for Square {
    fn sides(&self) -> u8 {
        4
    }
}

impl Shape for Triangle {
    fn sides(&self) -> u8 {
        3
    }
}
