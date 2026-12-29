//! Integration test — wallet invariants & concurrency (T-024).
//! Proves zero financial discrepancy under concurrent load (PRD §1.3).
//!
//! Requires a running PostgreSQL 16 and the env var
//! `DOCUFLOW_TEST_DATABASE_URL`, e.g.
//! `postgres://docuflow:docuflow@localhost:5432/wallet_db`.
//! When the env var is unset the tests are skipped, so unit-only runs stay
//! green. CI provides the database (see .github/workflows/ci.yml test job), so
//! these MUST run there, not skip.
//! All `backend/migrations/wallet/*.up.sql` are applied fresh into an isolated
//! schema per test (TESTING.md §3: fresh migrations per run, no shared state).

use docuflow_wallet::adapters::{
    SqlxIdempotencyRepository, SqlxLedgerRepository, SqlxWalletRepository,
};
use docuflow_wallet::application::ports::{IdempotencyRepository, LedgerRepository};
use docuflow_wallet::application::use_cases::{
    Debit, DebitInput, DebitUseCase, Refund, RefundInput, RefundUseCase, Topup, TopupInput,
    TopupUseCase,
};
use docuflow_wallet::domain::DomainError;
use sqlx::{postgres::PgPoolOptions, Connection, Executor, PgConnection, PgPool, Row};
use std::str::FromStr;
use std::sync::atomic::{AtomicI64, Ordering};
use std::sync::Arc;
use std::time::SystemTime;
use tokio::sync::Barrier;
use uuid::Uuid;

const COST: i64 = 100;

const MIGRATIONS_DIR: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/../../migrations/wallet");

// ━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━
// DB test harness (isolated schema per test, fresh wallet migrations)
// ━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━

