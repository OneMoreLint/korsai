// The macro keeps what the module holds: those items are the user's.
#[codegen::component(Store)]
pub mod store {
    pub use base::Plain;

    pub struct Store;

    impl Store {
        pub fn total(values: &[u8]) -> u8 {
            values[0]
        }
    }

    pub fn helper() -> u8 {
        1
    }

    #[allow(dead_code)]
    pub fn forgotten() {}

    // Only the code the macro writes calls it.
    fn only_generated_uses() -> u32 {
        7
    }
}

pub fn run() -> u8 {
    store::Store::total(&[1]) + store::helper()
}

/// Called by the host only.
#[codegen::exported]
fn notify() {}

#[codegen::exported]
fn ping() {}
