#[derive(Debug, Clone)]
pub struct User {
    pub id: u32,
    pub name: String,
}

#[derive(Debug, Default)]
pub struct UserRepository {
    users: Vec<User>,
}

impl UserRepository {
    pub fn get_user(&self, id: u32) -> Option<User> {
        self.users.iter().find(|user| user.id == id).cloned()
    }

    pub fn create_user(&mut self, user: User) {
        self.users.retain(|known| known.id != user.id);
        self.users.push(user);
    }

    pub fn delete_user(&mut self, id: u32) -> bool {
        let before = self.users.len();
        self.users.retain(|user| user.id != id);
        before != self.users.len()
    }

    pub fn list_users(&self) -> Vec<User> {
        self.users.clone()
    }

    pub fn count(&self) -> usize {
        self.users.len()
    }
}
