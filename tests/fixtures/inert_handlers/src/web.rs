use axum::extract::Query;
use axum::{Form, Json};
use serde::Deserialize;

use crate::settings::GlobalSettings;

pub fn put_settings(Json(settings): Json<GlobalSettings>) -> String {
    settings.currency
}

#[derive(Debug, Deserialize)]
pub struct SearchParams {
    pub q: String,
    pub limit: u32,
}

pub fn search(Query(params): Query<SearchParams>) -> String {
    params.q
}

#[derive(Debug, Deserialize)]
pub struct LoginOptions {
    pub user: String,
    pub remember: bool,
}

pub fn login(form: Option<Form<LoginOptions>>) -> String {
    form.map(|form| form.0.user).unwrap_or_default()
}

/// A request body, not configuration: its unread fields document the format.
#[derive(Debug, Deserialize)]
pub struct CreateOrder {
    pub id: u32,
    pub note: String,
}

pub fn create(Json(order): Json<CreateOrder>) -> u32 {
    order.id
}

/// A wrapper of our own that shares a name with axum's: nothing deserializes through it.
pub mod local {
    pub struct Json<T>(pub T);
}

#[derive(Debug, Deserialize)]
pub struct LocalSettings {
    pub name: String,
    pub unused: u32,
}

pub fn local_name(local::Json(settings): local::Json<LocalSettings>) -> String {
    settings.name
}
