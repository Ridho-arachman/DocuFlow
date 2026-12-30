//! SQLx implementation of LedgerRepository port.
//! Append-only ledger with dedup guard (T-021, ADR 006). Appends happen inside
//! the caller's transaction so the ledger append + wallet balance update are
//! atomic (ADR 002 §1, DATABASE.md §6).

use crate::application::ports::LedgerRepository;
use crate::domain::{DomainError, LedgerEntry, TransactionType};
use async_trait::async_trait;
use sqlx::{postgres::Postgres, PgPool, Row, Transaction};
use std::str::FromStr;
use uuid::Uuid;

/// SQLx-backed ledger repository.
pub struct SqlxLedgerRepository {
    pool: PgPool,
}

impl SqlxLedgerRepository {
    pub fn new(pool: PgPool) -> Self {
        Self { pool }
    }
}

#[async_trait]
impl LedgerRepository for SqlxLedgerRepository {
    /// Append a new ledger entry inside `tx`.
    ///
    /// The dedup trigger (T-021) will insert into wallet_ledger_dedup and
    /// reject duplicates with unique_violation (SQLSTATE 23505).
    async fn append(
        &self,
        tx: &mut Transaction<'_, Postgres>,
        entry: &LedgerEntry,
    ) -> Result<(), DomainError> {
        sqlx::query(
            "INSERT INTO wallet_ledger (id, user_id, amount, transaction_type, reference_id, created_at)
             VALUES ($1, $2, $3, $4, $5, $6)",
        )
        .bind(entry.id)
        .bind(entry.user_id)
        .bind(entry.amount)
        .bind(entry.transaction_type.as_str())
        .bind(&entry.reference_id)
        .bind(entry.created_at)
        .execute(&mut **tx)
        .await
        .map_err(|e| {
            // Check for unique violation (23505) from dedup trigger
            if let Some(db_err) = e.as_database_error() {
                if db_err.code().as_deref() == Some("23505") {
                    tracing::warn!(
                        error = %e,
                        reference_id = %entry.reference_id,
                        transaction_type = %entry.transaction_type.as_str(),
                        "ledger entry already exists (dedup guard)"
                    );
                    return DomainError::LedgerEntryExists(
                        entry.reference_id.clone(),
                        entry.transaction_type.as_str().to_string(),
                    );
                }
            }

            tracing::error!(error = %e, "failed to append ledger entry");
            DomainError::LedgerEntryExists(
                entry.reference_id.clone(),
                entry.transaction_type.as_str().to_string(),
            )
        })?;

        Ok(())
    }

    async fn find_by_reference(
        &self,
        reference_id: &str,
        transaction_type: TransactionType,
    ) -> Result<Option<LedgerEntry>, DomainError> {
        let row = sqlx::query(
            "SELECT id, user_id, amount, transaction_type, reference_id, created_at
             FROM wallet_ledger
             WHERE reference_id = $1 AND transaction_type = $2",
        )
        .bind(reference_id)
        .bind(transaction_type.as_str())
        .fetch_optional(&self.pool)
        .await
        .map_err(|e| {
            tracing::error!(error = %e, reference_id = %reference_id, "failed to fetch ledger entry");
            DomainError::LedgerEntryExists(
                reference_id.to_string(),
                transaction_type.as_str().to_string(),
            )
        })?;

        Ok(row.map(|row| {
            let tx_type_str: String = row.get("transaction_type");
            LedgerEntry {
                id: row.get("id"),
                user_id: row.get("user_id"),
                amount: row.get("amount"),
                transaction_type: TransactionType::from_str(&tx_type_str)
                    .expect("valid transaction_type in DB"),
                reference_id: row.get("reference_id"),
                created_at: row.get("created_at"),
            }
        }))
    }

    async fn find_by_user_id(
        &self,
        user_id: Uuid,
        limit: i64,
        offset: i64,
    ) -> Result<Vec<LedgerEntry>, DomainError> {
        let rows = sqlx::query(
            "SELECT id, user_id, amount, transaction_type, reference_id, created_at
             FROM wallet_ledger
             WHERE user_id = $1
             ORDER BY created_at DESC
             LIMIT $2 OFFSET $3",
        )
        .bind(user_id)
        .bind(limit)
        .bind(offset)
        .fetch_all(&self.pool)
        .await
        .map_err(|e| {
            tracing::error!(error = %e, user_id = %user_id, "failed to fetch ledger entries");
            DomainError::WalletNotFound(user_id)
        })?;

        Ok(rows
            .into_iter()
            .map(|row| {
                let tx_type_str: String = row.get("transaction_type");
                LedgerEntry {
                    id: row.get("id"),
                    user_id: row.get("user_id"),
                    amount: row.get("amount"),
                    transaction_type: TransactionType::from_str(&tx_type_str)
                        .expect("valid transaction_type in DB"),
                    reference_id: row.get("reference_id"),
                    created_at: row.get("created_at"),
                }
            })
            .collect())
    }

    async fn sum_by_user_id(&self, user_id: Uuid) -> Result<i64, DomainError> {
        // Sum all ledger amounts for a user (for balance reconciliation).
        // sum(BIGINT) is NUMERIC in PostgreSQL; cast back to BIGINT.
        let row = sqlx::query(
            "SELECT COALESCE(SUM(amount), 0)::BIGINT AS total FROM wallet_ledger WHERE user_id = $1",
        )
        .bind(user_id)
        .fetch_one(&self.pool)
        .await
        .map_err(|e| {
            tracing::error!(error = %e, user_id = %user_id, "failed to sum ledger amounts");
            DomainError::WalletNotFound(user_id)
        })?;

        Ok(row.get("total"))
    }
}
