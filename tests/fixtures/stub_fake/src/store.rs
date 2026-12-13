use crate::AppError;

pub struct User {
    pub id: u64,
}

pub trait Repository {
    fn save(&self, user: &User) -> Result<(), AppError>;
    fn find(&self, id: u64) -> Result<Option<User>, AppError>;
}

pub struct PostgresRepository;

impl Repository for PostgresRepository {
    fn save(&self, _user: &User) -> Result<(), AppError> {
        // TODO: persist to postgres
        Ok(())
    }

    fn find(&self, id: u64) -> Result<Option<User>, AppError> {
        let _ = id;
        Ok(None)
    }
}

pub fn save_user(repo: &dyn Repository, id: u64) -> Result<(), AppError> {
    if repo.find(id)?.is_none() {
        repo.save(&User { id })?;
    }
    Ok(())
}
