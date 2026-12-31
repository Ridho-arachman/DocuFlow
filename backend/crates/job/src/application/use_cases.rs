//! Job use cases: init, confirm, get status.
//! Orchestrates the upload → debit → queue saga (ADR 002) using ports.

use crate::application::ports::{
    DebitResult, InternalWalletClient, JobRepository, WalletClientError,
};
use crate::domain::{Job, JobStatus, JobStatusMachine};
use async_trait::async_trait;
use docuflow_common::adapters::s3::ObjectStoragePort;
use serde::{Deserialize, Serialize};
use std::sync::Arc;
use uuid::Uuid;

// ━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━
// Use-case traits (object-safe for Axum state)
// ━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━

#[async_trait]
pub trait InitJobUseCase: Send + Sync {
    async fn execute(&self, input: InitJobInput) -> Result<InitJobOutput, UseCaseError>;
}

#[async_trait]
pub trait ConfirmJobUseCase: Send + Sync {
    async fn execute(&self, input: ConfirmJobInput) -> Result<ConfirmJobOutput, UseCaseError>;
}

#[async_trait]
pub trait GetJobUseCase: Send + Sync {
    async fn execute(&self, input: GetJobInput) -> Result<JobDto, UseCaseError>;
}

// ━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━
// Input / output DTOs
// ━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━

#[derive(Clone, Debug)]
pub struct InitJobInput {
    pub user_id: Uuid,
    pub operation_code: String,
    pub filename: String,
    pub mime_type: String,
    pub size_bytes: i64,
    /// Max upload size in bytes (from config; PRD §9 limit, TBD → safe default).
    pub max_upload_bytes: i64,
}

#[derive(Clone, Debug, serde::Serialize)]
pub struct InitJobOutput {
    pub job_id: String,
    pub presigned_upload_url: String,
    pub expires_in_seconds: u64,
    pub status: String,
}

#[derive(Clone, Debug)]
pub struct ConfirmJobInput {
    pub job_id: Uuid,
    pub user_id: Uuid,
}

#[derive(Clone, Debug, serde::Serialize)]
pub struct ConfirmJobOutput {
    pub job_id: String,
    pub status: String,
    pub credits_charged: i64,
    pub balance: i64,
}

#[derive(Clone, Debug)]
pub struct GetJobInput {
    pub job_id: Uuid,
    pub user_id: Uuid,
}

#[derive(Clone, Debug, serde::Serialize)]
pub struct JobDto {
    pub job_id: String,
    pub user_id: String,
    pub operation_code: String,
    pub status: String,
    pub source_object_key: String,
    pub result_object_key: Option<String>,
    pub input_size_bytes: i64,
    pub credits_charged: i64,
    pub failure_code: Option<String>,
    pub created_at: String,
    pub updated_at: String,
    pub completed_at: Option<String>,
}

// ━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━
// Use-case errors
// ━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━

#[derive(Debug)]
pub enum UseCaseError {
    JobNotFound,
    UnsupportedOperation,
    InsufficientBalance { have: i64, need: i64 },
    InvalidTransition,
    FileNotFound,
    SizeExceeded { size: i64, max: i64 },
    Storage(String),
    Wallet(String),
    Database(String),
}

// ━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━
// InitJob
// ━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━

pub struct InitJob {
    pub jobs: Arc<dyn JobRepository>,
    pub wallet: Arc<dyn InternalWalletClient>,
    pub storage: Arc<dyn ObjectStoragePort>,
    pub clock: Arc<dyn crate::application::ports::Clock>,
}

