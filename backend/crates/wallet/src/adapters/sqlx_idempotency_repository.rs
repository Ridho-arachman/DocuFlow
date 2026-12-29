//! SQLx implementation of IdempotencyRepository port.
//! Stores cached responses for idempotent operations (T-020, DATABASE.md §3.5).

use crate::application::ports::{CachedResponse, IdempotencyRepository};
use crate::domain::DomainError;
use async_trait::async_trait;
use sqlx::{PgPool, Row};
use uuid::Uuid;

/// SQLx-backed idempotency repository.
pub struct SqlxIdempotencyRepository {
    pool: PgPool,
}

impl SqlxIdempotencyRepository {
    pub fn new(pool: PgPool) -> Self {
        Self { pool }
    }
}

#[async_trait]
impl IdempotencyRepository for SqlxIdempotencyRepository {
    async fn find(
        &self,
        user_id: Uuid,
        operation: &str,
        key: &str,
    ) -> Result<Option<CachedResponse>, DomainError> {
        let row = sqlx::query(
            "SELECT response_status, response_body, created_at, expires_at
             FROM idempotency_keys
             WHERE user_id = $1 AND operation = $2 AND key = $3 AND expires_at > NOW()",
        )
        .bind(user_id)
        .bind(operation)
        .bind(key)
        .fetch_optional(&self.pool)
        .await
        .map_err(|e| {
            tracing::error!(error = %e, user_id = %user_id, key = %key, "failed to fetch idempotency key");
            DomainError::IdempotencyKeyConflict(key.to_string())
        })?;

        Ok(row.map(|row| CachedResponse {
            status: row.get("response_status"),
            body: row.get("response_body"),
            created_at: row.get("created_at"),
            expires_at: row.get("expires_at"),
        }))
    }

    async fn store(
        &self,
        user_id: Uuid,
        operation: &str,
        key: &str,
        response_status: i32,
        response_body: serde_json::Value,
        ttl: chrono::Duration,
    ) -> Result<(), DomainError> {
        let expires_at = chrono::Utc::now() + ttl;

        sqlx::query(
            "INSERT INTO idempotency_keys (user_id, operation, key, response_status, response_body, expires_at)
             VALUES ($1, $2, $3, $4, $5, $6)
             ON CONFLICT (user_id, operation, key) DO NOTHING",
        )
        .bind(user_id)
        .bind(operation)
        .bind(key)
        .bind(response_status)
        .bind(response_body)
        .bind(expires_at)
        .execute(&self.pool)
        .await
        .map_err(|e| {
            tracing::error!(error = %e, user_id = %user_id, key = %key, "failed to store idempotency key");
            DomainError::IdempotencyKeyConflict(key.to_string())
        })?;

        Ok(())
    }

    async fn exists(&self, user_id: Uuid, operation: &str, key: &str) -> Result<bool, DomainError> {
        let row = sqlx::query(
            "SELECT 1 FROM idempotency_keys
             WHERE user_id = $1 AND operation = $2 AND key = $3 AND expires_at > NOW()",
        )
        .bind(user_id)
        .bind(operation)
        .bind(key)
        .fetch_optional(&self.pool)
        .await
        .map_err(|e| {
            tracing::error!(error = %e, user_id = %user_id, key = %key, "failed to check idempotency key");
            DomainError::IdempotencyKeyConflict(key.to_string())
        })?;

        Ok(row.is_some())
    }
}
