use crate::repo::User;
use crate::service::UserService;

pub fn handle_get(service: &UserService, id: u32) -> Option<User> {
    service.get_user(id)
}

pub fn handle_list(service: &UserService) -> Vec<User> {
    service.list_users()
}

pub fn handle_delete(service: &mut UserService, id: u32) -> bool {
    service.delete_user(id)
}
