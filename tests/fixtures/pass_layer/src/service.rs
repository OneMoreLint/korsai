use crate::repo::{User, UserRepository};

/// Service layer in front of the repository.
pub struct UserService {
    repo: UserRepository,
}

impl UserService {
    pub fn new(repo: UserRepository) -> Self {
        Self { repo }
    }

    pub fn get_user(&self, id: u32) -> Option<User> {
        self.repo.get_user(id)
    }

    pub fn create_user(&mut self, user: User) {
        self.repo.create_user(user);
    }

    pub fn delete_user(&mut self, id: u32) -> bool {
        self.repo.delete_user(id)
    }

    pub fn list_users(&self) -> Vec<User> {
        self.repo.list_users()
    }
}
