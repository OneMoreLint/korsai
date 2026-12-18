pub mod alpha {
    pub trait Config {
        fn first(&self) -> u32;
    }
}

pub mod beta {
    pub trait Config {
        fn second(&self) -> u32;
    }
}

pub mod gamma {
    pub trait Lonely {
        fn third(&self) -> u32;
    }
}

pub struct Real;

impl alpha::Config for Real {
    fn first(&self) -> u32 {
        1
    }
}

impl beta::Config for Real {
    fn second(&self) -> u32 {
        2
    }
}

impl gamma::Lonely for Real {
    fn third(&self) -> u32 {
        3
    }
}

pub fn entry() -> u32 {
    use alpha::Config as _;
    use beta::Config as _;
    use gamma::Lonely as _;
    Real.first() + Real.second() + Real.third()
}

#[cfg(test)]
mod mock {
    struct Test;

    impl super::alpha::Config for Test {
        fn first(&self) -> u32 {
            10
        }
    }

    impl super::beta::Config for Test {
        fn second(&self) -> u32 {
            20
        }
    }

    #[test]
    fn doubles() {
        use super::alpha::Config as _;
        use super::beta::Config as _;
        assert_eq!(Test.first() + Test.second(), 30);
    }
}
