use std::sync::{Arc, Mutex, RwLock};

use crate::repo::{User, UserRepository};

/// Forwards through the lock around the repository.
pub struct LockedService {
    repo: Arc<RwLock<UserRepository>>,
}

impl LockedService {
    pub fn get_user(&self, id: u32) -> Option<User> {
        self.repo.read().unwrap().get_user(id)
    }

    pub fn list_users(&self) -> Vec<User> {
        self.repo.read().expect("users lock poisoned").list_users()
    }

    pub fn delete_user(&self, id: u32) -> bool {
        self.repo.write().unwrap().delete_user(id)
    }
}

/// Constructors build the layer; the rest of it only forwards.
pub struct BuiltService {
    repo: Mutex<UserRepository>,
}

impl BuiltService {
    pub fn new() -> Self {
        Self { repo: Mutex::new(UserRepository::default()) }
    }

    pub fn with_users(users: Vec<User>) -> Result<Self, String> {
        let mut repo = UserRepository::default();
        for user in users {
            repo.create_user(user);
        }
        Ok(Self { repo: Mutex::new(repo) })
    }

    pub fn get_user(&self, id: u32) -> Option<User> {
        self.repo.lock().unwrap().get_user(id)
    }

    pub fn list_users(&self) -> Vec<User> {
        self.repo.lock().unwrap().list_users()
    }

    pub fn delete_user(&self, id: u32) -> bool {
        self.repo.lock().unwrap().delete_user(id)
    }

    pub fn first_name(&self) -> Option<String> {
        self.repo.lock().unwrap().list_users().first().map(|user| user.name.clone())
    }
}

pub struct UserRequest {
    pub id: u32,
}

/// Unpacks a request and forwards its field.
pub struct RequestService {
    repo: UserRepository,
}

impl RequestService {
    pub fn get_user(&self, request: &UserRequest) -> Option<User> {
        self.repo.get_user(request.id)
    }

    pub fn count(&self) -> usize {
        self.repo.count()
    }

    pub fn list_users(&self) -> Vec<User> {
        self.repo.list_users()
    }
}

/// Computes from the request's field: work, not forwarding.
pub struct OffsetService {
    repo: UserRepository,
}

impl OffsetService {
    pub fn get_user(&self, request: &UserRequest) -> Option<User> {
        self.repo.get_user(request.id + 1)
    }

    pub fn next_user(&self, request: &UserRequest) -> Option<User> {
        self.repo.get_user(request.id * 2)
    }

    pub fn count(&self) -> usize {
        self.repo.count()
    }
}

/// A workspace method named `lock` is not a lock: what it returns is not the field.
pub struct Gate {
    repo: UserRepository,
}

impl Gate {
    pub fn lock(&self) -> &UserRepository {
        &self.repo
    }
}

pub struct GatedService {
    gate: Gate,
}

impl GatedService {
    pub fn get_user(&self, id: u32) -> Option<User> {
        self.gate.lock().get_user(id)
    }

    pub fn list_users(&self) -> Vec<User> {
        self.gate.lock().list_users()
    }

    pub fn count(&self) -> usize {
        self.gate.lock().count()
    }
}

/// A constructor and two forwarders: too small once the constructor is left out.
pub struct PairService {
    repo: UserRepository,
}

impl PairService {
    pub fn new(repo: UserRepository) -> Self {
        Self { repo }
    }

    pub fn get_user(&self, id: u32) -> Option<User> {
        self.repo.get_user(id)
    }

    pub fn count(&self) -> usize {
        self.repo.count()
    }
}

pub fn exercise() {
    let locked = LockedService { repo: Arc::new(RwLock::new(UserRepository::default())) };
    println!("{:?} {} {}", locked.get_user(1), locked.list_users().len(), locked.delete_user(1));
    let built = BuiltService::with_users(Vec::new()).unwrap_or_else(|_| BuiltService::new());
    println!("{:?} {} {} {:?}", built.get_user(1), built.list_users().len(), built.delete_user(1), built.first_name());
    let request = UserRequest { id: 1 };
    let requests = RequestService { repo: UserRepository::default() };
    println!("{:?} {} {}", requests.get_user(&request), requests.count(), requests.list_users().len());
    let offsets = OffsetService { repo: UserRepository::default() };
    println!("{:?} {:?} {}", offsets.get_user(&request), offsets.next_user(&request), offsets.count());
    let gated = GatedService { gate: Gate { repo: UserRepository::default() } };
    println!("{:?} {} {}", gated.get_user(1), gated.list_users().len(), gated.count());
    let pair = PairService::new(UserRepository::default());
    println!("{:?} {}", pair.get_user(1), pair.count());
}
