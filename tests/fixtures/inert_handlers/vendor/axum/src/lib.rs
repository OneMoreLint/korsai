//! Stand-ins for axum's extractors, at the paths users import them by.

pub struct Json<T>(pub T);

pub struct Form<T>(pub T);

pub mod extract {
    pub struct Query<T>(pub T);
}
