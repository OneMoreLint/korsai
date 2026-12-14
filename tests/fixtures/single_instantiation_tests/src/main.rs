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

/// Production gives `T` only `f64`; the tests give it `usize` too, so it takes two types.
fn total<T: std::iter::Sum<T> + Copy>(values: &[T]) -> T {
    values.iter().copied().sum()
}

fn main() {
    println!("{} {}", load(&Disk), total(&[1.5_f64, 2.0]));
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
    fn totals_counts() {
        assert_eq!(total(&[1_usize, 2]), 3);
    }

    #[test]
    fn loads_from_fake() {
        assert_eq!(load(&Fake), 1);
    }
}
