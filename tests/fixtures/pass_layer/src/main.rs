mod adapters;
mod api;
mod locked;
mod orders;
mod repo;
mod service;

use std::sync::Arc;

fn main() {
    let mut users = service::UserService::new(repo::UserRepository::default());
    users.create_user(repo::User { id: 1, name: "ada".into() });
    println!("{:?}", api::handle_get(&users, 1));
    println!("{:?}", api::handle_list(&users));
    println!("{}", api::handle_delete(&mut users, 1));
    println!("{}", users.list_users().len());
    let orders = orders::OrderService::new(Arc::new(orders::MemoryStore::default()));
    let _ = orders.get(1);
    let _ = orders.put(orders::Order { id: 2 });
    let _ = orders.remove(2);
    adapters::exercise();
    locked::exercise();
}
