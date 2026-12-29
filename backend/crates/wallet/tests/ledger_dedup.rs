//! Integration test — wallet_ledger dedup guard (T-021, ADR 006).
//!
//! Proves the structural money invariant: **at most one DEBIT and one REFUND
//! per job_id** (`reference_id` + `transaction_type`), enforced by the
//! non-partitioned `wallet_ledger_dedup` table + AFTER INSERT trigger on
//! `wallet_ledger` — including duplicates that land in a *different monthly
//! partition* (the partitioned-table unique problem from DATABASE.md §3.4).
//!
//! Requires a running PostgreSQL 16 and the env var
//! `DOCUFLOW_TEST_DATABASE_URL`, e.g.
//! `postgres://docuflow:docuflow@localhost:5432/wallet_db`.
//! When the env var is unset the test is skipped, so unit-only runs stay
//! green. All `backend/migrations/wallet/*.up.sql` are applied fresh into an
//! isolated schema per test (TESTING.md §3: fresh migrations per run, no
//! shared mutable state).

use sqlx::postgres::PgConnection;
use sqlx::{Connection, Executor, Row};
use std::time::{SystemTime, UNIX_EPOCH};

const MIGRATIONS_DIR: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/../../migrations/wallet");

/// Connect to the test database, create an isolated schema, set it as the
/// session search_path, and apply every wallet `.up.sql` migration in
/// filename order. Returns the connection + schema name (caller drops it).
///
/// Returns `None` when `DOCUFLOW_TEST_DATABASE_URL` is unset (skip).
async fn fresh_wallet_db() -> Option<(PgConnection, String)> {
    let Ok(url) = std::env::var("DOCUFLOW_TEST_DATABASE_URL") else {
        eprintln!(
            "SKIP ledger_dedup: DOCUFLOW_TEST_DATABASE_URL not set \
             (start PostgreSQL 16 and point it at a wallet database)"
        );
        return None;
    };

    let mut conn = PgConnection::connect(&url)
        .await
        .expect("connect to DOCUFLOW_TEST_DATABASE_URL");

    let schema = format!(
        "t021_dedup_{}_{}",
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

    Some((conn, schema))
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

#[cfg(test)]
mod splitter_tests {
    use super::split_sql_statements;

    #[test]
    fn keeps_plpgsql_dollar_body_in_one_statement() {
        let sql = "CREATE FUNCTION f() RETURNS trigger AS $$\n\
                   BEGIN\n\
                       INSERT INTO t (a) VALUES (NEW.a);\n\
                   END;\n\
                   $$ LANGUAGE plpgsql;\n\
                   CREATE TRIGGER tr AFTER INSERT ON t FOR EACH ROW EXECUTE FUNCTION f();";
        let stmts = split_sql_statements(sql);
        assert_eq!(stmts.len(), 2, "got: {stmts:#?}");
        assert!(stmts[0].starts_with("CREATE FUNCTION"));
        assert!(stmts[0].contains("INSERT INTO t (a) VALUES (NEW.a);"));
        assert!(stmts[0].ends_with("LANGUAGE plpgsql"));
        assert!(stmts[1].starts_with("CREATE TRIGGER"));
    }

    #[test]
    fn skips_comments_and_string_literals() {
        let sql = "-- leading comment\nSELECT 1; /* inline ; comment */ \
                   SELECT 'a;b' AS s;";
        let stmts = split_sql_statements(sql);
        assert_eq!(stmts.len(), 2, "got: {stmts:#?}");
        assert_eq!(stmts[0], "SELECT 1");
        assert_eq!(stmts[1], "SELECT 'a;b' AS s");
    }
}

/// Drop the isolated schema (best effort — unique names leave no stale state
/// even if a test panics before teardown).
async fn teardown(conn: &mut PgConnection, schema: &str) {
    let _ = conn
        .execute(format!("DROP SCHEMA IF EXISTS {schema} CASCADE").as_str())
        .await;
}

/// Insert one ledger row with an explicit `created_at` (partitions are
/// month-ranged; explicit timestamps keep the test date-independent).
#[allow(clippy::too_many_arguments)]
async fn insert_ledger(
    conn: &mut PgConnection,
    id: &str,
    user_id: &str,
    amount: i64,
    transaction_type: &str,
    reference_id: &str,
    created_at: &str,
) -> sqlx::Result<()> {
    sqlx::query(
        "INSERT INTO wallet_ledger (id, user_id, amount, transaction_type, reference_id, created_at)
         VALUES ($1::uuid, $2::uuid, $3, $4, $5, $6::timestamptz)",
    )
    .bind(id)
    .bind(user_id)
    .bind(amount)
    .bind(transaction_type)
    .bind(reference_id)
    .bind(created_at)
    .execute(conn)
    .await
    .map(|_| ())
}

/// Count ledger rows for one (reference_id, transaction_type) pair.
async fn ledger_count(conn: &mut PgConnection, reference_id: &str, transaction_type: &str) -> i64 {
    sqlx::query(
        "SELECT count(*) AS n FROM wallet_ledger
         WHERE reference_id = $1 AND transaction_type = $2",
    )
    .bind(reference_id)
    .bind(transaction_type)
    .fetch_one(conn)
    .await
    .expect("count ledger rows")
    .try_get::<i64, _>("n")
    .expect("count as i64")
}

/// Sum ledger amounts for one (reference_id, transaction_type) pair.
async fn ledger_sum(conn: &mut PgConnection, reference_id: &str, transaction_type: &str) -> i64 {
    sqlx::query(
        // sum(BIGINT) is NUMERIC in PostgreSQL; cast back so sqlx decodes i64.
        "SELECT coalesce(sum(amount), 0)::bigint AS s FROM wallet_ledger
         WHERE reference_id = $1 AND transaction_type = $2",
    )
    .bind(reference_id)
    .bind(transaction_type)
    .fetch_one(conn)
    .await
    .expect("sum ledger rows")
    .try_get::<i64, _>("s")
    .expect("sum as i64")
}

/// Assert the error is a PostgreSQL unique violation (SQLSTATE 23505) —
/// i.e. the dedup guard rejected the row, not some unrelated failure.
fn assert_unique_violation(err: &sqlx::Error, context: &str) {
    let db_err = err
        .as_database_error()
        .unwrap_or_else(|| panic!("{context}: expected a database error, got {err:?}"));
    assert_eq!(
        db_err.code().as_deref(),
        Some("23505"),
        "{context}: expected SQLSTATE 23505 (unique_violation), got {:?} in: {db_err}",
        db_err.code()
    );
}

const USER: &str = "11111111-1111-1111-1111-111111111111";

/// The core invariant (PRD §1.3 zero double-spend): a second DEBIT for the
/// same job_id is rejected; exactly one DEBIT row exists and the debited
/// total equals the single charge.
#[tokio::test]
async fn duplicate_debit_per_job_is_rejected() {
    let Some((mut conn, schema)) = fresh_wallet_db().await else {
        return;
    };

    insert_ledger(
        &mut conn,
        "aaaaaaaa-0000-0000-0000-000000000001",
        USER,
        -500,
        "DEBIT",
        "job-001",
        "2026-12-15 10:00:00+00",
    )
    .await
    .expect("first DEBIT succeeds");

    let dup = insert_ledger(
        &mut conn,
        "aaaaaaaa-0000-0000-0000-000000000002",
        USER,
        -500,
        "DEBIT",
        "job-001",
        "2026-12-20 11:00:00+00",
    )
    .await
    .expect_err("duplicate DEBIT for the same job_id must be rejected");
    assert_unique_violation(&dup, "duplicate DEBIT");

    assert_eq!(ledger_count(&mut conn, "job-001", "DEBIT").await, 1);
    assert_eq!(ledger_sum(&mut conn, "job-001", "DEBIT").await, -500);

    teardown(&mut conn, &schema).await;
}

/// The partitioned-table problem (DATABASE.md §3.4): a unique constraint on
/// the partitioned ledger cannot exclude the partition key, so a
/// ledger-local constraint would miss duplicates landing in a *different
/// month*. The non-partitioned dedup guard rejects them anyway.
#[tokio::test]
async fn duplicate_debit_across_partitions_is_rejected() {
    let Some((mut conn, schema)) = fresh_wallet_db().await else {
        return;
    };

    insert_ledger(
        &mut conn,
        "bbbbbbbb-0000-0000-0000-000000000001",
        USER,
        -300,
        "DEBIT",
        "job-002",
        "2026-12-28 23:59:00+00",
    )
    .await
    .expect("first DEBIT (December partition) succeeds");

    let dup = insert_ledger(
        &mut conn,
        "bbbbbbbb-0000-0000-0000-000000000002",
        USER,
        -300,
        "DEBIT",
        "job-002",
        "2027-01-01 00:01:00+00",
    )
    .await
    .expect_err("duplicate DEBIT in a different monthly partition must be rejected");
    assert_unique_violation(&dup, "cross-partition duplicate DEBIT");

    assert_eq!(ledger_count(&mut conn, "job-002", "DEBIT").await, 1);
    assert_eq!(ledger_sum(&mut conn, "job-002", "DEBIT").await, -300);

    teardown(&mut conn, &schema).await;
}

/// Refunds are at-most-once per job_id too (ADR 002 §5): a duplicated
/// refund (e.g. duplicate `job.failed` delivery) is rejected.
#[tokio::test]
async fn duplicate_refund_per_job_is_rejected() {
    let Some((mut conn, schema)) = fresh_wallet_db().await else {
        return;
    };

    insert_ledger(
        &mut conn,
        "cccccccc-0000-0000-0000-000000000001",
        USER,
        500,
        "REFUND",
        "job-003",
        "2026-12-16 09:00:00+00",
    )
    .await
    .expect("first REFUND succeeds");

    let dup = insert_ledger(
        &mut conn,
        "cccccccc-0000-0000-0000-000000000002",
        USER,
        500,
        "REFUND",
        "job-003",
        "2026-12-16 09:05:00+00",
    )
    .await
    .expect_err("duplicate REFUND for the same job_id must be rejected");
    assert_unique_violation(&dup, "duplicate REFUND");

    assert_eq!(ledger_count(&mut conn, "job-003", "REFUND").await, 1);
    assert_eq!(ledger_sum(&mut conn, "job-003", "REFUND").await, 500);

    teardown(&mut conn, &schema).await;
}

/// The guard must not over-block: DEBIT and REFUND for the *same* job_id are
/// different transaction types and both must succeed (debit → later refund
/// is the normal saga outcome for a failed job).
#[tokio::test]
async fn debit_then_refund_for_same_job_is_allowed() {
    let Some((mut conn, schema)) = fresh_wallet_db().await else {
        return;
    };

    insert_ledger(
        &mut conn,
        "dddddddd-0000-0000-0000-000000000001",
        USER,
        -400,
        "DEBIT",
        "job-004",
        "2026-12-17 08:00:00+00",
    )
    .await
    .expect("DEBIT succeeds");
    insert_ledger(
        &mut conn,
        "dddddddd-0000-0000-0000-000000000002",
        USER,
        400,
        "REFUND",
        "job-004",
        "2026-12-17 08:30:00+00",
    )
    .await
    .expect("REFUND for the same job_id succeeds (different transaction_type)");

    assert_eq!(ledger_count(&mut conn, "job-004", "DEBIT").await, 1);
    assert_eq!(ledger_count(&mut conn, "job-004", "REFUND").await, 1);

    teardown(&mut conn, &schema).await;
}

/// Different jobs may each be debited/refunded independently, and a TOPUP
/// (reference = payment_ref) is guarded the same way — the mechanism is
/// type-agnostic on (reference_id, transaction_type).
#[tokio::test]
async fn distinct_references_are_not_blocked() {
    let Some((mut conn, schema)) = fresh_wallet_db().await else {
        return;
    };

    insert_ledger(
        &mut conn,
        "eeeeeeee-0000-0000-0000-000000000001",
        USER,
        -100,
        "DEBIT",
        "job-005a",
        "2026-12-18 10:00:00+00",
    )
    .await
    .expect("DEBIT job-005a succeeds");
    insert_ledger(
        &mut conn,
        "eeeeeeee-0000-0000-0000-000000000002",
        USER,
        -200,
        "DEBIT",
        "job-005b",
        "2026-12-18 10:01:00+00",
    )
    .await
    .expect("DEBIT job-005b succeeds");
    insert_ledger(
        &mut conn,
        "eeeeeeee-0000-0000-0000-000000000003",
        USER,
        10_000,
        "TOPUP",
        "pay-005",
        "2026-12-18 09:00:00+00",
    )
    .await
    .expect("TOPUP pay-005 succeeds");

    let dup_topup = insert_ledger(
        &mut conn,
        "eeeeeeee-0000-0000-0000-000000000004",
        USER,
        10_000,
        "TOPUP",
        "pay-005",
        "2026-12-18 09:02:00+00",
    )
    .await
    .expect_err("duplicate TOPUP for the same payment_ref must be rejected");
    assert_unique_violation(&dup_topup, "duplicate TOPUP");

    assert_eq!(ledger_count(&mut conn, "job-005a", "DEBIT").await, 1);
    assert_eq!(ledger_count(&mut conn, "job-005b", "DEBIT").await, 1);
    assert_eq!(ledger_count(&mut conn, "pay-005", "TOPUP").await, 1);

    teardown(&mut conn, &schema).await;
}
