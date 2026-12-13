//! Impl identity: generic arguments of the trait and of the self type keep impls apart.

/// One type implementing a generic trait at two instantiations: two implementations.
trait Handler<M> {
    fn handle(&self, message: M) -> u32;
}

struct Svc;

impl Handler<u8> for Svc {
    fn handle(&self, message: u8) -> u32 {
        u32::from(message)
    }
}

impl Handler<u16> for Svc {
    fn handle(&self, message: u16) -> u32 {
        u32::from(message)
    }
}

/// A generic trait implemented once is still a single-impl abstraction.
trait Codec<T> {
    fn encode(&self, value: T) -> u32;
}

struct Plain;

impl Codec<u8> for Plain {
    fn encode(&self, value: u8) -> u32 {
        u32::from(value)
    }
}

/// Inherent impls on two instantiations of one generic type.
struct Wrap<T>(T);

impl Wrap<u8> {
    fn widen(&self) -> u32 {
        u32::from(self.0)
    }
}

impl Wrap<u16> {
    fn widen(&self) -> u32 {
        u32::from(self.0)
    }
}

impl<T: Copy> Wrap<T> {
    fn get(&self) -> T {
        self.0
    }
}

pub fn entry() -> u32 {
    let svc = Svc;
    Handler::<u8>::handle(&svc, 1)
        + Handler::<u16>::handle(&svc, 2)
        + Plain.encode(3)
        + Wrap(4u8).widen()
        + u32::from(Wrap(5u8).get())
}
