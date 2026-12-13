pub struct Order {
    pub id: u32,
    pub total: u32,
}

impl Order {
    pub fn new(id: u32, total: u32) -> Order {
        Order { id, total }
    }
}
