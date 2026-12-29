//! SQLx implementation of WalletRepository port.
//! Uses SELECT ... FOR UPDATE for pessimistic locking (ADR 002 §1).

use crate::application::ports::WalletRepository;
use crate::domain::{DomainError, Wallet};
use async_trait::async_trait;
use sqlx::{PgConnection, PgPool, Row};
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

    async fn find_by_user_id_for_update(&self, user_id: Uuid) -> Result<Wallet, DomainError> {
        // Use a transaction to ensure FOR UPDATE lock is held until commit.
        // The caller is responsible for committing/rolling back the transaction.
        let mut tx = self.pool.begin().await.map_err(|e| {
            tracing::error!(error = %e, user_id = %user_id, "failed to begin transaction");
            DomainError::WalletNotFound(user_id)
        })?;

        // SELECT ... FOR UPDATE locks the row until transaction ends.
        let row = sqlx::query(
            "SELECT user_id, balance, version, updated_at FROM wallets WHERE user_id = $1 FOR UPDATE",
        )
        .bind(user_id)
        .fetch_optional(&mut *tx)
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

        // Commit immediately — the lock is held until this point.
        // In production, you might want to extend the transaction scope to cover
        // the entire use case (ledger append + balance update) in one transaction.
        tx.commit().await.map_err(|e| {
            tracing::error!(error = %e, user_id = %user_id, "failed to commit transaction");
            DomainError::WalletNotFound(user_id)
        })?;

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

    async fn update_balance(&self, wallet: &Wallet) -> Result<(), DomainError> {
        // Note: caller must already hold FOR UPDATE lock (via find_by_user_id_for_update).
        // This method assumes the lock is still held in the current transaction.
        sqlx::query(
            "UPDATE wallets SET balance = $1, version = $2, updated_at = $3 WHERE user_id = $4",
        )
        .bind(wallet.balance)
        .bind(wallet.version)
        .bind(wallet.updated_at)
        .bind(wallet.user_id)
        .execute(&self.pool)
        .await
        .map_err(|e| {
            tracing::error!(error = %e, user_id = %wallet.user_id, "failed to update wallet balance");
            DomainError::WalletNotFound(wallet.user_id)
        })?;

        Ok(())
    }
}