/// Connect, create an isolated schema, apply every wallet `.up.sql` migration
/// in filename order. Returns pool + schema name. Skips (None) when the env
/// var is unset.
async fn fresh_wallet_db() -> Option<(PgPool, String)> {
    let url = std::env::var("DOCUFLOW_TEST_DATABASE_URL").ok()?;
    let mut conn = PgConnection::connect(&url)
        .await
        .expect("connect to DOCUFLOW_TEST_DATABASE_URL");

    let schema = format!(
        "t024_invar_{}_{}",
        std::process::id(),
        SystemTime::now()
            .duration_since(SystemTime::UNIX_EPOCH)
            .expect("system time")
            .subsec_nanos()
    );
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
        .max_connections(8)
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

/// Split a SQL script into individual statements, honoring comments, string
/// literals, identifiers, and dollar-quoted bodies (trigger functions).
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

/// Seed a wallet with `amount` plus a matching TOPUP ledger row so that
/// `wallets.balance == SUM(wallet_ledger.amount)` holds from the start.
async fn seed_wallet(pool: &PgPool, user_id: Uuid, amount: i64) {
    let now = chrono::Utc::now();
    let ledger_id = Uuid::new_v4();
    sqlx::query(
        "INSERT INTO wallets (user_id, balance, version, updated_at)
         VALUES ($1, $2, 1, $3)",
    )
    .bind(user_id)
    .bind(amount)
    .bind(now)
    .execute(pool)
    .await
    .expect("seed wallet");
    sqlx::query(
        "INSERT INTO wallet_ledger
             (id, user_id, amount, transaction_type, reference_id, created_at)
         VALUES ($1, $2, $3, 'TOPUP', $4, $5)",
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

async fn count_idempotency_keys(pool: &PgPool, user_id: Uuid, operation: &str, key: &str) -> i64 {
    sqlx::query(
        "SELECT count(*) AS n FROM idempotency_keys
         WHERE user_id = $1 AND operation = $2 AND key = $3",
    )
    .bind(user_id)
    .bind(operation)
    .bind(key)
    .fetch_one(pool)
    .await
    .expect("count idempotency keys")
    .try_get::<i64, _>("n")
    .expect("count as i64")
}

// ━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━
// 1. Race storm debits on sufficient balance: all succeed, balance == start - N*cost
// ━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━

#[tokio::test]
async fn race_storm_debits_sufficient_balance() {
    let Some((pool, schema)) = fresh_wallet_db().await else {
        return;
    };
    let user_id = Uuid::new_v4();
    seed_wallet(&pool, user_id, 5_000).await;

    let wallet_repo = Arc::new(SqlxWalletRepository::new(pool.clone()));
    let ledger_repo = Arc::new(SqlxLedgerRepository::new(pool.clone()));

    const N: usize = 20;
    let barrier = Arc::new(Barrier::new(N));
    let success = Arc::new(AtomicI64::new(0));

    let mut set = tokio::task::JoinSet::new();
    for i in 0..N {
        let wallet_repo = Arc::clone(&wallet_repo);
        let ledger_repo = Arc::clone(&ledger_repo);
        let barrier = Arc::clone(&barrier);
        let success = Arc::clone(&success);
        set.spawn(async move {
            barrier.wait().await;
            let use_case = Debit {
                wallets: wallet_repo,
                ledger: ledger_repo,
            };
            let input = DebitInput {
                user_id,
                amount: COST,
                job_id: format!("race-debit-{i}"),
            };
            if use_case.execute(input).await.is_ok() {
                success.fetch_add(1, Ordering::SeqCst);
            }
        });
    }
    while set.join_next().await.is_some() {}

    let final_balance = get_balance(&pool, user_id).await;
    let ledger_sum = sum_ledger(&ledger_repo, user_id).await;
    let ok = success.load(Ordering::SeqCst);

    assert_eq!(
        ok, N as i64,
        "all debits must succeed with sufficient balance"
    );
    assert_eq!(final_balance, 5_000 - N as i64 * COST, "final balance");
    assert_eq!(ledger_sum, final_balance, "SUM(ledger) == balance");
    assert!(final_balance >= 0, "balance never negative");

    teardown(&pool, &schema).await;
}

// ━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━
// 2. Debits exceeding balance: exactly 5 succeed, 5 fail, balance 0, no negative
// ━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━

#[tokio::test]
async fn debits_exceeding_balance() {
    let Some((pool, schema)) = fresh_wallet_db().await else {
        return;
    };
    let user_id = Uuid::new_v4();
    seed_wallet(&pool, user_id, 500).await;

    let wallet_repo = Arc::new(SqlxWalletRepository::new(pool.clone()));
    let ledger_repo = Arc::new(SqlxLedgerRepository::new(pool.clone()));

    const N: usize = 10;
    let barrier = Arc::new(Barrier::new(N));
    let success = Arc::new(AtomicI64::new(0));
    let fail = Arc::new(AtomicI64::new(0));

    let mut set = tokio::task::JoinSet::new();
    for i in 0..N {
        let wallet_repo = Arc::clone(&wallet_repo);
        let ledger_repo = Arc::clone(&ledger_repo);
        let barrier = Arc::clone(&barrier);
        let success = Arc::clone(&success);
        let fail = Arc::clone(&fail);
        set.spawn(async move {
            barrier.wait().await;
            let use_case = Debit {
                wallets: wallet_repo,
                ledger: ledger_repo,
            };
            let input = DebitInput {
                user_id,
                amount: COST,
                job_id: format!("exceed-debit-{i}"),
            };
            match use_case.execute(input).await {
                Ok(_) => {
                    let _ = success.fetch_add(1, Ordering::SeqCst);
                }
                Err(DomainError::InsufficientBalance { .. }) => {
                    fail.fetch_add(1, Ordering::SeqCst);
                }
                Err(_) => {}
            }
        });
    }
    while set.join_next().await.is_some() {}

    let final_balance = get_balance(&pool, user_id).await;
    let ledger_sum = sum_ledger(&ledger_repo, user_id).await;
    let ok = success.load(Ordering::SeqCst);
    let rejected = fail.load(Ordering::SeqCst);

    assert_eq!(ok, 5, "exactly 5 debits succeed");
    assert_eq!(rejected, 5, "exactly 5 debits rejected");
    assert_eq!(final_balance, 0, "balance drained to zero");
    assert_eq!(ledger_sum, final_balance, "SUM(ledger) == balance");
    assert!(final_balance >= 0, "balance never negative");

    teardown(&pool, &schema).await;
}

// ━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━
// 3. Duplicate DEBIT job_id concurrent: exactly one DEBIT row, one charge
// ━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━

#[tokio::test]
async fn duplicate_debit_job_id_concurrent() {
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
    let job_id = "dup-debit-job";

    let mut set = tokio::task::JoinSet::new();
    for _ in 0..N {
        let wallet_repo = Arc::clone(&wallet_repo);
        let ledger_repo = Arc::clone(&ledger_repo);
        let barrier = Arc::clone(&barrier);
        let success = Arc::clone(&success);
        let fail = Arc::clone(&fail);
        let job_id = job_id.to_string();
        set.spawn(async move {
            barrier.wait().await;
            let use_case = Debit {
                wallets: wallet_repo,
                ledger: ledger_repo,
            };
            let input = DebitInput {
                user_id,
                amount: COST,
                job_id,
            };
            match use_case.execute(input).await {
                Ok(_) => {
                    let _ = success.fetch_add(1, Ordering::SeqCst);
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
    let debit_rows = count_ledger_ref(&pool, user_id, job_id, "DEBIT").await;
    let ok = success.load(Ordering::SeqCst);
    let rejected = fail.load(Ordering::SeqCst);

    assert_eq!(ok, 1, "exactly one debit succeeds for a job_id");
    assert_eq!(rejected, N as i64 - 1, "rest rejected by dedup guard");
    assert_eq!(debit_rows, 1, "exactly one DEBIT ledger row per job_id");
    assert_eq!(final_balance, 10_000 - COST, "single charge applied");
    assert_eq!(ledger_sum, final_balance, "SUM(ledger) == balance");

    teardown(&pool, &schema).await;
}

// ━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━
// 4. Duplicate REFUND job_id concurrent: exactly one REFUND row
// ━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━

#[tokio::test]
async fn duplicate_refund_job_id_concurrent() {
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
    let job_id = "dup-refund-job";

    let mut set = tokio::task::JoinSet::new();
    for _ in 0..N {
        let wallet_repo = Arc::clone(&wallet_repo);
        let ledger_repo = Arc::clone(&ledger_repo);
        let barrier = Arc::clone(&barrier);
        let success = Arc::clone(&success);
        let fail = Arc::clone(&fail);
        let job_id = job_id.to_string();
        set.spawn(async move {
            barrier.wait().await;
            let use_case = Refund {
                wallets: wallet_repo,
                ledger: ledger_repo,
            };
            let input = RefundInput {
                user_id,
                amount: COST,
                job_id,
            };
            match use_case.execute(input).await {
                Ok(_) => {
                    let _ = success.fetch_add(1, Ordering::SeqCst);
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
    let refund_rows = count_ledger_ref(&pool, user_id, job_id, "REFUND").await;
    let ok = success.load(Ordering::SeqCst);
    let rejected = fail.load(Ordering::SeqCst);

    assert_eq!(ok, 1, "exactly one refund succeeds for a job_id");
    assert_eq!(rejected, N as i64 - 1, "rest rejected by dedup guard");
    assert_eq!(refund_rows, 1, "exactly one REFUND ledger row per job_id");
    assert_eq!(final_balance, 1_000 + COST, "single refund applied");
    assert_eq!(ledger_sum, final_balance, "SUM(ledger) == balance");

    teardown(&pool, &schema).await;
}

// ━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━
// 5. Top-up idempotency key concurrent: DB enforces at-most-one key row
// NOTE: HTTP-level exactly-once (exactly one credit under concurrent same-key
// top-up requests) is proven by T-023's idempotency middleware test
// (`concurrent_same_key_executes_once`). This test covers the wallet DB
// guarantee: the idempotency_keys PK on (user_id, operation, key) is unique
// under concurrency, so at most one cached response is stored per key.
// ━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━

#[tokio::test]
async fn topup_idempotency_key_concurrent_unique_row() {
    let Some((pool, schema)) = fresh_wallet_db().await else {
        return;
    };
    let user_id = Uuid::new_v4();
    let repo = Arc::new(SqlxIdempotencyRepository::new(pool.clone()));

    const N: usize = 20;
    let barrier = Arc::new(Barrier::new(N));
    let mut set = tokio::task::JoinSet::new();
    for _ in 0..N {
        let repo = Arc::clone(&repo);
        let barrier = Arc::clone(&barrier);
        set.spawn(async move {
            barrier.wait().await;
            let _ = repo
                .store(
                    user_id,
                    "topup",
                    "key-topup-concurrent",
                    200,
                    serde_json::json!({"ok": true}),
                    chrono::Duration::days(1),
                )
                .await;
        });
    }
    while set.join_next().await.is_some() {}

    let rows = count_idempotency_keys(&pool, user_id, "topup", "key-topup-concurrent").await;
    assert_eq!(
        rows, 1,
        "exactly one idempotency key row per (user, operation, key)"
    );

    teardown(&pool, &schema).await;
}

// ━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━
// 6. Mixed race storm topup/debit/refund: balance >= 0, sum(ledger) == balance
// ━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━

#[tokio::test]
async fn mixed_race_storm_topup_debit_refund() {
    let Some((pool, schema)) = fresh_wallet_db().await else {
        return;
    };
    let user_id = Uuid::new_v4();
    seed_wallet(&pool, user_id, 5_000).await;

    let wallet_repo = Arc::new(SqlxWalletRepository::new(pool.clone()));
    let ledger_repo = Arc::new(SqlxLedgerRepository::new(pool.clone()));

    let barrier = Arc::new(Barrier::new(18));
    let success = Arc::new(AtomicI64::new(0));
    let fail = Arc::new(AtomicI64::new(0));

    let mut set = tokio::task::JoinSet::new();
    // 10 debits of 100
    for i in 0..10usize {
        let w = Arc::clone(&wallet_repo);
        let l = Arc::clone(&ledger_repo);
        let b = Arc::clone(&barrier);
        let s = Arc::clone(&success);
        let f = Arc::clone(&fail);
        set.spawn(async move {
            b.wait().await;
            let u = Debit {
                wallets: w,
                ledger: l,
            };
            match u
                .execute(DebitInput {
                    user_id,
                    amount: COST,
                    job_id: format!("mix-debit-{i}"),
                })
                .await
            {
                Ok(_) => {
                    s.fetch_add(1, Ordering::SeqCst);
                }
                Err(_) => {
                    f.fetch_add(1, Ordering::SeqCst);
                }
            }
        });
    }
    // 5 topups of 200
    for i in 0..5usize {
        let w = Arc::clone(&wallet_repo);
        let l = Arc::clone(&ledger_repo);
        let b = Arc::clone(&barrier);
        let s = Arc::clone(&success);
        let f = Arc::clone(&fail);
        let idem_repo = Arc::new(SqlxIdempotencyRepository::new(pool.clone()));
        set.spawn(async move {
            b.wait().await;
            let u = Topup {
                wallets: w,
                ledger: l,
                idempotency: idem_repo,
                clock: Arc::new(docuflow_wallet::application::ports::SystemClock),
            };
            match u
                .execute(TopupInput {
                    user_id,
                    amount: 200,
                    payment_reference: format!("mix-topup-{i}"),
                    idempotency_key: format!("mix-topup-key-{i}"),
                })
                .await
            {
                Ok(_) => {
                    s.fetch_add(1, Ordering::SeqCst);
                }
                Err(_) => {
                    f.fetch_add(1, Ordering::SeqCst);
                }
            }
        });
    }
    // 3 refunds of 150
    for i in 0..3usize {
        let w = Arc::clone(&wallet_repo);
        let l = Arc::clone(&ledger_repo);
        let b = Arc::clone(&barrier);
        let s = Arc::clone(&success);
        let f = Arc::clone(&fail);
        set.spawn(async move {
            b.wait().await;
            let u = Refund {
                wallets: w,
                ledger: l,
            };
            match u
                .execute(RefundInput {
                    user_id,
                    amount: 150,
                    job_id: format!("mix-refund-{i}"),
                })
                .await
            {
                Ok(_) => {
                    s.fetch_add(1, Ordering::SeqCst);
                }
                Err(_) => {
                    f.fetch_add(1, Ordering::SeqCst);
                }
            }
        });
    }
    while set.join_next().await.is_some() {}

    let final_balance = get_balance(&pool, user_id).await;
    let ledger_sum = sum_ledger(&ledger_repo, user_id).await;
    let ok = success.load(Ordering::SeqCst);
    let rejected = fail.load(Ordering::SeqCst);

    // 5000 - 10*100 + 5*200 + 3*150 = 5450; all succeed (balance never near zero).
    assert_eq!(ok, 18, "all mixed operations succeed");
    assert_eq!(rejected, 0, "no rejections with sufficient balance");
    assert_eq!(final_balance, 5_450, "mixed storm final balance");
    assert_eq!(ledger_sum, final_balance, "SUM(ledger) == balance");
    assert!(final_balance >= 0, "balance never negative");

    teardown(&pool, &schema).await;
}
