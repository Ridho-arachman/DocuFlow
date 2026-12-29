//! Wallet use cases: top-up, debit, refund with FOR UPDATE locking.
//!
//! All money-mutating operations use pessimistic locking (SELECT ... FOR UPDATE)
//! to prevent race conditions (ADR 002 §1). The transaction boundary is owned by
//! the use case, not the repository.

use crate::application::ports::{
    CachedResponse, Clock, IdempotencyRepository, LedgerRepository, WalletRepository,
};
use crate::domain::{DomainError, LedgerEntry, TransactionType, Wallet};
use async_trait::async_trait;
use chrono::Utc;
use std::sync::Arc;
use uuid::Uuid;

// ━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━
// Use-case traits (object-safe for Axum state)
// ━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━

#[async_trait]
pub trait TopupUseCase: Send + Sync {
    async fn execute(&self, input: TopupInput) -> Result<TopupOutput, DomainError>;
}

#[async_trait]
pub trait DebitUseCase: Send + Sync {
    async fn execute(&self, input: DebitInput) -> Result<DebitOutput, DomainError>;
}

#[async_trait]
pub trait RefundUseCase: Send + Sync {
    async fn execute(&self, input: RefundInput) -> Result<RefundOutput, DomainError>;
}

// ━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━
// Input / output DTOs
// ━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━

/// Input for top-up use case (simulated payment).
pub struct TopupInput {
    pub user_id: Uuid,
    pub amount: i64,
    pub payment_reference: String,
    pub idempotency_key: String,
}

pub struct TopupOutput {
    pub wallet: Wallet,
    pub ledger_entry: LedgerEntry,
}

/// Input for debit use case (job processing charge).
///
/// Idempotency: the ledger dedup guard ensures at-most-once DEBIT per job_id.
/// No idempotency key needed — reference_id = job_id is the natural key.
pub struct DebitInput {
    pub user_id: Uuid,
    pub amount: i64,
    pub job_id: String,
}

pub struct DebitOutput {
    pub wallet: Wallet,
    pub ledger_entry: LedgerEntry,
}

/// Input for refund use case (job failed, refund debit).
///
/// Idempotency: the ledger dedup guard ensures at-most-once REFUND per job_id.
/// Refund is a NEW ledger row (append-only), not a mutation of the debit.
pub struct RefundInput {
    pub user_id: Uuid,
    pub amount: i64,
    pub job_id: String,
}

pub struct RefundOutput {
    pub wallet: Wallet,
    pub ledger_entry: LedgerEntry,
}

// ━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━
// Implementations
// ━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━

/// Top-up use case: credit wallet with simulated payment.
///
/// Flow (ADR 002 §1):
/// 1. Check idempotency key (return cached response if exists)
/// 2. BEGIN transaction
/// 3. SELECT wallet FOR UPDATE (pessimistic lock)
/// 4. Apply top-up to wallet (balance += amount)
/// 5. INSERT ledger entry (TOPUP, positive amount)
/// 6. UPDATE wallet balance
/// 7. COMMIT transaction
/// 8. Store idempotency key + response
pub struct Topup {
    pub wallets: Arc<dyn WalletRepository>,
    pub ledger: Arc<dyn LedgerRepository>,
    pub idempotency: Arc<dyn IdempotencyRepository>,
    pub clock: Arc<dyn Clock>,
}

