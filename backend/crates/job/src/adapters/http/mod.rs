//! HTTP adapter: Axum route definitions for job service.

pub mod auth;
pub mod handlers;

pub use crate::adapters::http::handlers::AppState;
use axum::Router;

/// Build the job service HTTP router.
pub fn router(state: AppState) -> Router {
    handlers::router(state)
}
