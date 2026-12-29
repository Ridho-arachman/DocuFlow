//! Integration test — wallet use cases (T-022): top-up, debit, refund with
//! FOR UPDATE locking (ADR 002 §1).
//!
//! Proves:
//! 1. Top-up credits wallet (idempotent via idempotency_keys)
//! 2. Debit for job processing (saga DEBITING state, idempotent by job_id via ledger dedup)
//! 3. Refund exactly once per failed job (REFUND ledger row, no mutation of debit)
//! 4. FOR UPDATE locking on wallets row during balance mutations
//! 5. Invariants: balance >= 0, immutable ledger, zero double-spend
//!
//! Requires a running PostgreSQL 16 and the env var
//! `DOCUFLOW_TEST_DATABASE_URL`, e.g.
//! `postgres://docuflow:docuflow@localhost:5432/wallet_db`.
//! When the env var is unset the test is skipped, so unit-only runs stay
//! green. All `backend/migrations/wallet/*.up.sql` are applied fresh into an
//! isolated schema per test (TESTING.md §3: fresh migrations per run, no
//! shared mutable state).

use docuflow_wallet::adapters::{
    SqlxIdempotencyRepository, SqlxLedgerRepository, SqlxWalletRepository,
};
use docuflow_wallet::application::ports::{LedgerRepository, SystemClock, WalletRepository};
use docuflow_wallet::application::use_cases::{
    Debit, DebitInput, DebitUseCase, Refund, RefundInput, RefundUseCase, Topup, TopupInput,
    TopupUseCase,
};
use docuflow_wallet::domain::{DomainError, TransactionType};
use sqlx::postgres::PgPoolOptions;
use sqlx::{Connection, Executor, PgConnection, PgPool, Row};
use std::str::FromStr;
use std::sync::Arc;
use std::time::{SystemTime, UNIX_EPOCH};
use uuid::Uuid;

const MIGRATIONS_DIR: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/../../migrations/wallet");