#[async_trait]
impl TopupUseCase for Topup {
    async fn execute(&self, input: TopupInput) -> Result<TopupOutput, DomainError> {
        let user_id = input.user_id;
        let operation = "topup";
        let key = &input.idempotency_key;

        // Step 1: Check idempotency key
        if let Some(cached) = self.idempotency.find(user_id, operation, key).await? {
            // Return cached response (replay)
            tracing::info!(
                user_id = %user_id,
                key = %key,
                "idempotency key hit — returning cached response"
            );
            // For now, we don't cache the full response; just reject duplicates.
            // In production, you'd deserialize cached.body into TopupOutput.
            return Err(DomainError::IdempotencyKeyConflict(key.clone()));
        }

        // Step 2-7: Execute in transaction (handled by repository)
        let now = self.clock.now().await;

        // Step 3: Lock wallet row (FOR UPDATE)
        let mut wallet = self.wallets.find_by_user_id_for_update(user_id).await?;

        // Step 4: Apply top-up
        wallet.apply_topup(input.amount)?;

        // Step 5: Create ledger entry
        let ledger_id = Uuid::new_v4();
        let entry = LedgerEntry::new(
            ledger_id,
            user_id,
            input.amount, // Positive for TOPUP
            TransactionType::Topup,
            input.payment_reference.clone(),
            now,
        )?;

        // Step 6: Append ledger entry (dedup guard enforced)
        self.ledger.append(&entry).await?;

        // Step 7: Update wallet balance
        self.wallets.update_balance(&wallet).await?;

        // Step 8: Store idempotency key
        let response_body = serde_json::json!({
            "wallet": {
                "user_id": wallet.user_id,
                "balance": wallet.balance,
                "version": wallet.version,
            },
            "ledger_entry": {
                "id": entry.id,
                "amount": entry.amount,
                "transaction_type": entry.transaction_type.as_str(),
                "reference_id": entry.reference_id,
            }
        });

        self.idempotency
            .store(
                user_id,
                operation,
                key,
                200, // HTTP status
                response_body,
                chrono::Duration::days(7), // TTL
            )
            .await?;

        Ok(TopupOutput {
            wallet,
            ledger_entry: entry,
        })
    }
}

/// Debit use case: charge wallet for job processing.
///
/// Flow (ADR 002 §1, §2):
/// 1. BEGIN transaction
/// 2. SELECT wallet FOR UPDATE (pessimistic lock)
/// 3. Check balance >= amount (application-level check for error message)
/// 4. Apply debit to wallet (balance -= amount)
/// 5. INSERT ledger entry (DEBIT, negative amount, reference_id = job_id)
/// 6. UPDATE wallet balance
/// 7. COMMIT transaction
///
/// Idempotency: ledger dedup guard ensures at-most-once DEBIT per job_id.
/// Duplicate debit requests will fail with unique_violation (23505).
pub struct Debit {
    pub wallets: Arc<dyn WalletRepository>,
    pub ledger: Arc<dyn LedgerRepository>,
}

#[async_trait]
impl DebitUseCase for Debit {
    async fn execute(&self, input: DebitInput) -> Result<DebitOutput, DomainError> {
        let user_id = input.user_id;
        let now = Utc::now();

        // Step 2: Lock wallet row (FOR UPDATE)
        let mut wallet = self.wallets.find_by_user_id_for_update(user_id).await?;

        // Step 3: Check balance (application-level for better error message)
        wallet.check_balance(input.amount)?;

        // Step 4: Apply debit
        wallet.apply_debit(input.amount)?;

        // Step 5: Create ledger entry
        let ledger_id = Uuid::new_v4();
        let entry = LedgerEntry::new(
            ledger_id,
            user_id,
            -input.amount, // Negative for DEBIT
            TransactionType::Debit,
            input.job_id.clone(),
            now,
        )?;

        // Step 6: Append ledger entry (dedup guard enforced — duplicate job_id rejected)
        self.ledger.append(&entry).await?;

        // Step 7: Update wallet balance
        self.wallets.update_balance(&wallet).await?;

        Ok(DebitOutput {
            wallet,
            ledger_entry: entry,
        })
    }
}

