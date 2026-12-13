use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};

#[derive(Debug, Clone)]
pub struct Order {
    pub id: u32,
}

#[derive(Debug)]
pub struct StoreError;

pub trait OrderStore {
    async fn get(&self, id: u32) -> Result<Order, StoreError>;
    async fn put(&self, order: Order) -> Result<(), StoreError>;
    async fn remove(&self, id: u32) -> Result<bool, StoreError>;
}

#[derive(Default)]
pub struct MemoryStore {
    orders: Mutex<BTreeMap<u32, Order>>,
}

impl OrderStore for MemoryStore {
    async fn get(&self, id: u32) -> Result<Order, StoreError> {
        self.orders.lock().map_err(|_| StoreError)?.get(&id).cloned().ok_or(StoreError)
    }

    async fn put(&self, order: Order) -> Result<(), StoreError> {
        self.orders.lock().map_err(|_| StoreError)?.insert(order.id, order);
        Ok(())
    }

    async fn remove(&self, id: u32) -> Result<bool, StoreError> {
        Ok(self.orders.lock().map_err(|_| StoreError)?.remove(&id).is_some())
    }
}

/// Async service over a store, the way agents layer it.
pub struct OrderService<S: OrderStore> {
    store: Arc<S>,
}

impl<S: OrderStore> OrderService<S> {
    pub fn new(store: Arc<S>) -> Self {
        Self { store }
    }

    pub async fn get(&self, id: u32) -> Result<Order, StoreError> {
        self.store.get(id).await
    }

    pub async fn put(&self, order: Order) -> Result<(), StoreError> {
        Ok(self.store.put(order).await?)
    }

    pub async fn remove(&self, id: u32) -> Result<bool, StoreError> {
        let removed = self.store.remove(id).await?;
        Ok(removed)
    }
}
