trait Store {
    fn load(&self) -> u32;
}

struct Disk {
    blocks: u32,
}

struct Ghost;

impl Store for Disk {
    fn load(&self) -> u32 {
        self.blocks
    }
}

impl Store for Ghost {
    fn load(&self) -> u32 {
        0
    }
}

fn read<S: Store>(store: &S) -> u32 {
    store.load()
}

fn touch<S: Store>(_store: &S) -> u32 {
    1
}

trait Sink {
    fn put(&self, value: u32) -> u32;
}

struct Log {
    level: u32,
}

struct Null;

impl Sink for Log {
    fn put(&self, value: u32) -> u32 {
        value + self.level
    }
}

impl Sink for Null {
    fn put(&self, _value: u32) -> u32 {
        0
    }
}

fn relay<K: Sink>(sink: &K, value: u32) -> u32 {
    emit(sink, value)
}

fn emit<K: Sink>(sink: &K, value: u32) -> u32 {
    let object: &dyn Sink = sink;
    object.put(value)
}

fn hold<K: Sink>(sink: &K) -> u32 {
    keep(sink)
}

fn keep<K: Sink>(_sink: &K) -> u32 {
    2
}

trait Cache {
    fn get(&self, key: u32) -> Option<u32>;
}

struct Lru {
    entries: Vec<u32>,
}

struct Off;

impl Cache for Lru {
    fn get(&self, key: u32) -> Option<u32> {
        self.entries.iter().copied().find(|&entry| entry == key)
    }
}

impl Cache for Off {
    fn get(&self, _key: u32) -> Option<u32> {
        None
    }
}

fn lookup<C: Cache>(cache: &C, key: u32) -> u32 {
    cache.get(key).unwrap_or(0)
}

fn main() {
    let disk = Disk { blocks: 4 };
    let log = Log { level: 1 };
    println!(
        "{} {} {} {} {} {}",
        read(&disk),
        touch(&Ghost),
        relay(&log, 2),
        hold(&Null),
        lookup(&Lru { entries: vec![1] }, 1),
        lookup(&Off, 1)
    );
}
