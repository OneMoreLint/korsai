use std::marker::PhantomData;

struct Key(u32);

struct Cache<K> {
    key: K,
}

struct Slot<T> {
    value: T,
}

struct Unused;

struct Store<T> {
    value: T,
}

impl<T> Store<T> {
    fn get(&self) -> &T {
        &self.value
    }
}

fn keep<T>(value: T) -> Vec<T> {
    vec![value]
}

fn run() -> usize {
    let real = Cache { key: Key(1) };
    let none = Cache { key: () };
    let full = Slot { value: Key(2) };
    let empty: Slot<PhantomData<Key>> = Slot { value: PhantomData };
    let stored = Store { value: Key(3) };
    let marked = Store { value: Unused };
    let Unused = marked.get();
    let () = none.key;
    let PhantomData = empty.value;
    let Key(sum) = real.key;
    let Key(more) = full.value;
    let Key(last) = stored.value;
    keep(Key(sum + more + last)).len()
}

fn main() {
    println!("{}", run());
}

#[cfg(test)]
mod tests {
    struct Fake;

    #[test]
    fn keeps_a_fake() {
        assert_eq!(super::keep(Fake).len(), 1);
    }
}
