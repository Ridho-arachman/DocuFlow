//! SQLx implementation of JobRepository port.

use crate::application::ports::{DomainError, JobRepository};
use crate::domain::{Job, JobStatus, JobStatusMachine};
use async_trait::async_trait;
use chrono::Utc;
use serde_json::Value;
use sqlx::{postgres::Postgres, PgPool, Row};
use uuid::Uuid;

/// SQLx-backed job repository.
pub struct SqlxJobRepository {
    pool: PgPool,
}

impl SqlxJobRepository {
    pub fn new(pool: PgPool) -> Self {
        Self { pool }
    }
}

#[async_trait]
impl JobRepository for SqlxJobRepository {
    async fn insert(&self, job: &Job) -> Result<(), DomainError> {
        sqlx::query(
            "INSERT INTO jobs (id, user_id, operation_code, status, source_object_key,
             result_object_key, input_size_bytes, credits_charged, failure_code,
             created_at, updated_at, completed_at)
             VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12)",
        )
        .bind(job.id)
        .bind(job.user_id)
        .bind(job.operation_code.as_str())
        .bind(job.status.as_str())
        .bind(&job.source_object_key)
        .bind(&job.result_object_key)
        .bind(job.input_size_bytes)
        .bind(job.credits_charged)
        .bind(&job.failure_code)
        .bind(job.created_at)
        .bind(job.updated_at)
        .bind(job.completed_at)
        .execute(&self.pool)
        .await
        .map_err(|e| DomainError::Database(e.to_string()))?;
        Ok(())
    }

    async fn find_by_id(&self, job_id: Uuid) -> Result<Option<Job>, DomainError> {
        let row = sqlx::query(
            "SELECT id, user_id, operation_code, status, source_object_key,
                    result_object_key, input_size_bytes, credits_charged,
                    failure_code, created_at, updated_at, completed_at
             FROM jobs WHERE id = $1",
        )
        .bind(job_id)
        .fetch_optional(&self.pool)
        .await
        .map_err(|e| DomainError::Database(e.to_string()))?;
        Ok(row.map(|r| row_to_job(&r)))
    }

    async fn find_by_id_and_user(
        &self,
        job_id: Uuid,
        user_id: Uuid,
    ) -> Result<Option<Job>, DomainError> {
        let row = sqlx::query(
            "SELECT id, user_id, operation_code, status, source_object_key,
                    result_object_key, input_size_bytes, credits_charged,
                    failure_code, created_at, updated_at, completed_at
             FROM jobs WHERE id = $1 AND user_id = $2",
        )
        .bind(job_id)
        .bind(user_id)
        .fetch_optional(&self.pool)
        .await
        .map_err(|e| DomainError::Database(e.to_string()))?;
        Ok(row.map(|r| row_to_job(&r)))
    }

    async fn update_status(
        &self,
        job_id: Uuid,
        status: JobStatus,
        failure_code: Option<&str>,
    ) -> Result<(), DomainError> {
        // Load current job to validate the transition via the domain state machine.
        let current = self.find_by_id(job_id).await?;
        let current = current.ok_or(DomainError::JobNotFound(job_id))?;
        let machine = JobStatusMachine;
        machine.transition(current.status, status).map_err(|_| {
            DomainError::InvalidTransition(format!(
                "{} → {}",
                current.status.as_str(),
                status.as_str()
            ))
        })?;

        let mut completed_at = current.completed_at;
        if status.is_terminal() && completed_at.is_none() {
            completed_at = Some(Utc::now());
        }

        sqlx::query(
            "UPDATE jobs
             SET status = $1, failure_code = $2, updated_at = $3, completed_at = $4
             WHERE id = $5",
        )
        .bind(status.as_str())
        .bind(failure_code)
        .bind(Utc::now())
        .bind(completed_at)
        .bind(job_id)
        .execute(&self.pool)
        .await
        .map_err(|e| DomainError::Database(e.to_string()))?;
        Ok(())
    }

    async fn set_result(&self, job_id: Uuid, result_object_key: String) -> Result<(), DomainError> {
        let current = self.find_by_id(job_id).await?;
        let current = current.ok_or(DomainError::JobNotFound(job_id))?;
        let machine = JobStatusMachine;
        machine
            .transition(current.status, JobStatus::Succeeded)
            .map_err(|_| {
                DomainError::InvalidTransition(format!("{} → SUCCEEDED", current.status.as_str()))
            })?;

        sqlx::query(
            "UPDATE jobs
             SET result_object_key = $1, status = 'SUCCEEDED',
                 updated_at = $2, completed_at = $3
             WHERE id = $4",
        )
        .bind(result_object_key)
        .bind(Utc::now())
        .bind(Utc::now())
        .bind(job_id)
        .execute(&self.pool)
        .await
        .map_err(|e| DomainError::Database(e.to_string()))?;
        Ok(())
    }

    async fn insert_outbox_event(
        &self,
        aggregate_type: &str,
        aggregate_id: Uuid,
        event_type: &str,
        payload: &Value,
    ) -> Result<(), DomainError> {
        sqlx::query(
        "INSERT INTO outbox_events (id, aggregate_type, aggregate_id, event_type, payload, status)
         VALUES ($1, $2, $3, $4, $5, 'PENDING')",
    )
    .bind(Uuid::new_v4())
    .bind(aggregate_type)
    .bind(aggregate_id)
    .bind(event_type)
    .bind(payload)
    .execute(&self.pool)
    .await
    .map_err(|e| DomainError::Database(e.to_string()))?;
        Ok(())
    }

    async fn mark_queued_with_outbox(
        &self,
        job_id: Uuid,
        event_type: &str,
        payload: &Value,
    ) -> Result<(), DomainError> {
        let mut tx = self
            .pool
            .begin()
            .await
            .map_err(|e| DomainError::Database(e.to_string()))?;
        // QUEUED transition (current must be DEBITING — validated by state machine).
        let current = sqlx::query("SELECT status FROM jobs WHERE id = $1 FOR UPDATE")
            .bind(job_id)
            .fetch_optional(&mut *tx)
            .await
            .map_err(|e| DomainError::Database(e.to_string()))?;
        let current = current.ok_or(DomainError::JobNotFound(job_id))?;
        let status_str: String = current.get("status");
        let machine = JobStatusMachine;
        machine
            .transition(
                JobStatus::from_code(&status_str).expect("valid status"),
                JobStatus::Queued,
            )
            .map_err(|_| DomainError::InvalidTransition(format!("{status_str} → QUEUED")))?;
        sqlx::query("UPDATE jobs SET status = 'QUEUED', updated_at = $1 WHERE id = $2")
            .bind(Utc::now())
            .bind(job_id)
            .execute(&mut *tx)
            .await
            .map_err(|e| DomainError::Database(e.to_string()))?;
        sqlx::query(
        "INSERT INTO outbox_events (id, aggregate_type, aggregate_id, event_type, payload, status)
         VALUES ($1, 'JOB', $2, $3, $4, 'PENDING')",
    )
    .bind(Uuid::new_v4())
    .bind(job_id)
    .bind(event_type)
    .bind(payload)
    .execute(&mut *tx)
    .await
    .map_err(|e| DomainError::Database(e.to_string()))?;
        tx.commit()
            .await
            .map_err(|e| DomainError::Database(e.to_string()))?;
        Ok(())
    }
}

fn row_to_job(row: &sqlx::postgres::PgRow) -> Job {
    let status_str: String = row.get("status");
    Job {
        id: row.get("id"),
        user_id: row.get("user_id"),
        operation_code: row.get::<String, _>("operation_code"),
        status: JobStatus::from_code(&status_str).expect("valid job status in DB"),
        source_object_key: row.get("source_object_key"),
        result_object_key: row.get("result_object_key"),
        input_size_bytes: row.get::<i64, _>("input_size_bytes"),
        credits_charged: row.get::<i64, _>("credits_charged"),
        failure_code: row.get("failure_code"),
        created_at: row.get("created_at"),
        updated_at: row.get("updated_at"),
        completed_at: row.get("completed_at"),
    }
}

// Postgres import used for the row type; kept for clarity.
#[allow(dead_code)]
fn _pg_marker(_: Postgres) {}
