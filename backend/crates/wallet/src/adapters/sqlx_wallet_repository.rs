//! SQLx implementation of WalletRepository port.
//! Uses SELECT ... FOR UPDATE for pessimistic locking (ADR 002 §1). The lock is
//! held for the whole mutation (ledger append + balance update) inside a single
//! transaction, so concurrent debits cannot lose updates or drive the balance
//! negative (ADR 002 §1, DATABASE.md §6).

use crate::application::ports::WalletRepository;
use crate::domain::{DomainError, Wallet};
use async_trait::async_trait;
use sqlx::{postgres::Postgres, PgPool, Row, Transaction};
use uuid::Uuid;

/// SQLx-backed wallet repository.
pub struct SqlxWalletRepository {
    pool: PgPool,
}

impl SqlxWalletRepository {
    pub fn new(pool: PgPool) -> Self {
        Self { pool }
    }
}

#[async_trait]
impl WalletRepository for SqlxWalletRepository {
    async fn begin_transaction(&self) -> Result<Transaction<'_, Postgres>, DomainError> {
        self.pool
            .begin()
            .await
            .map_err(|e| DomainError::Database(e.to_string()))
    }

    async fn find_by_user_id(&self, user_id: Uuid) -> Result<Option<Wallet>, DomainError> {
        let row = sqlx::query(
            "SELECT user_id, balance, version, updated_at FROM wallets WHERE user_id = $1",
        )
        .bind(user_id)
        .fetch_optional(&self.pool)
        .await
        .map_err(|e| {
            tracing::error!(error = %e, user_id = %user_id, "failed to fetch wallet");
            DomainError::WalletNotFound(user_id)
        })?;

        Ok(row.map(|row| Wallet {
            user_id: row.get("user_id"),
            balance: row.get("balance"),
            version: row.get("version"),
            updated_at: row.get("updated_at"),
        }))
    }

    /// Lock the wallet row with FOR UPDATE inside `tx`. The caller must commit
    /// (or roll back) `tx` once the mutation is complete.
    async fn lock_wallet_for_update(
        &self,
        tx: &mut Transaction<'_, Postgres>,
        user_id: Uuid,
    ) -> Result<Wallet, DomainError> {
        let row = sqlx::query(
            "SELECT user_id, balance, version, updated_at FROM wallets WHERE user_id = $1 FOR UPDATE",
        )
        .bind(user_id)
        .fetch_optional(&mut **tx)
        .await
        .map_err(|e| {
            tracing::error!(error = %e, user_id = %user_id, "failed to lock wallet row");
            DomainError::WalletNotFound(user_id)
        })?;

        let wallet = row
            .map(|row| Wallet {
                user_id: row.get("user_id"),
                balance: row.get("balance"),
                version: row.get("version"),
                updated_at: row.get("updated_at"),
            })
            .ok_or(DomainError::WalletNotFound(user_id))?;

        Ok(wallet)
    }

    async fn create(&self, wallet: &Wallet) -> Result<(), DomainError> {
        sqlx::query(
            "INSERT INTO wallets (user_id, balance, version, updated_at) VALUES ($1, $2, $3, $4)",
        )
        .bind(wallet.user_id)
        .bind(wallet.balance)
        .bind(wallet.version)
        .bind(wallet.updated_at)
        .execute(&self.pool)
        .await
        .map_err(|e| {
            tracing::error!(error = %e, user_id = %wallet.user_id, "failed to create wallet");
            DomainError::WalletAlreadyExists(wallet.user_id)
        })?;

        Ok(())
    }

    /// Update wallet balance inside `tx` (caller already holds FOR UPDATE lock).
    async fn update_balance(
        &self,
        tx: &mut Transaction<'_, Postgres>,
        wallet: &Wallet,
    ) -> Result<(), DomainError> {
        // Note: caller must hold FOR UPDATE lock (see lock_wallet_for_update).
        sqlx::query(
            "UPDATE wallets SET balance = $1, version = $2, updated_at = $3 WHERE user_id = $4",
        )
        .bind(wallet.balance)
        .bind(wallet.version)
        .bind(wallet.updated_at)
        .bind(wallet.user_id)
        .execute(&mut **tx)
        .await
        .map_err(|e| {
            tracing::error!(error = %e, user_id = %wallet.user_id, "failed to update wallet balance");
            DomainError::WalletNotFound(wallet.user_id)
        })?;

        Ok(())
    }
}
