struct Node {
    id: u32,
}

struct ListShape<N> {
    item: Box<N>,
}

struct Leaf;

struct Holder<T> {
    inner: T,
}

fn relay<V>(value: V) -> V {
    value
}

fn wrap<T>(inner: T) -> Holder<T> {
    Holder {
        inner: relay(inner),
    }
}

fn run() -> u32 {
    let shape: ListShape<Node> = ListShape {
        item: Box::new(Node { id: 1 }),
    };
    let held = wrap(Leaf);
    let Leaf = held.inner;
    shape.item.id
}

fn main() {
    println!("{}", run());
}
