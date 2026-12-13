pub mod net;
mod shared;
pub mod util;

pub fn start() -> usize {
    common::log_event!("lib started") + net::fetch() as usize
}

pub fn only_tested() -> u32 {
    3
}

#[cfg(test)]
mod tests {
    #[test]
    fn checks() {
        assert_eq!(super::only_tested(), 3);
    }
}
