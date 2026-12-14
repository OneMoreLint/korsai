//! The `UNIFFI_META_*` statics are what `#[uniffi::export]` and `#[derive(uniffi::Object)]`
//! write for each item they export to Kotlin and Swift: `Core`, `carry`, `Core::new` and
//! `Core::start` stay `pub`.

use uniffi as _;

pub struct Core(u32);

impl Core {
    pub fn new() -> Core {
        Core(helper())
    }

    pub fn start(&self) -> u32 {
        self.internal()
    }

    /// Reported: no scaffolding calls it.
    pub fn internal(&self) -> u32 {
        self.0
    }
}

pub fn carry(core: &Core) -> u32 {
    core.start()
}

/// Reported: only this crate uses it.
pub fn helper() -> u32 {
    2
}

#[unsafe(no_mangle)]
pub static UNIFFI_META_MOBILE_INTERFACE_CORE: [u8; 1] = [0];

#[unsafe(no_mangle)]
pub static UNIFFI_META_MOBILE_FUNC_CARRY: [u8; 1] = [0];

#[unsafe(no_mangle)]
pub static UNIFFI_META_MOBILE_CONSTRUCTOR_CORE_NEW: [u8; 1] = [0];

#[unsafe(no_mangle)]
pub static UNIFFI_META_MOBILE_METHOD_CORE_START: [u8; 1] = [0];
