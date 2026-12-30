//! SQLx implementation of ProcessedMessagesPort (consumer idempotency).
//! Insert happens in the same transaction as the job effect (DATABASE.md §3.8).

use crate::application::ports::{DomainError, ProcessedMessagesPort};
use async_trait::async_trait;
use sqlx::PgPool;
use uuid::Uuid;

/// SQLx-backed processed_messages repository.
pub struct SqlxProcessedMessages {
    pool: PgPool,
}

impl SqlxProcessedMessages {
    pub fn new(pool: PgPool) -> Self {
        Self { pool }
    }
}

#[async_trait]
impl ProcessedMessagesPort for SqlxProcessedMessages {
    async fn record_processed(
        &self,
        consumer_name: &str,
        message_id: Uuid,
    ) -> Result<bool, DomainError> {
        // Insert (consumer_name, message_id) PK. Conflict → already processed.
        let result = sqlx::query(
            "INSERT INTO processed_messages (consumer_name, message_id, processed_at)
             VALUES ($1, $2, NOW())
             ON CONFLICT (consumer_name, message_id) DO NOTHING",
        )
        .bind(consumer_name)
        .bind(message_id)
        .execute(&self.pool)
        .await
        .map_err(|e| DomainError::Database(e.to_string()))?;

        Ok(result.rows_affected() > 0)
    }

    async fn is_processed(
        &self,
        consumer_name: &str,
        message_id: Uuid,
    ) -> Result<bool, DomainError> {
        let exists: Option<i64> = sqlx::query_scalar(
            "SELECT 1 FROM processed_messages
             WHERE consumer_name = $1 AND message_id = $2",
        )
        .bind(consumer_name)
        .bind(message_id)
        .fetch_optional(&self.pool)
        .await
        .map_err(|e| DomainError::Database(e.to_string()))?;

        Ok(exists.is_some())
    }
}