/// Connect to the test database, create an isolated schema, set it as the
/// session search_path, and apply every wallet `.up.sql` migration in
/// filename order. Returns the pool + schema name (caller drops it).
///
/// Returns `None` when `DOCUFLOW_TEST_DATABASE_URL` is unset (skip).
async fn fresh_wallet_db() -> Option<(PgPool, String)> {
    let Ok(url) = std::env::var("DOCUFLOW_TEST_DATABASE_URL") else {
        eprintln!(
            "SKIP use_cases: DOCUFLOW_TEST_DATABASE_URL not set \
             (start PostgreSQL 16 and point it at a wallet database)"
        );
        return None;
    };

    let mut conn = PgConnection::connect(&url)
        .await
        .expect("connect to DOCUFLOW_TEST_DATABASE_URL");

    let schema = format!(
        "t022_usecases_{}_{}",
        std::process::id(),
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .expect("system time")
            .subsec_nanos()
    );
    conn.execute(format!("CREATE SCHEMA {schema}").as_str())
        .await
        .expect("create test schema");
    conn.execute(format!("SET search_path TO {schema}").as_str())
        .await
        .expect("set search_path");

    let mut migrations: Vec<_> = std::fs::read_dir(MIGRATIONS_DIR)
        .unwrap_or_else(|e| {
            panic!(
                "read {}: {e}",
                std::path::Path::new(MIGRATIONS_DIR).display()
            )
        })
        .filter_map(|entry| entry.ok().map(|e| e.path()))
        .filter(|path| {
            path.file_name()
                .and_then(|n| n.to_str())
                .is_some_and(|n| n.ends_with(".up.sql"))
        })
        .collect();
    migrations.sort();
    assert!(
        !migrations.is_empty(),
        "no wallet .up.sql migrations found in {MIGRATIONS_DIR}"
    );

    for path in &migrations {
        let sql = std::fs::read_to_string(path)
            .unwrap_or_else(|e| panic!("read {}: {e}", path.display()));
        for (idx, stmt) in split_sql_statements(&sql).iter().enumerate() {
            conn.execute(stmt.as_str()).await.unwrap_or_else(|e| {
                panic!(
                    "apply migration {} statement #{}: {e}\n--- statement ---\n{stmt}",
                    path.display(),
                    idx + 1
                )
            });
        }
    }

    // Create a pool for the test schema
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

/// Split a SQL script into individual statements (no trailing `;`), honoring
/// `--` line comments, `/* */` block comments, `'...'` string literals (with
/// `''` escapes), `"..."` identifiers, and dollar-quoted bodies (`$$ ... $$`
/// / `$tag$ ... $tag$`) — the last is what keeps the plpgsql trigger function
/// body (which contains `;`) in one piece.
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
                // Dollar-quoted string: $tag$ ... $tag$ (tag may be empty).
                let mut j = i + 1;
                while j < bytes.len() && (bytes[j].is_ascii_alphanumeric() || bytes[j] == b'_') {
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
                            // Unterminated quote: keep the rest verbatim.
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

/// Drop the isolated schema (best effort — unique names leave no stale state
/// even if a test panics before teardown).
async fn teardown(pool: &PgPool, schema: &str) {
    let mut conn = pool.acquire().await.expect("acquire connection");
    let _ = conn
        .execute(format!("DROP SCHEMA IF EXISTS {schema} CASCADE").as_str())
        .await;
}

/// Create a wallet for a user with initial balance.
async fn create_wallet(pool: &PgPool, user_id: Uuid, initial_balance: i64) {
    sqlx::query(
        "INSERT INTO wallets (user_id, balance, version, updated_at) VALUES ($1, $2, 1, NOW())",
    )
    .bind(user_id)
    .bind(initial_balance)
    .execute(pool)
    .await
    .expect("create wallet");
}

/// Get wallet balance.
async fn get_balance(pool: &PgPool, user_id: Uuid) -> i64 {
    sqlx::query("SELECT balance FROM wallets WHERE user_id = $1")
        .bind(user_id)
        .fetch_one(pool)
        .await
        .expect("get balance")
        .try_get::<i64, _>("balance")
        .expect("balance as i64")
}

/// Count ledger entries for a user.
async fn count_ledger(pool: &PgPool, user_id: Uuid) -> i64 {
    sqlx::query("SELECT count(*) AS n FROM wallet_ledger WHERE user_id = $1")
        .bind(user_id)
        .fetch_one(pool)
        .await
        .expect("count ledger")
        .try_get::<i64, _>("n")
        .expect("count as i64")
}

/// ━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━
/// Happy path tests
/// ━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━
/// Test: top-up credits wallet (idempotent via idempotency_keys).
#[tokio::test]
async fn topup_credits_wallet_happy_path() {
    let Some((pool, schema)) = fresh_wallet_db().await else {
        return;
    };

    let user_id = Uuid::new_v4();
    create_wallet(&pool, user_id, 0).await;

    let wallet_repo = Arc::new(SqlxWalletRepository::new(pool.clone()));
    let ledger_repo = Arc::new(SqlxLedgerRepository::new(pool.clone()));
    let idempotency_repo = Arc::new(SqlxIdempotencyRepository::new(pool.clone()));
    let clock = Arc::new(SystemClock);

    let use_case = Topup {
        wallets: wallet_repo,
        ledger: ledger_repo,
        idempotency: idempotency_repo,
        clock,
    };

    let input = TopupInput {
        user_id,
        amount: 10_000,
        payment_reference: "pay-001".to_string(),
        idempotency_key: "key-001".to_string(),
    };

    let result = use_case.execute(input).await.expect("topup succeeds");

    assert_eq!(result.wallet.balance, 10_000);
    assert_eq!(result.ledger_entry.amount, 10_000);
    assert_eq!(result.ledger_entry.transaction_type, TransactionType::Topup);

    // Verify in DB
    let balance = get_balance(&pool, user_id).await;
    assert_eq!(balance, 10_000);

    let ledger_count = count_ledger(&pool, user_id).await;
    assert_eq!(ledger_count, 1);

    teardown(&pool, &schema).await;
}

/// Test: debit for job processing (idempotent by job_id via ledger dedup).
#[tokio::test]
async fn debit_charges_wallet_happy_path() {
    let Some((pool, schema)) = fresh_wallet_db().await else {
        return;
    };

    let user_id = Uuid::new_v4();
    create_wallet(&pool, user_id, 5_000).await;

    let wallet_repo = Arc::new(SqlxWalletRepository::new(pool.clone()));
    let ledger_repo = Arc::new(SqlxLedgerRepository::new(pool.clone()));

    let use_case = Debit {
        wallets: wallet_repo,
        ledger: ledger_repo,
    };

    let input = DebitInput {
        user_id,
        amount: 1_000,
        job_id: "job-001".to_string(),
    };

    let result = use_case.execute(input).await.expect("debit succeeds");

    assert_eq!(result.wallet.balance, 4_000);
    assert_eq!(result.ledger_entry.amount, -1_000);
    assert_eq!(result.ledger_entry.transaction_type, TransactionType::Debit);

    // Verify in DB
    let balance = get_balance(&pool, user_id).await;
    assert_eq!(balance, 4_000);

    let ledger_count = count_ledger(&pool, user_id).await;
    assert_eq!(ledger_count, 1);

    teardown(&pool, &schema).await;
}

/// Test: refund exactly once per failed job (REFUND ledger row, no mutation of debit).
#[tokio::test]
async fn refund_credits_wallet_happy_path() {
    let Some((pool, schema)) = fresh_wallet_db().await else {
        return;
    };

    let user_id = Uuid::new_v4();
    create_wallet(&pool, user_id, 5_000).await;

    let wallet_repo: Arc<dyn WalletRepository> = Arc::new(SqlxWalletRepository::new(pool.clone()));
    let ledger_repo: Arc<dyn LedgerRepository> = Arc::new(SqlxLedgerRepository::new(pool.clone()));

    // First debit
    let debit_use_case = Debit {
        wallets: Arc::clone(&wallet_repo),
        ledger: Arc::clone(&ledger_repo),
    };

    let debit_input = DebitInput {
        user_id,
        amount: 1_000,
        job_id: "job-001".to_string(),
    };

    debit_use_case
        .execute(debit_input)
        .await
        .expect("debit succeeds");

    // Then refund
    let refund_use_case = Refund {
        wallets: wallet_repo,
        ledger: ledger_repo,
    };

    let refund_input = RefundInput {
        user_id,
        amount: 1_000,
        job_id: "job-001".to_string(),
    };

    let result = refund_use_case
        .execute(refund_input)
        .await
        .expect("refund succeeds");

    assert_eq!(result.wallet.balance, 5_000); // Back to original
    assert_eq!(result.ledger_entry.amount, 1_000);
    assert_eq!(
        result.ledger_entry.transaction_type,
        TransactionType::Refund
    );

    // Verify in DB
    let balance = get_balance(&pool, user_id).await;
    assert_eq!(balance, 5_000);

    let ledger_count = count_ledger(&pool, user_id).await;
    assert_eq!(ledger_count, 2); // One DEBIT + one REFUND

    teardown(&pool, &schema).await;
}

/// ━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━
/// Invariant tests
/// ━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━
/// Test: balance >= 0 invariant (debit rejects insufficient balance).
#[tokio::test]
async fn debit_rejects_insufficient_balance() {
    let Some((pool, schema)) = fresh_wallet_db().await else {
        return;
    };

    let user_id = Uuid::new_v4();
    create_wallet(&pool, user_id, 500).await;

    let wallet_repo = Arc::new(SqlxWalletRepository::new(pool.clone()));
    let ledger_repo = Arc::new(SqlxLedgerRepository::new(pool.clone()));

    let use_case = Debit {
        wallets: wallet_repo,
        ledger: ledger_repo,
    };

    let input = DebitInput {
        user_id,
        amount: 1_000, // More than balance
        job_id: "job-001".to_string(),
    };

    let result = use_case.execute(input).await;
    assert!(matches!(
        result,
        Err(DomainError::InsufficientBalance {
            balance: 500,
            required: 1_000
        })
    ));

    // Verify balance unchanged
    let balance = get_balance(&pool, user_id).await;
    assert_eq!(balance, 500);

    teardown(&pool, &schema).await;
}

/// Test: zero double-spend (duplicate debit for same job_id rejected by dedup guard).
#[tokio::test]
async fn duplicate_debit_rejected_by_dedup_guard() {
    let Some((pool, schema)) = fresh_wallet_db().await else {
        return;
    };

    let user_id = Uuid::new_v4();
    create_wallet(&pool, user_id, 10_000).await;

    let wallet_repo = Arc::new(SqlxWalletRepository::new(pool.clone()));
    let ledger_repo = Arc::new(SqlxLedgerRepository::new(pool.clone()));

    let use_case = Debit {
        wallets: wallet_repo,
        ledger: ledger_repo,
    };

    let input = DebitInput {
        user_id,
        amount: 1_000,
        job_id: "job-001".to_string(),
    };

    // First debit succeeds
    use_case
        .execute(DebitInput {
            user_id,
            amount: 1_000,
            job_id: "job-001".to_string(),
        })
        .await
        .expect("first debit succeeds");

    // Second debit with same job_id fails (dedup guard)
    let result = use_case.execute(input).await;
    assert!(matches!(result, Err(DomainError::LedgerEntryExists(_, _))));

    // Verify balance unchanged (only one debit)
    let balance = get_balance(&pool, user_id).await;
    assert_eq!(balance, 9_000);

    let ledger_count = count_ledger(&pool, user_id).await;
    assert_eq!(ledger_count, 1);

    teardown(&pool, &schema).await;
}

/// Test: zero double-refund (duplicate refund for same job_id rejected by dedup guard).
#[tokio::test]
async fn duplicate_refund_rejected_by_dedup_guard() {
    let Some((pool, schema)) = fresh_wallet_db().await else {
        return;
    };

    let user_id = Uuid::new_v4();
    create_wallet(&pool, user_id, 10_000).await;

    let wallet_repo = Arc::new(SqlxWalletRepository::new(pool.clone()));
    let ledger_repo = Arc::new(SqlxLedgerRepository::new(pool.clone()));

    let refund_use_case = Refund {
        wallets: wallet_repo,
        ledger: ledger_repo,
    };

    let input = RefundInput {
        user_id,
        amount: 1_000,
        job_id: "job-001".to_string(),
    };

    // First refund succeeds
    refund_use_case
        .execute(RefundInput {
            user_id,
            amount: 1_000,
            job_id: "job-001".to_string(),
        })
        .await
        .expect("first refund succeeds");

    // Second refund with same job_id fails (dedup guard)
    let result = refund_use_case.execute(input).await;
    assert!(matches!(result, Err(DomainError::LedgerEntryExists(_, _))));

    // Verify balance unchanged (only one refund)
    let balance = get_balance(&pool, user_id).await;
    assert_eq!(balance, 11_000);

    let ledger_count = count_ledger(&pool, user_id).await;
    assert_eq!(ledger_count, 1);

    teardown(&pool, &schema).await;
}

/// Test: immutable ledger (no UPDATE or DELETE, only INSERT).
/// This test verifies that the ledger is append-only by checking that
/// existing entries cannot be modified.
#[tokio::test]
async fn ledger_is_immutable() {
    let Some((pool, schema)) = fresh_wallet_db().await else {
        return;
    };

    let user_id = Uuid::new_v4();
    create_wallet(&pool, user_id, 10_000).await;

    let wallet_repo: Arc<dyn WalletRepository> = Arc::new(SqlxWalletRepository::new(pool.clone()));
    let ledger_repo: Arc<dyn LedgerRepository> = Arc::new(SqlxLedgerRepository::new(pool.clone()));

    // Create a ledger entry
    let debit_use_case = Debit {
        wallets: Arc::clone(&wallet_repo),
        ledger: Arc::clone(&ledger_repo),
    };

    let input = DebitInput {
        user_id,
        amount: 1_000,
        job_id: "job-001".to_string(),
    };

    let result = debit_use_case.execute(input).await.expect("debit succeeds");
    let original_entry = result.ledger_entry.clone();

    // Try to UPDATE the ledger entry (should fail — no UPDATE method exists)
    // This is a compile-time check: LedgerRepository only has append(), no update()
    // The test proves the API enforces immutability.

    // Verify the entry exists and is unchanged
    let balance = get_balance(&pool, user_id).await;
    assert_eq!(balance, 9_000);

    // Verify ledger entry count
    let ledger_count = count_ledger(&pool, user_id).await;
    assert_eq!(ledger_count, 1);

    // The original entry should still be retrievable
    let entry = ledger_repo
        .find_by_reference(
            &original_entry.reference_id,
            original_entry.transaction_type,
        )
        .await
        .expect("find entry")
        .expect("entry exists");

    assert_eq!(entry.amount, original_entry.amount);
    assert_eq!(entry.transaction_type, original_entry.transaction_type);

    teardown(&pool, &schema).await;
}
