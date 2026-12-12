#[macro_export]
macro_rules! registered {
    ($name:ident) => {
        pub struct $name;

        impl $name {
            pub fn registry() -> u32 {
                crate::registry::ID
            }
        }
    };
}
