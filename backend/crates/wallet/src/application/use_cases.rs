//! Wallet use cases: top-up, debit, refund with FOR UPDATE locking.
//!
//! All money-mutating operations use pessimistic locking (SELECT ... FOR UPDATE)
//! to prevent race conditions (ADR 002 §1). The transaction boundary is owned by
//! the use case, not the repository.
//!
//! All mutations run in a single transaction so the FOR UPDATE lock, ledger
//! append and balance update are atomic (no lost update, no negative balance).

use crate::application::ports::{Clock, IdempotencyRepository, LedgerRepository, WalletRepository};
use crate::domain::{DomainError, LedgerEntry, TransactionType, Wallet};
use async_trait::async_trait;
use chrono::Utc;
use std::sync::Arc;
use uuid::Uuid;

// ━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━
// Use-case traits (object-safe for Axum state)
// ━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━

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

// ━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━
// Input / output DTOs
// ━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━

/// Input for top-up use case (simulated payment).
#[derive(Clone)]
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

// ━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━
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
///
/// Idempotency atomicity note: this use case's `find` (step 1) runs outside the
/// wallet transaction, so find→store is not a single atomic claim here. The
/// transport-layer `idempotency_middleware` (crates/common, T-023) owns the
/// atomic claim — it `reserve`s the key BEFORE executing the handler and replays
/// on hit — so an HTTP top-up executed through that middleware is safe from
/// double-charge. This domain-layer `find`/`store` is a secondary guard; `store`
/// uses `ON CONFLICT DO NOTHING` so a duplicate key never creates a second row.
/// Do not weaken the `ON CONFLICT` or the `FOR UPDATE` lock (T-022/T-024).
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
        if let Some(_cached) = self.idempotency.find(user_id, operation, key).await? {
            // Return cached response (replay).
            //
            // Security (T-023 LOW / SECURITY.md): never log the raw idempotency key;
            // log only its presence so the value cannot leak into logs/metrics/traces.
            tracing::info!(
                user_id = %user_id,
                idempotency_key_present = true,
                "idempotency key hit — returning cached response"
            );
            // For now, we don't cache the full response; just reject duplicates.
            // In production, you'd deserialize cached.body into TopupOutput.
            return Err(DomainError::IdempotencyKeyConflict(key.clone()));
        }

        // Step 2-7: Execute in a single transaction (FOR UPDATE lock + ledger
        // append + balance update are atomic).
        let now = self.clock.now().await;
        let mut tx = self.wallets.begin_transaction().await?;
        let mut wallet = self
            .wallets
            .lock_wallet_for_update(&mut tx, user_id)
            .await?;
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

        self.ledger.append(&mut tx, &entry).await?;
        self.wallets.update_balance(&mut tx, &wallet).await?;
        tx.commit()
            .await
            .map_err(|e| DomainError::Database(e.to_string()))?;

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

        // Run the whole mutation in one transaction so the FOR UPDATE lock,
        // ledger append and balance update are atomic (no lost update, no
        // negative balance). On any error the transaction is rolled back.
        let mut tx = self.wallets.begin_transaction().await?;
        let mut wallet = self
            .wallets
            .lock_wallet_for_update(&mut tx, user_id)
            .await?;
        wallet.check_balance(input.amount)?;
        wallet.apply_debit(input.amount)?;

        let ledger_id = Uuid::new_v4();
        let entry = LedgerEntry::new(
            ledger_id,
            user_id,
            -input.amount, // Negative for DEBIT
            TransactionType::Debit,
            input.job_id.clone(),
            now,
        )?;

        self.ledger.append(&mut tx, &entry).await?;
        self.wallets.update_balance(&mut tx, &wallet).await?;
        tx.commit()
            .await
            .map_err(|e| DomainError::Database(e.to_string()))?;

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

        // Step 2-6: Execute in a single transaction (FOR UPDATE lock + ledger
        // append + balance update are atomic).
        let mut tx = self.wallets.begin_transaction().await?;
        let mut wallet = self
            .wallets
            .lock_wallet_for_update(&mut tx, user_id)
            .await?;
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

        self.ledger.append(&mut tx, &entry).await?;
        self.wallets.update_balance(&mut tx, &wallet).await?;
        tx.commit()
            .await
            .map_err(|e| DomainError::Database(e.to_string()))?;

        Ok(RefundOutput {
            wallet,
            ledger_entry: entry,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::adapters::{SqlxIdempotencyRepository, SqlxLedgerRepository, SqlxWalletRepository};
    use crate::application::ports::LedgerRepository;
    use sqlx::{postgres::PgPoolOptions, Connection, Executor, PgConnection, PgPool, Row};
    use std::str::FromStr;
    use std::sync::atomic::{AtomicI64, Ordering};
    use std::sync::Arc;
    use tokio::sync::Barrier;
    use uuid::Uuid;

    const MIGRATIONS_DIR: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/../../migrations/wallet");

    async fn fresh_wallet_db() -> Option<(PgPool, String)> {
        let url = std::env::var("DOCUFLOW_TEST_DATABASE_URL").ok()?;
        let mut conn = PgConnection::connect(&url)
            .await
            .expect("connect to DOCUFLOW_TEST_DATABASE_URL");

        // UUID-based schema name: unique per test, safe against concurrent-test collisions.
        let schema = format!("t024_use_{}", Uuid::new_v4().as_simple());
        conn.execute(format!("CREATE SCHEMA {schema}").as_str())
            .await
            .expect("create test schema");
        conn.execute(format!("SET search_path TO {schema}").as_str())
            .await
            .expect("set search_path");

        let mut paths: Vec<_> = std::fs::read_dir(MIGRATIONS_DIR)
            .expect("read migrations dir")
            .filter_map(|e| e.ok().map(|e| e.path()))
            .filter(|p| p.extension().and_then(|s| s.to_str()) == Some("sql"))
            .filter(|p| {
                p.file_name()
                    .and_then(|n| n.to_str())
                    .is_some_and(|n| n.ends_with(".up.sql"))
            })
            .collect();
        paths.sort();
        assert!(
            !paths.is_empty(),
            "no wallet .up.sql migrations in {MIGRATIONS_DIR}"
        );
        for path in paths {
            let sql = std::fs::read_to_string(&path)
                .unwrap_or_else(|e| panic!("read {}: {e}", path.display()));
            for stmt in split_sql_statements(&sql) {
                let stmt = stmt.trim();
                if stmt.is_empty() {
                    continue;
                }
                conn.execute(stmt)
                    .await
                    .unwrap_or_else(|e| panic!("apply {}: {e}\n--- {stmt}", path.display()));
            }
        }

        let pool = PgPoolOptions::new()
            .max_connections(5)
            .connect_with(
                sqlx::postgres::PgConnectOptions::from_str(&url)
                    .expect("valid URL")
                    .options([("search_path", schema.as_str())]),
            )
            .await
            .expect("create test pool");
        Some((pool, schema))
    }

    async fn teardown(pool: &PgPool, schema: &str) {
        let mut conn = pool.acquire().await.expect("acquire connection");
        let _ = conn
            .execute(format!("DROP SCHEMA IF EXISTS {schema} CASCADE").as_str())
            .await;
    }

    fn split_sql_statements(sql: &str) -> Vec<String> {
        let bytes = sql.as_bytes();
        let mut out: Vec<String> = Vec::new();
        let mut cur = String::with_capacity(sql.len());
        let mut i = 0;
        while i < bytes.len() {
            match bytes[i] {
                b'\'' => {
                    cur.push('\'');
                    i += 1;
                    while i < bytes.len() {
                        let d = bytes[i];
                        cur.push(d as char);
                        i += 1;
                        if d == b'\'' {
                            if i < bytes.len() && bytes[i] == b'\'' {
                                cur.push('\'');
                                i += 1;
                            } else {
                                break;
                            }
                        }
                    }
                }
                b'"' => {
                    cur.push('"');
                    i += 1;
                    while i < bytes.len() {
                        let d = bytes[i];
                        cur.push(d as char);
                        i += 1;
                        if d == b'"' {
                            break;
                        }
                    }
                }
                b'-' if sql[i..].starts_with("--") => {
                    while i < bytes.len() && bytes[i] != b'\n' {
                        i += 1;
                    }
                }
                b'/' if sql[i..].starts_with("/*") => {
                    i += 2;
                    let mut depth = 1;
                    while i < bytes.len() && depth > 0 {
                        if sql[i..].starts_with("/*") {
                            depth += 1;
                            i += 2;
                        } else if sql[i..].starts_with("*/") {
                            depth -= 1;
                            i += 2;
                        } else {
                            i += 1;
                        }
                    }
                }
                b'$' => {
                    let mut j = i + 1;
                    while j < bytes.len() && (bytes[j].is_ascii_alphanumeric() || bytes[j] == b'_')
                    {
                        j += 1;
                    }
                    if j < bytes.len() && bytes[j] == b'$' {
                        let tag = &sql[i..=j];
                        cur.push_str(tag);
                        i = j + 1;
                        match sql[i..].find(tag) {
                            Some(pos) => {
                                cur.push_str(&sql[i..i + pos]);
                                cur.push_str(tag);
                                i += pos + tag.len();
                            }
                            None => {
                                cur.push_str(&sql[i..]);
                                i = bytes.len();
                            }
                        }
                    } else {
                        cur.push('$');
                        i += 1;
                    }
                }
                b';' => {
                    let stmt = cur.trim();
                    if !stmt.is_empty() {
                        out.push(stmt.to_string());
                    }
                    cur.clear();
                    i += 1;
                }
                _ => {
                    let ch = sql[i..].chars().next().expect("valid utf-8");
                    cur.push(ch);
                    i += ch.len_utf8();
                }
            }
        }
        let stmt = cur.trim();
        if !stmt.is_empty() {
            out.push(stmt.to_string());
        }
        out
    }

    async fn seed_wallet(pool: &PgPool, user_id: Uuid, amount: i64) {
        let now = Utc::now();
        let ledger_id = Uuid::new_v4();
        sqlx::query(
            "INSERT INTO wallets (user_id, balance, version, updated_at) VALUES ($1, $2, 1, $3)",
        )
        .bind(user_id)
        .bind(amount)
        .bind(now)
        .execute(pool)
        .await
        .expect("seed wallet");
        sqlx::query(
            "INSERT INTO wallet_ledger (id, user_id, amount, transaction_type, reference_id, created_at) VALUES ($1,$2,$3,'TOPUP',$4,$5)",
        )
        .bind(ledger_id)
        .bind(user_id)
        .bind(amount)
        .bind(format!("seed-{user_id}"))
        .bind(now)
        .execute(pool)
        .await
        .expect("seed ledger");
    }

    async fn get_balance(pool: &PgPool, user_id: Uuid) -> i64 {
        sqlx::query("SELECT balance FROM wallets WHERE user_id = $1")
            .bind(user_id)
            .fetch_one(pool)
            .await
            .expect("get balance")
            .try_get::<i64, _>("balance")
            .expect("balance as i64")
    }

    async fn sum_ledger(repo: &SqlxLedgerRepository, user_id: Uuid) -> i64 {
        repo.sum_by_user_id(user_id).await.expect("sum ledger")
    }

    async fn count_ledger_ref(
        pool: &PgPool,
        user_id: Uuid,
        reference_id: &str,
        transaction_type: &str,
    ) -> i64 {
        sqlx::query(
            "SELECT count(*) AS n FROM wallet_ledger
             WHERE user_id = $1 AND reference_id = $2 AND transaction_type = $3",
        )
        .bind(user_id)
        .bind(reference_id)
        .bind(transaction_type)
        .fetch_one(pool)
        .await
        .expect("count ledger ref")
        .try_get::<i64, _>("n")
        .expect("count as i64")
    }

    #[tokio::test]
    async fn topup_credits_wallet() {
        let Some((pool, schema)) = fresh_wallet_db().await else {
            return;
        };
        let user_id = Uuid::new_v4();
        seed_wallet(&pool, user_id, 0).await;

        let wallet_repo = Arc::new(SqlxWalletRepository::new(pool.clone()));
        let ledger_repo = Arc::new(SqlxLedgerRepository::new(pool.clone()));
        let idempotency_repo = Arc::new(SqlxIdempotencyRepository::new(pool.clone()));
        let clock = Arc::new(crate::application::ports::SystemClock);

        let use_case = Topup {
            wallets: wallet_repo,
            ledger: Arc::clone(&ledger_repo) as Arc<dyn LedgerRepository>,
            idempotency: idempotency_repo,
            clock,
        };

        let input = TopupInput {
            user_id,
            amount: 10_000,
            payment_reference: "pay-001".to_string(),
            idempotency_key: "key-001".to_string(),
        };

        let result = use_case.execute(input).await.unwrap();
        assert_eq!(result.wallet.balance, 10_000);
        assert_eq!(result.ledger_entry.amount, 10_000);
        assert_eq!(result.ledger_entry.transaction_type, TransactionType::Topup);

        let balance = get_balance(&pool, user_id).await;
        assert_eq!(balance, 10_000);
        let sum = sum_ledger(&ledger_repo, user_id).await;
        assert_eq!(sum, balance);

        teardown(&pool, &schema).await;
    }

    #[tokio::test]
    async fn topup_rejects_duplicate_idempotency_key() {
        let Some((pool, schema)) = fresh_wallet_db().await else {
            return;
        };
        let user_id = Uuid::new_v4();
        seed_wallet(&pool, user_id, 0).await;

        let wallet_repo = Arc::new(SqlxWalletRepository::new(pool.clone()));
        let ledger_repo = Arc::new(SqlxLedgerRepository::new(pool.clone()));
        let idempotency_repo = Arc::new(SqlxIdempotencyRepository::new(pool.clone()));
        let clock = Arc::new(crate::application::ports::SystemClock);

        let use_case = Topup {
            wallets: wallet_repo,
            ledger: Arc::clone(&ledger_repo) as Arc<dyn LedgerRepository>,
            idempotency: idempotency_repo,
            clock,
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

        let balance = get_balance(&pool, user_id).await;
        assert_eq!(balance, 1000);

        teardown(&pool, &schema).await;
    }

    #[tokio::test]
    async fn debit_charges_wallet() {
        let Some((pool, schema)) = fresh_wallet_db().await else {
            return;
        };
        let user_id = Uuid::new_v4();
        seed_wallet(&pool, user_id, 1000).await;

        let wallet_repo = Arc::new(SqlxWalletRepository::new(pool.clone()));
        let ledger_repo = Arc::new(SqlxLedgerRepository::new(pool.clone()));

        let use_case = Debit {
            wallets: wallet_repo,
            ledger: Arc::clone(&ledger_repo) as Arc<dyn LedgerRepository>,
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

        let balance = get_balance(&pool, user_id).await;
        assert_eq!(balance, 500);
        let sum = sum_ledger(&ledger_repo, user_id).await;
        assert_eq!(sum, balance);

        teardown(&pool, &schema).await;
    }

    #[tokio::test]
    async fn debit_rejects_insufficient_balance() {
        let Some((pool, schema)) = fresh_wallet_db().await else {
            return;
        };
        let user_id = Uuid::new_v4();
        seed_wallet(&pool, user_id, 100).await;

        let wallet_repo = Arc::new(SqlxWalletRepository::new(pool.clone()));
        let ledger_repo = Arc::new(SqlxLedgerRepository::new(pool.clone()));

        let use_case = Debit {
            wallets: wallet_repo,
            ledger: Arc::clone(&ledger_repo) as Arc<dyn LedgerRepository>,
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

        let balance = get_balance(&pool, user_id).await;
        assert_eq!(balance, 100);

        teardown(&pool, &schema).await;
    }

    #[tokio::test]
    async fn refund_credits_wallet() {
        let Some((pool, schema)) = fresh_wallet_db().await else {
            return;
        };
        let user_id = Uuid::new_v4();
        seed_wallet(&pool, user_id, 500).await;

        let wallet_repo = Arc::new(SqlxWalletRepository::new(pool.clone()));
        let ledger_repo = Arc::new(SqlxLedgerRepository::new(pool.clone()));

        let use_case = Refund {
            wallets: wallet_repo,
            ledger: Arc::clone(&ledger_repo) as Arc<dyn LedgerRepository>,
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

        let balance = get_balance(&pool, user_id).await;
        assert_eq!(balance, 1000);
        let sum = sum_ledger(&ledger_repo, user_id).await;
        assert_eq!(sum, balance);

        teardown(&pool, &schema).await;
    }

    #[tokio::test]
    async fn duplicate_debit_rejected_by_dedup_guard() {
        let Some((pool, schema)) = fresh_wallet_db().await else {
            return;
        };
        let user_id = Uuid::new_v4();
        seed_wallet(&pool, user_id, 10_000).await;

        let wallet_repo = Arc::new(SqlxWalletRepository::new(pool.clone()));
        let ledger_repo = Arc::new(SqlxLedgerRepository::new(pool.clone()));

        const N: usize = 20;
        let barrier = Arc::new(Barrier::new(N));
        let success = Arc::new(AtomicI64::new(0));
        let fail = Arc::new(AtomicI64::new(0));
        let job_id = "job-dedup-debit".to_string();

        let mut set = tokio::task::JoinSet::new();
        let wallet_repo_clone = Arc::clone(&wallet_repo);
        let ledger_repo_clone = Arc::clone(&ledger_repo);
        for _ in 0..N {
            let barrier = Arc::clone(&barrier);
            let success = Arc::clone(&success);
            let fail = Arc::clone(&fail);
            let job_id = job_id.clone();
            let wallets = Arc::clone(&wallet_repo_clone);
            let ledger = Arc::clone(&ledger_repo_clone);
            set.spawn(async move {
                barrier.wait().await;
                let use_case = Debit {
                    wallets: wallets.clone(),
                    ledger: Arc::clone(&ledger) as Arc<dyn LedgerRepository>,
                };
                let input = DebitInput {
                    user_id,
                    amount: 100,
                    job_id: job_id.clone(),
                };
                match use_case.execute(input).await {
                    Ok(_) => {
                        success.fetch_add(1, Ordering::SeqCst);
                    }
                    Err(DomainError::LedgerEntryExists { .. }) => {
                        fail.fetch_add(1, Ordering::SeqCst);
                    }
                    Err(_) => {}
                }
            });
        }
        while set.join_next().await.is_some() {}

        let final_balance = get_balance(&pool, user_id).await;
        let ledger_sum = sum_ledger(&ledger_repo, user_id).await;
        let debit_rows = count_ledger_ref(&pool, user_id, &job_id, "DEBIT").await;
        let ok = success.load(Ordering::SeqCst);
        let rejected = fail.load(Ordering::SeqCst);

        assert_eq!(ok, 1, "exactly one debit succeeds for a job_id");
        assert_eq!(rejected, N as i64 - 1, "rest rejected by dedup guard");
        assert_eq!(debit_rows, 1, "exactly one DEBIT ledger row per job_id");
        assert_eq!(final_balance, 10_000 - 100, "single charge applied");
        assert_eq!(ledger_sum, final_balance, "SUM(ledger) == balance");

        teardown(&pool, &schema).await;
    }

    #[tokio::test]
    async fn duplicate_refund_rejected_by_dedup_guard() {
        let Some((pool, schema)) = fresh_wallet_db().await else {
            return;
        };
        let user_id = Uuid::new_v4();
        seed_wallet(&pool, user_id, 1_000).await;

        let wallet_repo = Arc::new(SqlxWalletRepository::new(pool.clone()));
        let ledger_repo = Arc::new(SqlxLedgerRepository::new(pool.clone()));

        const N: usize = 20;
        let barrier = Arc::new(Barrier::new(N));
        let success = Arc::new(AtomicI64::new(0));
        let fail = Arc::new(AtomicI64::new(0));
        let job_id = "job-dedup-refund".to_string();

        let mut set = tokio::task::JoinSet::new();
        let wallet_repo_clone = Arc::clone(&wallet_repo);
        let ledger_repo_clone = Arc::clone(&ledger_repo);
        for _ in 0..N {
            let barrier = Arc::clone(&barrier);
            let success = Arc::clone(&success);
            let fail = Arc::clone(&fail);
            let job_id = job_id.clone();
            let wallets = Arc::clone(&wallet_repo_clone);
            let ledger = Arc::clone(&ledger_repo_clone);
            set.spawn(async move {
                barrier.wait().await;
                let use_case = Refund {
                    wallets: wallets.clone(),
                    ledger: Arc::clone(&ledger) as Arc<dyn LedgerRepository>,
                };
                let input = RefundInput {
                    user_id,
                    amount: 100,
                    job_id: job_id.clone(),
                };
                match use_case.execute(input).await {
                    Ok(_) => {
                        success.fetch_add(1, Ordering::SeqCst);
                    }
                    Err(DomainError::LedgerEntryExists { .. }) => {
                        fail.fetch_add(1, Ordering::SeqCst);
                    }
                    Err(_) => {}
                }
            });
        }
        while set.join_next().await.is_some() {}

        let final_balance = get_balance(&pool, user_id).await;
        let ledger_sum = sum_ledger(&ledger_repo, user_id).await;
        let refund_rows = count_ledger_ref(&pool, user_id, &job_id, "REFUND").await;
        let ok = success.load(Ordering::SeqCst);
        let rejected = fail.load(Ordering::SeqCst);

        assert_eq!(ok, 1, "exactly one refund succeeds for a job_id");
        assert_eq!(rejected, N as i64 - 1, "rest rejected by dedup guard");
        assert_eq!(refund_rows, 1, "exactly one REFUND ledger row per job_id");
        assert_eq!(final_balance, 1_000 + 100, "single refund applied");
        assert_eq!(ledger_sum, final_balance, "SUM(ledger) == balance");

        teardown(&pool, &schema).await;
    }
}
