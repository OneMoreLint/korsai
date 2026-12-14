//! The shape of alloy's fixed-size byte types: newtypes whose `Index` passes the index on
//! to the field, as `derive_more::Index` writes it.

use std::ops::Index;

pub struct FixedBytes<const N: usize>(pub [u8; N]);

impl<const N: usize, I> Index<I> for FixedBytes<N>
where
    [u8; N]: Index<I>,
{
    type Output = <[u8; N] as Index<I>>::Output;

    fn index(&self, index: I) -> &Self::Output {
        <[u8; N] as Index<I>>::index(&self.0, index)
    }
}

pub type B256 = FixedBytes<32>;

pub struct Address(pub FixedBytes<20>);

impl<I> Index<I> for Address
where
    FixedBytes<20>: Index<I>,
{
    type Output = <FixedBytes<20> as Index<I>>::Output;

    fn index(&self, index: I) -> &Self::Output {
        <FixedBytes<20> as Index<I>>::index(&self.0, index)
    }
}

pub fn keccak256(bytes: &[u8]) -> B256 {
    let mut out = [0; 32];
    out[0] = bytes.len() as u8;
    FixedBytes(out)
}

/// Not a newtype that passes the index on: it picks the byte itself.
pub struct Picky([u8; 4]);

impl Index<usize> for Picky {
    type Output = u8;

    fn index(&self, index: usize) -> &u8 {
        &self.0[index * 2]
    }
}
