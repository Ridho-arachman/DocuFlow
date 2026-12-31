//! Processing use cases and ports (traits). Owns the service-local transaction
//! boundary; no HTTP/queue types in signatures (CODE_STYLE.md §2).

use async_trait::async_trait;
use chrono::{DateTime, Utc};
use thiserror::Error;
use uuid::Uuid;

// ━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━
// Port: ProcessedMessagesPort (consumer idempotency)
// ━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━

/// Port: consumer idempotency via processed_messages (DATABASE.md §3.8).
#[async_trait]
pub trait ProcessedMessagesPort: Send + Sync {
    /// Record that a message was processed. Returns Ok(true) if newly recorded,
    /// Ok(false) if already processed (duplicate → skip effect).
    async fn record_processed(
        &self,
        consumer_name: &str,
        message_id: Uuid,
    ) -> Result<bool, DomainError>;

    /// Check if a message was already processed.
    async fn is_processed(
        &self,
        consumer_name: &str,
        message_id: Uuid,
    ) -> Result<bool, DomainError>;
}

// ━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━
// Port: ObjectStoragePort (S3 download/upload)
// ━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━

/// Port: object storage operations (S3-compatible, ADR 005).
#[async_trait]
pub trait ObjectStoragePort: Send + Sync {
    /// Download an object's bytes (raw upload from raw-uploads bucket).
    async fn get_object(&self, bucket: &str, key: &str) -> Result<Vec<u8>, DomainError>;

    /// Upload an object's bytes (processed result to processed-files bucket).
    async fn put_object(
        &self,
        bucket: &str,
        key: &str,
        body: Vec<u8>,
        content_type: &str,
    ) -> Result<(), DomainError>;
}

// ━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━
// Port: JobStatusPort (internal job API: POST /result, POST /fail)
// ━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━

/// Result of marking a job succeeded.
#[derive(Debug, Clone)]
pub struct JobSucceeded {
    pub job_id: Uuid,
    pub status: String,
}

/// Result of marking a job failed.
#[derive(Debug, Clone)]
pub struct JobFailed {
    pub job_id: Uuid,
    pub status: String,
    pub failure_code: String,
}

/// Result of refunding a job (POST /internal/v1/refund).
#[derive(Debug, Clone)]
pub struct JobRefunded {
    pub job_id: Uuid,
    pub balance: i64,
}

/// Port: job service internal API (API.md §10 internal endpoints).
#[async_trait]
pub trait JobStatusPort: Send + Sync {
    /// Mark job SUCCEEDED + result_object_key (POST /internal/v1/jobs/{id}/result).
    async fn mark_succeeded(
        &self,
        job_id: Uuid,
        result_object_key: String,
    ) -> Result<JobSucceeded, DomainError>;

    /// Mark job FAILED + failure_code (POST /internal/v1/jobs/{id}/fail).
    async fn mark_failed(
        &self,
        job_id: Uuid,
        failure_code: String,
    ) -> Result<JobFailed, DomainError>;
}

/// Port: wallet refund (POST /internal/v1/refund).
#[async_trait]
pub trait WalletRefundPort: Send + Sync {
    /// Refund job_id credits via wallet service (idempotent by job_id).
    async fn refund(
        &self,
        job_id: Uuid,
        user_id: Uuid,
        amount: i64,
    ) -> Result<JobRefunded, DomainError>;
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
    #[error("storage error: {0}")]
    Storage(String),
    #[error("job service error: {0}")]
    JobService(String),
    #[error("database error: {0}")]
    Database(String),
    #[error("processing error: {0}")]
    Processing(String),
}