#[async_trait]
impl InitJobUseCase for InitJob {
    async fn execute(&self, input: InitJobInput) -> Result<InitJobOutput, UseCaseError> {
        // 1. Validate operation code against wallet tariffs (authoritative cost).
        let tariffs = self
            .wallet
            .list_tariffs()
            .await
            .map_err(|e| UseCaseError::Wallet(format!("failed to load tariffs: {e}")))?;
        let tariff = tariffs
            .iter()
            .find(|t| t.operation_code == input.operation_code && t.active)
            .ok_or(UseCaseError::UnsupportedOperation)?;
        let cost = tariff.cost;

        // 2. File constraints (size).
        if input.size_bytes > input.max_upload_bytes {
            return Err(UseCaseError::SizeExceeded {
                size: input.size_bytes,
                max: input.max_upload_bytes,
            });
        }

        // 3. Credit sufficiency (PRD §4.1: validate at init).
        let have = self
            .wallet
            .balance(input.user_id)
            .await
            .map_err(|e| UseCaseError::Wallet(format!("balance check failed: {e}")))?;
        if have < cost {
            return Err(UseCaseError::InsufficientBalance { have, need: cost });
        }

        // 4. Create job (server-generated UUIDs; client filename never a key).
        let job_id = Uuid::new_v4();
        let source_object_key = Uuid::new_v4().to_string();
        let now = self.clock.now().await;
        let job = Job::new(
            job_id,
            input.user_id,
            &input.operation_code,
            source_object_key.clone(),
            input.size_bytes,
            cost,
            now,
        );
        self.jobs
            .insert(&job)
            .await
            .map_err(|e| UseCaseError::Database(format!("failed to insert job: {e}")))?;

        // 5. Presigned PUT URL (client uploads directly to storage).
        let presigned_url = self
            .storage
            .presigned_put(
                docuflow_common::adapters::s3::S3Client::RAW_BUCKET,
                &source_object_key,
                &input.mime_type,
                docuflow_common::adapters::s3::S3Client::PRESIGNED_URL_SECONDS,
            )
            .await
            .map_err(|e| UseCaseError::Storage(format!("presign failed: {e}")))?;

        Ok(InitJobOutput {
            job_id: job_id.to_string(),
            presigned_upload_url: presigned_url,
            expires_in_seconds: docuflow_common::adapters::s3::S3Client::PRESIGNED_URL_SECONDS,
            status: JobStatus::UploadPending.as_str().to_string(),
        })
    }
}

// ━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━
// ConfirmJob (saga: DEBITING commit → wallet debit → QUEUED + outbox)
// ━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━

pub struct ConfirmJob {
    pub jobs: Arc<dyn JobRepository>,
    pub wallet: Arc<dyn InternalWalletClient>,
    pub storage: Arc<dyn ObjectStoragePort>,
}

#[async_trait]
impl ConfirmJobUseCase for ConfirmJob {
    async fn execute(&self, input: ConfirmJobInput) -> Result<ConfirmJobOutput, UseCaseError> {
        // 1. Ownership-scoped read.
        let job = self
            .jobs
            .find_by_id_and_user(input.job_id, input.user_id)
            .await
            .map_err(|e| UseCaseError::Database(format!("job lookup failed: {e}")))?;
        let job = job.ok_or(UseCaseError::JobNotFound)?;

        // 2. Validate state: must be UPLOAD_PENDING or UPLOADED.
        if !matches!(job.status, JobStatus::UploadPending | JobStatus::Uploaded) {
            return Err(UseCaseError::InvalidTransition);
        }

        // 3. Verify the uploaded object exists in S3 (HEAD).
        let head = self
            .storage
            .head_object(
                docuflow_common::adapters::s3::S3Client::RAW_BUCKET,
                &job.source_object_key,
            )
            .await
            .map_err(|e| UseCaseError::Storage(format!("head object failed: {e}")))?;
        let Some(head) = head else {
            return Err(UseCaseError::FileNotFound);
        };
        // Size sanity: object must match declared input size.
        if head.content_length as i64 != job.input_size_bytes {
            return Err(UseCaseError::FileNotFound);
        }

        let cost = job.credits_charged;

        // 4. Commit UPLOADED → DEBITING BEFORE calling wallet (ADR 002 ordering).
        //    DEBITING is committed so a crash here is recoverable via the DEBITING sweep.
        self.jobs
            .update_status(input.job_id, JobStatus::Uploaded, None)
            .await
            .map_err(|e| UseCaseError::Database(format!("uploaded transition failed: {e}")))?;
        self.jobs
            .update_status(input.job_id, JobStatus::Debiting, None)
            .await
            .map_err(|e| UseCaseError::Database(format!("debiting transition failed: {e}")))?;

        // 5. Call wallet debit (idempotent by job_id).
        let debit_result = self
            .wallet
            .debit(input.user_id, input.job_id, cost, &job.operation_code)
            .await;

        match debit_result {
            Ok(DebitResult { balance, .. }) => {
                let payload = serde_json::json!({
                    "job_id": input.job_id,
                    "user_id": input.user_id,
                    "operation_code": job.operation_code,
                    "credits_charged": cost,
                });
                self.jobs
                    .mark_queued_with_outbox(input.job_id, "JobCreated", &payload)
                    .await
                    .map_err(|e| UseCaseError::Database(format!("queued+outbox failed: {e}")))?;
                Ok(ConfirmJobOutput {
                    job_id: input.job_id.to_string(),
                    status: JobStatus::Queued.as_str().to_string(),
                    credits_charged: cost,
                    balance,
                })
            }
            Err(WalletClientError::InsufficientBalance { have, need }) => {
                self.jobs
                    .update_status(
                        input.job_id,
                        JobStatus::Failed,
                        Some("INSUFFICIENT_BALANCE"),
                    )
                    .await
                    .map_err(|e| {
                        UseCaseError::Database(format!("failed transition failed: {e}"))
                    })?;
                Err(UseCaseError::InsufficientBalance { have, need })
            }
            Err(e) => Err(UseCaseError::Wallet(format!("debit failed: {e}"))),
        }
    }
}
// ━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━
// MarkJobSucceeded / MarkJobFailed (internal API used by processing worker)
// ━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━

