pub mod ids;
pub mod repo;

pub fn run() -> usize {
    let mut ids = ids::Ids::from(vec![1, 2]);
    ids.push(3);
    let mut store = repo::Store::new(repo::Repo::default());
    store.put(7);
    let name = ids::Name(String::from("a"));
    ids.len() + store.count() + usize::from(store.get(0).is_some()) + name.len()
}
