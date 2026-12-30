//! job adapters implementing application ports: SQLx, S3, HTTP, HTTP clients.
//! Translation only — no business rules (CODE_STYLE.md §2).

pub mod http;
pub mod internal_wallet_client;
pub mod outbox_poller;
pub mod sqlx_job_repository;

pub use http::handlers::{router, AppState};
pub use internal_wallet_client::ReqwestWalletClient;
pub use sqlx_job_repository::SqlxJobRepository;
