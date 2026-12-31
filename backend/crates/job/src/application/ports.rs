//! Job use cases and ports (traits). Owns the service-local transaction
//! boundary; no HTTP/queue types in signatures (CODE_STYLE.md §2).

use crate::domain::{Job, JobStatus};
use async_trait::async_trait;
use chrono::{DateTime, Utc};
use serde_json::Value;
use thiserror::Error;
use uuid::Uuid;

// ━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━
// Port: JobRepository
// ━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━

#[async_trait]
pub trait JobRepository: Send + Sync {
    /// Insert a new job (status UPLOAD_PENDING).
    async fn insert(&self, job: &Job) -> Result<(), DomainError>;

    /// Find a job by id (no ownership check).
    async fn find_by_id(&self, job_id: Uuid) -> Result<Option<Job>, DomainError>;

    /// Find a job by id scoped to a user (ownership; returns None for others).
    async fn find_by_id_and_user(
        &self,
        job_id: Uuid,
        user_id: Uuid,
    ) -> Result<Option<Job>, DomainError>;

    /// Transition job status (validated by the domain state machine).
    async fn update_status(
        &self,
        job_id: Uuid,
        status: JobStatus,
        failure_code: Option<&str>,
    ) -> Result<(), DomainError>;

    /// Set the processed result object key and mark succeeded.
    async fn set_result(&self, job_id: Uuid, result_object_key: String) -> Result<(), DomainError>;

    /// Insert an outbox event row (caller commits it in its transaction).
    async fn insert_outbox_event(
        &self,
        aggregate_type: &str,
        aggregate_id: Uuid,
        event_type: &str,
        payload: &Value,
    ) -> Result<(), DomainError>;

    /// Atomically mark a job `QUEUED` and insert an outbox event in one
    /// job_db transaction (DATABASE.md §6).
    async fn mark_queued_with_outbox(
        &self,
        job_id: Uuid,
        event_type: &str,
        payload: &Value,
    ) -> Result<(), DomainError>;
}

// ━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━
// Port: InternalWalletClient (job → wallet service, API.md §10)
// ━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━

/// Result of `GET /internal/v1/debits/{job_id}` reconciliation.
#[derive(Debug, Clone)]
pub struct DebitStatus {
    pub debited: bool,
    pub balance: Option<i64>,
}

/// Result of `POST /internal/v1/debit`.
#[derive(Debug, Clone)]
pub struct DebitResult {
    pub debited: bool,
    pub balance: i64,
}

/// Result of `POST /internal/v1/refund`.
#[derive(Debug, Clone)]
pub struct RefundResult {
    pub refunded: bool,
    pub balance: i64,
}

/// A credit tariff (PRD §4.1).
#[derive(Debug, Clone)]
pub struct Tariff {
    pub operation_code: String,
    pub cost: i64,
    pub platforms: Vec<String>,
    pub active: bool,
}

#[async_trait]
pub trait InternalWalletClient: Send + Sync {
    /// Debit `amount` for `job_id` (idempotent by job_id).
    async fn debit(
        &self,
        user_id: Uuid,
        job_id: Uuid,
        amount: i64,
        operation_code: &str,
    ) -> Result<DebitResult, WalletClientError>;

    /// Refund `amount` for `job_id` (idempotent by job_id).
    async fn refund(
        &self,
        user_id: Uuid,
        job_id: Uuid,
        amount: i64,
    ) -> Result<RefundResult, WalletClientError>;

    /// Reconciliation: was `job_id` debited?
    async fn debit_status(&self, job_id: Uuid) -> Result<DebitStatus, WalletClientError>;

    /// Current balance of `user_id` (credit sufficiency check at init).
    async fn balance(&self, user_id: Uuid) -> Result<i64, WalletClientError>;

    /// List active credit tariffs (used to validate operation_code at init).
    async fn list_tariffs(&self) -> Result<Vec<Tariff>, WalletClientError>;
}

/// Errors from the internal wallet client (infra / upstream).
#[derive(Debug, Error)]
pub enum WalletClientError {
    #[error("wallet service unavailable: {0}")]
    Unavailable(String),
    #[error("insufficient balance: have {have}, need {need}")]
    InsufficientBalance { have: i64, need: i64 },
    #[error("wallet error: {0}")]
    Other(String),
}

// ━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━
// Port: Clock
// ━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━

/// Current time (injectable for testing).
#[async_trait]
pub trait Clock: Send + Sync {
    async fn now(&self) -> DateTime<Utc>;
}

/// System clock: returns actual UTC now.
pub struct SystemClock;

#[async_trait]
impl Clock for SystemClock {
    async fn now(&self) -> DateTime<Utc> {
        Utc::now()
    }
}

// ━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━
// Domain errors
// ━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━

#[derive(Debug, Error)]
pub enum DomainError {
    #[error("job not found: {0}")]
    JobNotFound(Uuid),
    #[error("operation code not supported: {0}")]
    UnsupportedOperation(String),
    #[error("insufficient balance: have {have}, need {need}")]
    InsufficientBalance { have: i64, need: i64 },
    #[error("invalid state transition: {0}")]
    InvalidTransition(String),
    #[error("storage error: {0}")]
    Storage(String),
    #[error("wallet error: {0}")]
    Wallet(String),
    #[error("database error: {0}")]
    Database(String),
}
