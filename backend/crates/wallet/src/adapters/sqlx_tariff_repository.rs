//! SQLx implementation of TariffRepository port.

use crate::application::ports::TariffRepository;
use crate::domain::{DomainError, Tariff};
use async_trait::async_trait;
use serde_json;
use sqlx::{PgPool, Row};

/// SQLx-backed tariff repository.
pub struct SqlxTariffRepository {
    pool: PgPool,
}

impl SqlxTariffRepository {
    pub fn new(pool: PgPool) -> Self {
        Self { pool }
    }
}

#[async_trait]
impl TariffRepository for SqlxTariffRepository {
    async fn find_by_operation_code(
        &self,
        operation_code: &str,
    ) -> Result<Option<Tariff>, DomainError> {
        let row = sqlx::query(
            "SELECT operation_code, cost, platforms, active
             FROM tariffs
             WHERE operation_code = $1",
        )
        .bind(operation_code)
        .fetch_optional(&self.pool)
        .await
        .map_err(|e| {
            tracing::error!(
                error = %e,
                operation_code = %operation_code,
                "failed to fetch tariff"
            );
            DomainError::Database(e.to_string())
        })?;

        Ok(row.map(|row| Tariff {
            operation_code: row.get("operation_code"),
            cost: row.get::<i64, _>("cost"),
            platforms: serde_json::from_value(row.get::<serde_json::Value, _>("platforms"))
                .unwrap_or_default(),
            active: row.get("active"),
        }))
    }

    async fn list_active(&self) -> Result<Vec<Tariff>, DomainError> {
        let rows = sqlx::query(
            "SELECT operation_code, cost, platforms, active
             FROM tariffs
             WHERE active = true
             ORDER BY operation_code",
        )
        .fetch_all(&self.pool)
        .await
        .map_err(|e| {
            tracing::error!(error = %e, "failed to list active tariffs");
            DomainError::Database(e.to_string())
        })?;

        Ok(rows
            .into_iter()
            .map(|row| Tariff {
                operation_code: row.get("operation_code"),
                cost: row.get::<i64, _>("cost"),
                platforms: serde_json::from_value(row.get::<serde_json::Value, _>("platforms"))
                    .unwrap_or_default(),
                active: row.get("active"),
            })
            .collect())
    }
}