#[async_trait]
pub trait MarkJobSucceededUseCase: Send + Sync {
    async fn execute(
        &self,
        input: MarkJobSucceededInput,
    ) -> Result<MarkJobSucceededOutput, UseCaseError>;
}

#[async_trait]
pub trait MarkJobFailedUseCase: Send + Sync {
    async fn execute(&self, input: MarkJobFailedInput)
        -> Result<MarkJobFailedOutput, UseCaseError>;
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct MarkJobSucceededInput {
    pub job_id: Uuid,
    pub result_object_key: String,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct MarkJobSucceededOutput {
    pub job_id: Uuid,
    pub status: String,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct MarkJobFailedInput {
    pub job_id: Uuid,
    pub failure_code: String,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct MarkJobFailedOutput {
    pub job_id: Uuid,
    pub status: String,
    pub failure_code: String,
}

pub struct MarkJobSucceeded {
    pub jobs: Arc<dyn JobRepository>,
}

#[async_trait]
impl MarkJobSucceededUseCase for MarkJobSucceeded {
    async fn execute(
        &self,
        input: MarkJobSucceededInput,
    ) -> Result<MarkJobSucceededOutput, UseCaseError> {
        self.jobs
            .set_result(input.job_id, input.result_object_key)
            .await
            .map_err(|e| UseCaseError::Database(format!("mark_succeeded failed: {e}")))?;
        Ok(MarkJobSucceededOutput {
            job_id: input.job_id,
            status: JobStatus::Succeeded.as_str().to_string(),
        })
    }
}

pub struct MarkJobFailed {
    pub jobs: Arc<dyn JobRepository>,
}

#[async_trait]
impl MarkJobFailedUseCase for MarkJobFailed {
    async fn execute(
        &self,
        input: MarkJobFailedInput,
    ) -> Result<MarkJobFailedOutput, UseCaseError> {
        // Load current job to validate transition (must be PROCESSING or QUEUED).
        let current = self
            .jobs
            .find_by_id(input.job_id)
            .await
            .map_err(|e| UseCaseError::Database(format!("job lookup failed: {e}")))?;
        let current = current.ok_or(UseCaseError::JobNotFound)?;
        let machine = JobStatusMachine;
        machine
            .transition(current.status, JobStatus::Failed)
            .map_err(|_| UseCaseError::InvalidTransition)?;

        self.jobs
            .update_status(input.job_id, JobStatus::Failed, Some(&input.failure_code))
            .await
            .map_err(|e| UseCaseError::Database(format!("mark_failed failed: {e}")))?;
        Ok(MarkJobFailedOutput {
            job_id: input.job_id,
            status: JobStatus::Failed.as_str().to_string(),
            failure_code: input.failure_code,
        })
    }
}

// ━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━
// GetJob

// ━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━
// GetJob
// ━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━

pub struct GetJob {
    pub jobs: Arc<dyn JobRepository>,
}

#[async_trait]
impl GetJobUseCase for GetJob {
    async fn execute(&self, input: GetJobInput) -> Result<JobDto, UseCaseError> {
        let job = self
            .jobs
            .find_by_id_and_user(input.job_id, input.user_id)
            .await
            .map_err(|e| UseCaseError::Database(format!("job lookup failed: {e}")))?;
        let job = job.ok_or(UseCaseError::JobNotFound)?;
        Ok(job_dto(&job))
    }
}

fn job_dto(job: &Job) -> JobDto {
    JobDto {
        job_id: job.id.to_string(),
        user_id: job.user_id.to_string(),
        operation_code: job.operation_code.clone(),
        status: job.status.as_str().to_string(),
        source_object_key: job.source_object_key.clone(),
        result_object_key: job.result_object_key.clone(),
        input_size_bytes: job.input_size_bytes,
        credits_charged: job.credits_charged,
        failure_code: job.failure_code.clone(),
        created_at: job.created_at.to_rfc3339(),
        updated_at: job.updated_at.to_rfc3339(),
        completed_at: job.completed_at.map(|t| t.to_rfc3339()),
    }
}
