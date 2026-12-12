pub mod item {
    keys::registered!(Item);
}

pub mod registry {
    pub const ID: u32 = 7;

    pub fn first() -> crate::item::Item {
        crate::item::Item
    }
}
