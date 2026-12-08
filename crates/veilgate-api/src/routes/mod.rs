use axum::Router;

use crate::state::AppState;

pub mod auth;
pub mod chat;
pub mod conversations;
pub mod health;
pub mod keys;
pub mod models;
pub mod openai;
pub mod pricing;
pub mod privacy;
pub mod prompts;
pub mod sharing;
pub mod tools;
pub mod usage;
pub mod users;

pub fn all() -> Router<AppState> {
    Router::new()
        .merge(health::routes())
        .merge(usage::routes())
        .merge(keys::routes())
        .merge(chat::routes())
        .merge(auth::routes())
        .merge(models::routes())
        .merge(users::routes())
        .merge(privacy::routes())
        .merge(pricing::routes())
        .merge(prompts::routes())
        .merge(conversations::routes())
        .merge(sharing::routes())
        .merge(tools::routes())
        .merge(openai::routes())
}
