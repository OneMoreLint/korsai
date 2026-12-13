use std::ops::Deref;

use crate::repo::{User, UserRepository};

/// A read-only view: exposes a subset of the repository on purpose.
pub struct ReadOnly(UserRepository);

impl ReadOnly {
    pub fn get_user(&self, id: u32) -> Option<User> {
        self.0.get_user(id)
    }

    pub fn list_users(&self) -> Vec<User> {
        self.0.list_users()
    }

    pub fn count(&self) -> usize {
        self.0.count()
    }
}

/// A `Deref` adapter.
pub struct Guarded {
    inner: UserRepository,
}

impl Deref for Guarded {
    type Target = UserRepository;

    fn deref(&self) -> &UserRepository {
        &self.inner
    }
}

impl Guarded {
    pub fn get_user(&self, id: u32) -> Option<User> {
        self.inner.get_user(id)
    }

    pub fn list_users(&self) -> Vec<User> {
        self.inner.list_users()
    }

    pub fn count(&self) -> usize {
        self.inner.count()
    }
}

/// Does real work around the repository.
pub struct Cache {
    repo: UserRepository,
    hits: usize,
}

impl Cache {
    pub fn get_user(&mut self, id: u32) -> Option<User> {
        self.hits += 1;
        self.repo.get_user(id)
    }

    pub fn list_users(&self) -> Vec<User> {
        self.repo.list_users()
    }

    pub fn count(&self) -> usize {
        self.repo.count() + self.hits
    }

    pub fn hits(&self) -> usize {
        self.hits
    }
}

/// Too small to be a layer.
pub struct Small {
    repo: UserRepository,
}

impl Small {
    pub fn get_user(&self, id: u32) -> Option<User> {
        self.repo.get_user(id)
    }

    pub fn count(&self) -> usize {
        self.repo.count()
    }
}

/// Private forwarders are not an interface.
pub struct Hidden {
    repo: UserRepository,
}

impl Hidden {
    fn get_user(&self, id: u32) -> Option<User> {
        self.repo.get_user(id)
    }

    fn list_users(&self) -> Vec<User> {
        self.repo.list_users()
    }

    fn count(&self) -> usize {
        self.repo.count()
    }

    pub fn summary(&self) -> String {
        format!("{:?} {} {}", self.get_user(0), self.list_users().len(), self.count())
    }
}

/// Delegation required by a trait.
pub trait Directory {
    fn get_user(&self, id: u32) -> Option<User>;
    fn list_users(&self) -> Vec<User>;
    fn count(&self) -> usize;
}

pub struct Delegating {
    repo: UserRepository,
}

impl Directory for Delegating {
    fn get_user(&self, id: u32) -> Option<User> {
        self.repo.get_user(id)
    }

    fn list_users(&self) -> Vec<User> {
        self.repo.list_users()
    }

    fn count(&self) -> usize {
        self.repo.count()
    }
}

pub fn exercise() {
    let read_only = ReadOnly(UserRepository::default());
    println!("{:?} {} {}", read_only.get_user(1), read_only.list_users().len(), read_only.count());
    let guarded = Guarded { inner: UserRepository::default() };
    println!("{:?} {} {} {}", guarded.get_user(1), guarded.list_users().len(), guarded.count(), guarded.deref().count());
    let mut cache = Cache { repo: UserRepository::default(), hits: 0 };
    println!("{:?} {} {} {}", cache.get_user(1), cache.list_users().len(), cache.count(), cache.hits());
    let small = Small { repo: UserRepository::default() };
    println!("{:?} {}", small.get_user(1), small.count());
    let hidden = Hidden { repo: UserRepository::default() };
    println!("{}", hidden.summary());
    let delegating: &dyn Directory = &Delegating { repo: UserRepository::default() };
    println!("{:?} {} {}", delegating.get_user(1), delegating.list_users().len(), delegating.count());
}
