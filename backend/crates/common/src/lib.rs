//! Shared transport-level building blocks for every DocuFlow service
//! (ARCHITECTURE.md §2): config loading, health routes, tracing init, metrics.
//! NO business logic and NO cross-service types belong here.

pub mod adapters;
pub mod config;
pub mod health;
pub mod idempotency;
pub mod metrics;
pub mod tracing;

/// Init structured logging once per process. Level from `DOCUFLOW_LOG_LEVEL`
/// or `RUST_LOG`, default `info` (ENV.md §2.1).
pub fn init_tracing() {
    crate::tracing::init_tracing("docuflow-service");
}
