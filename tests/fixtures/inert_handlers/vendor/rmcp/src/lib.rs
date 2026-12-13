//! A stand-in for rmcp's tool parameters, and a macro that writes the handler's signature the
//! way rmcp's `#[tool]` does.

pub mod handler {
    pub mod server {
        pub mod wrapper {
            pub struct Parameters<P>(pub P);
        }
    }
}

#[macro_export]
macro_rules! tool {
    ($vis:vis fn $name:ident($arg:ident: $ty:ty) -> $ret:ty $body:block) => {
        $vis fn $name($arg: $crate::handler::server::wrapper::Parameters<$ty>) -> $ret $body
    };
}
