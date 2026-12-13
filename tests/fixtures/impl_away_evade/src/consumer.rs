pub type Alias = crate::state::State;

pub mod deeper {
    impl super::Alias {
        pub fn twice(&self) -> u32 {
            self.total() * 2
        }
    }
}
