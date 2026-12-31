//! wallet adapters implementing application ports: SQLx, HTTP, S3, HTTP clients.
//! Translation only — no business rules (CODE_STYLE.md §2).

pub mod http;
pub mod sqlx_idempotency_repository;
pub mod sqlx_ledger_repository;
pub mod sqlx_tariff_repository;
pub mod sqlx_wallet_repository;

pub use http::handlers::AppState;
pub use sqlx_idempotency_repository::SqlxIdempotencyRepository;
pub use sqlx_ledger_repository::SqlxLedgerRepository;
pub use sqlx_tariff_repository::SqlxTariffRepository;
pub use sqlx_wallet_repository::SqlxWalletRepository;
