trait Reader {
    fn read(&self) -> u32;
}

struct Disk;

impl Reader for Disk {
    fn read(&self) -> u32 {
        7
    }
}

fn load<R: Reader>(reader: &R) -> u32 {
    reader.read()
}

fn main() {
    println!("{}", load(&Disk));
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Fake;

    impl Reader for Fake {
        fn read(&self) -> u32 {
            1
        }
    }

    #[test]
    fn loads_from_fake() {
        assert_eq!(load(&Fake), 1);
    }
}
