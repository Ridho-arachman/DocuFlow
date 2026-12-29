//! Wallet application ports (traits). Owns the service-local transaction
//! boundary; no HTTP/queue types in signatures (CODE_STYLE.md §2).

use crate::domain::{DomainError, LedgerEntry, TransactionType, Wallet};
use async_trait::async_trait;
use chrono::{DateTime, Utc};
use uuid::Uuid;

/// Port: persist and query wallets with pessimistic locking support.
/// 
/// The repository owns the transaction boundary for wallet mutations.
/// All methods that mutate wallet state MUST use SELECT ... FOR UPDATE
/// to prevent race conditions (ADR 002 §1).
#[async_trait]
pub trait WalletRepository: Send + Sync {
    /// Find a wallet by user_id (no lock).
    async fn find_by_user_id(&self, user_id: Uuid) -> Result<Option<Wallet>, DomainError>;

    /// Find a wallet by user_id with FOR UPDATE lock (pessimistic locking).
    /// 
    /// This method MUST be called within a transaction that will be committed
    /// or rolled back by the caller. The lock prevents concurrent mutations
    /// until the transaction completes.
    async fn find_by_user_id_for_update(&self, user_id: Uuid) -> Result<Wallet, DomainError>;

    /// Create a new wallet for a user.
    async fn create(&self, wallet: &Wallet) -> Result<(), DomainError>;

    /// Update wallet balance (assumes caller already holds FOR UPDATE lock).
    /// 
    /// The wallet's version field is incremented automatically.
    async fn update_balance(&self, wallet: &Wallet) -> Result<(), DomainError>;
}

/// Port: persist and query ledger entries (immutable audit trail).
/// 
/// The ledger is append-only: no UPDATE or DELETE operations.
/// Dedup guard (T-021, ADR 006): (reference_id, transaction_type) must be
/// unique across all partitions, enforced by wallet_ledger_dedup table + trigger.
#[async_trait]
pub trait LedgerRepository: Send + Sync {
    /// Append a new ledger entry.
    /// 
    /// The dedup guard will reject duplicates (same reference_id + transaction_type)
    /// with a unique_violation error (SQLSTATE 23505).
    async fn append(&self, entry: &LedgerEntry) -> Result<(), DomainError>;

    /// Find ledger entries by reference_id and transaction_type.
    /// 
    /// Used for reconciliation and double-spend detection.
    async fn find_by_reference(
        &self,
        reference_id: &str,
        transaction_type: TransactionType,
    ) -> Result<Option<LedgerEntry>, DomainError>;

    /// Find all ledger entries for a user, ordered by created_at DESC.
    async fn find_by_user_id(
        &self,
        user_id: Uuid,
        limit: i64,
        offset: i64,
    ) -> Result<Vec<LedgerEntry>, DomainError>;

    /// Sum ledger amounts for a user (for balance reconciliation).
    /// 
    /// Returns the sum of all ledger amounts (positive for TOPUP/REFUND,
    /// negative for DEBIT).
    async fn sum_by_user_id(&self, user_id: Uuid) -> Result<i64, DomainError>;
}

/// Port: idempotency keys for top-up operations (T-020, DATABASE.md §3.5).
/// 
/// Scope: (user_id, operation, key) per PRD §5.
/// Internal money calls (job → wallet debit/refund) do NOT use this table:
/// their idempotency is the ledger unique constraint on job_id.
#[async_trait]
pub trait IdempotencyRepository: Send + Sync {
    /// Check if an idempotency key exists and return the cached response.
    /// 
    /// Returns:
    /// - Ok(Some(response)) if key exists and response is cached
    /// - Ok(None) if key does not exist or response expired
    async fn find(
        &self,
        user_id: Uuid,
        operation: &str,
        key: &str,
    ) -> Result<Option<CachedResponse>, DomainError>;

    /// Store an idempotency key with its response.
    /// 
    /// The key expires after `ttl` seconds.
    async fn store(
        &self,
        user_id: Uuid,
        operation: &str,
        key: &str,
        response_status: i32,
        response_body: serde_json::Value,
        ttl: chrono::Duration,
    ) -> Result<(), DomainError>;

    /// Check if a key exists (for conflict detection).
    async fn exists(&self, user_id: Uuid, operation: &str, key: &str) -> Result<bool, DomainError>;
}

/// Cached response for idempotent operations.
#[derive(Debug, Clone)]
pub struct CachedResponse {
    pub status: i32,
    pub body: serde_json::Value,
    pub created_at: DateTime<Utc>,
    pub expires_at: DateTime<Utc>,
}

/// Port: current time (injectable for testing).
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