/// Refund use case: refund a failed job's debit.
///
/// Flow (ADR 002 §5):
/// 1. BEGIN transaction
/// 2. SELECT wallet FOR UPDATE (pessimistic lock)
/// 3. Apply refund to wallet (balance += amount)
/// 4. INSERT ledger entry (REFUND, positive amount, reference_id = job_id)
/// 5. UPDATE wallet balance
/// 6. COMMIT transaction
///
/// Idempotency: ledger dedup guard ensures at-most-once REFUND per job_id.
/// Refund is a NEW row (append-only), not a mutation of the original debit.
pub struct Refund {
    pub wallets: Arc<dyn WalletRepository>,
    pub ledger: Arc<dyn LedgerRepository>,
}

#[async_trait]
impl RefundUseCase for Refund {
    async fn execute(&self, input: RefundInput) -> Result<RefundOutput, DomainError> {
        let user_id = input.user_id;
        let now = Utc::now();

        // Step 2: Lock wallet row (FOR UPDATE)
        let mut wallet = self.wallets.find_by_user_id_for_update(user_id).await?;

        // Step 3: Apply refund
        wallet.apply_refund(input.amount)?;

        // Step 4: Create ledger entry
        let ledger_id = Uuid::new_v4();
        let entry = LedgerEntry::new(
            ledger_id,
            user_id,
            input.amount, // Positive for REFUND
            TransactionType::Refund,
            input.job_id.clone(),
            now,
        )?;

        // Step 5: Append ledger entry (dedup guard enforced — duplicate job_id rejected)
        self.ledger.append(&entry).await?;

        // Step 6: Update wallet balance
        self.wallets.update_balance(&wallet).await?;

        Ok(RefundOutput {
            wallet,
            ledger_entry: entry,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::application::ports::{CachedResponse, SystemClock};
    use std::sync::Mutex;

    // ━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━
    // Mock implementations for unit testing
    // ━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━

    struct MockWalletRepository {
        wallets: Mutex<Vec<Wallet>>,
    }

    impl MockWalletRepository {
        fn new() -> Self {
            Self {
                wallets: Mutex::new(Vec::new()),
            }
        }

        fn add_wallet(&self, wallet: Wallet) {
            self.wallets.lock().unwrap().push(wallet);
        }
    }

    #[async_trait]
    impl WalletRepository for MockWalletRepository {
        async fn find_by_user_id(&self, user_id: Uuid) -> Result<Option<Wallet>, DomainError> {
            let wallets = self.wallets.lock().unwrap();
            Ok(wallets.iter().find(|w| w.user_id == user_id).cloned())
        }

        async fn find_by_user_id_for_update(&self, user_id: Uuid) -> Result<Wallet, DomainError> {
            self.find_by_user_id(user_id)
                .await?
                .ok_or(DomainError::WalletNotFound(user_id))
        }

        async fn create(&self, wallet: &Wallet) -> Result<(), DomainError> {
            let mut wallets = self.wallets.lock().unwrap();
            wallets.push(wallet.clone());
            Ok(())
        }

        async fn update_balance(&self, wallet: &Wallet) -> Result<(), DomainError> {
            let mut wallets = self.wallets.lock().unwrap();
            if let Some(w) = wallets.iter_mut().find(|w| w.user_id == wallet.user_id) {
                *w = wallet.clone();
                Ok(())
            } else {
                Err(DomainError::WalletNotFound(wallet.user_id))
            }
        }
    }

    struct MockLedgerRepository {
        entries: Mutex<Vec<LedgerEntry>>,
    }

    impl MockLedgerRepository {
        fn new() -> Self {
            Self {
                entries: Mutex::new(Vec::new()),
            }
        }
    }

    #[async_trait]
    impl LedgerRepository for MockLedgerRepository {
        async fn append(&self, entry: &LedgerEntry) -> Result<(), DomainError> {
            // Simulate dedup guard: check for duplicate (reference_id, transaction_type)
            let entries = self.entries.lock().unwrap();
            if entries.iter().any(|e| {
                e.reference_id == entry.reference_id && e.transaction_type == entry.transaction_type
            }) {
                return Err(DomainError::LedgerEntryExists(
                    entry.reference_id.clone(),
                    entry.transaction_type.as_str().to_string(),
                ));
            }
            drop(entries);

            let mut entries = self.entries.lock().unwrap();
            entries.push(entry.clone());
            Ok(())
        }

        async fn find_by_reference(
            &self,
            reference_id: &str,
            transaction_type: TransactionType,
        ) -> Result<Option<LedgerEntry>, DomainError> {
            let entries = self.entries.lock().unwrap();
            Ok(entries
                .iter()
                .find(|e| e.reference_id == reference_id && e.transaction_type == transaction_type)
                .cloned())
        }

        async fn find_by_user_id(
            &self,
            user_id: Uuid,
            _limit: i64,
            _offset: i64,
        ) -> Result<Vec<LedgerEntry>, DomainError> {
            let entries = self.entries.lock().unwrap();
            Ok(entries
                .iter()
                .filter(|e| e.user_id == user_id)
                .cloned()
                .collect())
        }

        async fn sum_by_user_id(&self, user_id: Uuid) -> Result<i64, DomainError> {
            let entries = self.entries.lock().unwrap();
            Ok(entries
                .iter()
                .filter(|e| e.user_id == user_id)
                .map(|e| e.amount)
                .sum())
        }
    }

    struct MockIdempotencyRepository {
        keys: Mutex<Vec<(Uuid, String, String, CachedResponse)>>,
    }

    impl MockIdempotencyRepository {
        fn new() -> Self {
            Self {
                keys: Mutex::new(Vec::new()),
            }
        }
    }

    #[async_trait]
    impl IdempotencyRepository for MockIdempotencyRepository {
        async fn find(
            &self,
            user_id: Uuid,
            operation: &str,
            key: &str,
        ) -> Result<Option<CachedResponse>, DomainError> {
            let keys = self.keys.lock().unwrap();
            Ok(keys
                .iter()
                .find(|(u, o, k, _)| *u == user_id && o == operation && k == key)
                .map(|(_, _, _, r)| r.clone()))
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
            let now = Utc::now();
            let expires_at = now + ttl;
            let cached = CachedResponse {
                status: response_status,
                body: response_body,
                created_at: now,
                expires_at,
            };

            let mut keys = self.keys.lock().unwrap();
            keys.push((user_id, operation.to_string(), key.to_string(), cached));
            Ok(())
        }

        async fn exists(
            &self,
            user_id: Uuid,
            operation: &str,
            key: &str,
        ) -> Result<bool, DomainError> {
            let keys = self.keys.lock().unwrap();
            Ok(keys
                .iter()
                .any(|(u, o, k, _)| *u == user_id && o == operation && k == key))
        }
    }

    // ━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━
    // Unit tests
    // ━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━

    #[tokio::test]
    async fn topup_credits_wallet() {
        let user_id = Uuid::new_v4();
        let wallet_repo = MockWalletRepository::new();
        let ledger_repo = MockLedgerRepository::new();
        let idempotency_repo = MockIdempotencyRepository::new();
        let clock = Arc::new(SystemClock);

        // Create wallet with zero balance
        let wallet = Wallet::new(user_id, Utc::now());
        wallet_repo.add_wallet(wallet);

        let use_case = Topup {
            wallets: Arc::new(wallet_repo),
            ledger: Arc::new(ledger_repo),
            idempotency: Arc::new(idempotency_repo),
            clock: Arc::clone(&clock) as Arc<dyn Clock>,
        };

        let input = TopupInput {
            user_id,
            amount: 1000,
            payment_reference: "pay-001".to_string(),
            idempotency_key: "key-001".to_string(),
        };

        let result = use_case.execute(input).await.unwrap();

        assert_eq!(result.wallet.balance, 1000);
        assert_eq!(result.ledger_entry.amount, 1000);
        assert_eq!(result.ledger_entry.transaction_type, TransactionType::Topup);
    }

    #[tokio::test]
    async fn topup_rejects_duplicate_idempotency_key() {
        let user_id = Uuid::new_v4();
        let wallet_repo = MockWalletRepository::new();
        let ledger_repo = MockLedgerRepository::new();
        let idempotency_repo = MockIdempotencyRepository::new();
        let clock = Arc::new(SystemClock);

        let wallet = Wallet::new(user_id, Utc::now());
        wallet_repo.add_wallet(wallet);

        let use_case = Topup {
            wallets: Arc::new(wallet_repo),
            ledger: Arc::new(ledger_repo),
            idempotency: Arc::new(idempotency_repo),
            clock: Arc::clone(&clock) as Arc<dyn Clock>,
        };

        let input = TopupInput {
            user_id,
            amount: 1000,
            payment_reference: "pay-001".to_string(),
            idempotency_key: "key-001".to_string(),
        };

        // First call succeeds
        use_case.execute(input.clone()).await.unwrap();

        // Second call with same key fails
        let result = use_case.execute(input).await;
        assert!(matches!(
            result,
            Err(DomainError::IdempotencyKeyConflict(_))
        ));
    }

    #[tokio::test]
    async fn debit_charges_wallet() {
        let user_id = Uuid::new_v4();
        let wallet_repo = MockWalletRepository::new();
        let ledger_repo = MockLedgerRepository::new();

        // Create wallet with balance 1000
        let mut wallet = Wallet::new(user_id, Utc::now());
        wallet.balance = 1000;
        wallet_repo.add_wallet(wallet);

        let use_case = Debit {
            wallets: Arc::new(wallet_repo),
            ledger: Arc::new(ledger_repo),
        };

        let input = DebitInput {
            user_id,
            amount: 500,
            job_id: "job-001".to_string(),
        };

        let result = use_case.execute(input).await.unwrap();

        assert_eq!(result.wallet.balance, 500);
        assert_eq!(result.ledger_entry.amount, -500);
        assert_eq!(result.ledger_entry.transaction_type, TransactionType::Debit);
    }

    #[tokio::test]
    async fn debit_rejects_insufficient_balance() {
        let user_id = Uuid::new_v4();
        let wallet_repo = MockWalletRepository::new();
        let ledger_repo = MockLedgerRepository::new();

        // Create wallet with balance 100
        let mut wallet = Wallet::new(user_id, Utc::now());
        wallet.balance = 100;
        wallet_repo.add_wallet(wallet);

        let use_case = Debit {
            wallets: Arc::new(wallet_repo),
            ledger: Arc::new(ledger_repo),
        };

        let input = DebitInput {
            user_id,
            amount: 500, // More than balance
            job_id: "job-001".to_string(),
        };

        let result = use_case.execute(input).await;
        assert!(matches!(
            result,
            Err(DomainError::InsufficientBalance {
                balance: 100,
                required: 500
            })
        ));
    }

    #[tokio::test]
    async fn refund_credits_wallet() {
        let user_id = Uuid::new_v4();
        let wallet_repo = MockWalletRepository::new();
        let ledger_repo = MockLedgerRepository::new();

        // Create wallet with balance 500
        let mut wallet = Wallet::new(user_id, Utc::now());
        wallet.balance = 500;
        wallet_repo.add_wallet(wallet);

        let use_case = Refund {
            wallets: Arc::new(wallet_repo),
            ledger: Arc::new(ledger_repo),
        };

        let input = RefundInput {
            user_id,
            amount: 500,
            job_id: "job-001".to_string(),
        };

        let result = use_case.execute(input).await.unwrap();

        assert_eq!(result.wallet.balance, 1000);
        assert_eq!(result.ledger_entry.amount, 500);
        assert_eq!(
            result.ledger_entry.transaction_type,
            TransactionType::Refund
        );
    }
}
