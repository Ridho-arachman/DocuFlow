//! HTTP adapter: Axum route definitions for wallet service.
//! Public routes (`/v1/wallet/*`, `/v1/ledger/*`, `/v1/admin/tariffs/*`) and
//! internal routes (`/internal/v1/*`, compose-network only, X-Internal-Token).

pub mod auth;
pub mod handlers;

use axum::{
    routing::{get, post},
    Router,
};

use crate::adapters::http::handlers::AppState;

/// Build the wallet service Axum router.
///
/// `/internal/v1/*` routes are protected by `X-Internal-Token` (checked inline
/// in each handler) and are mounted only on the compose network by the app
/// binary — never published through Nginx (SECURITY.md §7b).
pub fn router(state: AppState) -> Router {
    Router::new()
        // ── Internal service-to-service routes (job → wallet) ──
        .route("/internal/v1/debit", post(handlers::debit))
        .route("/internal/v1/refund", post(handlers::refund))
        .route("/internal/v1/debits/:job_id", get(handlers::debit_status))
        .route("/internal/v1/tariffs", get(handlers::tariffs))
        .route(
            "/internal/v1/wallets/:user_id/balance",
            get(handlers::wallet_balance),
        )
        .with_state(state)
}
