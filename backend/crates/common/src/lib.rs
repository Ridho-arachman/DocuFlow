//! Shared transport-level building blocks for every DocuFlow service
//! (ARCHITECTURE.md §2): config loading, health routes, tracing init.
//! NO business logic and NO cross-service types belong here.

pub mod config;
pub mod health;

use tracing_subscriber::{fmt, EnvFilter};

/// Init structured logging once per process. Level from `DOCUFLOW_LOG_LEVEL`
/// or `RUST_LOG`, default `info` (ENV.md §2.1).
pub fn init_tracing() {
    let filter = EnvFilter::try_from_env("DOCUFLOW_LOG_LEVEL")
        .or_else(|_| EnvFilter::try_from_default_env())
        .unwrap_or_else(|_| EnvFilter::new("info"));
    fmt().with_env_filter(filter).init();
}