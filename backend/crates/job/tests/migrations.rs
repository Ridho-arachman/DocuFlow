//! Migration tests for the job service (T-030).
//! Applies all `backend/migrations/job/*.up.sql` fresh into an isolated schema
//! on a real PostgreSQL 16, verifies tables/constraints/indexes against
//! DATABASE.md §3.7/§3.6/§3.5/§5, then runs all `.down.sql` migrations.
//!
//! Requires `DOCUFLOW_TEST_DATABASE_URL` (PostgreSQL 16 job_db); skipped when
//! unset so unit-only runs stay green. CI provides the database.

use sqlx::{postgres::PgPoolOptions, Connection, Executor, PgConnection, PgPool, Row};
use std::str::FromStr;
use uuid::Uuid;

const MIGRATIONS_DIR: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/../../migrations/job");

async fn fresh_job_db() -> Option<(PgPool, String)> {
    let url = std::env::var("DOCUFLOW_TEST_DATABASE_URL").ok()?;
    let mut conn = PgConnection::connect(&url)
        .await
        .expect("connect to DOCUFLOW_TEST_DATABASE_URL");

    let schema = format!("t030_job_{}", Uuid::new_v4().as_simple());
    conn.execute(format!("CREATE SCHEMA {schema}").as_str())
        .await
        .expect("create test schema");
    conn.execute(format!("SET search_path TO {schema}").as_str())
        .await
        .expect("set search_path");

    apply_migrations(&mut conn, "up").await;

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

async fn apply_migrations(conn: &mut PgConnection, direction: &str) {
    let mut paths: Vec<_> = std::fs::read_dir(MIGRATIONS_DIR)
        .expect("read migrations dir")
        .filter_map(|e| e.ok().map(|e| e.path()))
        .filter(|p| {
            p.extension().and_then(|s| s.to_str()) == Some("sql")
                && p.file_name()
                    .and_then(|n| n.to_str())
                    .is_some_and(|n| n.ends_with(&format!(".{direction}.sql")))
        })
        .collect();
    paths.sort();
    assert!(
        !paths.is_empty(),
        "no job .{direction}.sql migrations in {MIGRATIONS_DIR}"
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
}

async fn teardown(pool: &PgPool, schema: &str) {
    apply_direction(pool, schema, "down").await;
    let mut conn = pool.acquire().await.expect("acquire connection");
    let _ = conn
        .execute(format!("DROP SCHEMA IF EXISTS {schema} CASCADE").as_str())
        .await;
}

async fn apply_direction(pool: &PgPool, schema: &str, direction: &str) {
    let mut conn = pool.acquire().await.expect("acquire connection");
    conn.execute(format!("SET search_path TO {schema}").as_str())
        .await
        .expect("set search_path");
    let mut paths: Vec<_> = std::fs::read_dir(MIGRATIONS_DIR)
        .expect("read migrations dir")
        .filter_map(|e| e.ok().map(|e| e.path()))
        .filter(|p| {
            p.extension().and_then(|s| s.to_str()) == Some("sql")
                && p.file_name()
                    .and_then(|n| n.to_str())
                    .is_some_and(|n| n.ends_with(&format!(".{direction}.sql")))
        })
        .collect();
    paths.sort_by(|a, b| b.cmp(a)); // reverse order for down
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
}

async fn column_exists(
    pool: &PgPool,
    table: &str,
    column: &str,
) -> bool {
        sqlx::query(
            "SELECT count(*) AS n FROM information_schema.columns
             WHERE table_schema = current_schema() AND table_name = $1 AND column_name = $2",
        )
        .bind(table)
        .bind(column)
        .fetch_one(pool)
        .await
        .map(|r| r.try_get::<i64, _>("n").unwrap_or(0) > 0)
        .unwrap_or(false)
    }

async fn constraint_exists(pool: &PgPool, name: &str) -> bool {
        sqlx::query(
            "SELECT count(*) AS n FROM pg_constraint
             WHERE conname = $1 AND connamespace = current_schema()::regnamespace",
        )
        .bind(name)
        .fetch_one(pool)
        .await
        .map(|r| r.try_get::<i64, _>("n").unwrap_or(0) > 0)
        .unwrap_or(false)
    }

async fn index_exists(pool: &PgPool, name: &str) -> bool {
        sqlx::query(
            "SELECT count(*) AS n FROM pg_indexes
             WHERE schemaname = current_schema() AND indexname = $1",
        )
        .bind(name)
        .fetch_one(pool)
        .await
        .map(|r| r.try_get::<i64, _>("n").unwrap_or(0) > 0)
        .unwrap_or(false)
    }

async fn table_exists(pool: &PgPool, name: &str) -> bool {
        sqlx::query(
            "SELECT count(*) AS n FROM information_schema.tables
             WHERE table_schema = current_schema() AND table_name = $1",
        )
        .bind(name)
        .fetch_one(pool)
        .await
        .map(|r| r.try_get::<i64, _>("n").unwrap_or(0) > 0)
        .unwrap_or(false)
    }

#[tokio::test]
async fn job_db_migrations_up_and_down() {
    let Some((pool, schema)) = fresh_job_db().await else {
        return;
    };

    // ---- All tables exist after up ----
    assert!(
        table_exists(&pool, "jobs").await,
        "jobs table must exist after up"
    );
    assert!(
        table_exists(&pool, "outbox_events").await,
        "outbox_events table must exist after up"
    );
    assert!(
        table_exists(&pool, "idempotency_keys").await,
        "idempotency_keys table must exist after up"
    );

    // ---- jobs columns (§3.7) ----
    for col in [
        "id",
        "user_id",
        "operation_code",
        "status",
        "source_object_key",
        "result_object_key",
        "input_size_bytes",
        "credits_charged",
        "failure_code",
        "created_at",
        "updated_at",
        "completed_at",
    ] {
        assert!(
            column_exists(&pool, "jobs", col).await,
            "jobs.{col} column must exist"
        );
    }

    // ---- jobs constraints ----
    assert!(
        constraint_exists(&pool, "jobs_pkey").await,
        "jobs_pkey constraint must exist"
    );
    assert!(
        constraint_exists(&pool, "jobs_status_check").await,
        "jobs_status_check constraint must exist (§4 state machine)"
    );

    // ---- jobs indexes (§5) ----
    assert!(
        index_exists(&pool, "idx_jobs_user_id_created_at").await,
        "idx_jobs_user_id_created_at index must exist"
    );
    assert!(
        index_exists(&pool, "uq_jobs_source_object_key").await,
        "uq_jobs_source_object_key unique index must exist"
    );

    // ---- outbox_events columns & constraints (§3.6) ----
    for col in [
        "id",
        "aggregate_type",
        "aggregate_id",
        "event_type",
        "payload",
        "status",
        "created_at",
    ] {
        assert!(
            column_exists(&pool, "outbox_events", col).await,
            "outbox_events.{col} column must exist"
        );
    }
    assert!(
        constraint_exists(&pool, "outbox_events_pkey").await,
        "outbox_events_pkey constraint must exist"
    );
    assert!(
        constraint_exists(&pool, "outbox_events_status_check").await,
        "outbox_events_status_check constraint must exist (PENDING/PUBLISHED)"
    );
    assert!(
        index_exists(&pool, "idx_outbox_events_status").await,
        "idx_outbox_events_status index must exist"
    );
    assert!(
        index_exists(&pool, "idx_outbox_events_status_created_at").await,
        "idx_outbox_events_status_created_at index must exist (poller query)"
    );

    // ---- idempotency_keys columns & constraints (§3.5, T-023) ----
    for col in [
        "user_id",
        "operation",
        "key",
        "response_status",
        "response_body",
        "request_hash",
        "created_at",
        "expires_at",
    ] {
        assert!(
            column_exists(&pool, "idempotency_keys", col).await,
            "idempotency_keys.{col} column must exist"
        );
    }
    assert!(
        constraint_exists(&pool, "idempotency_keys_pkey").await,
        "idempotency_keys_pkey constraint must exist ((user_id, operation, key))"
    );
    assert!(
        index_exists(&pool, "idx_idempotency_keys_expires_at").await,
        "idx_idempotency_keys_expires_at index must exist"
    );

    // ---- Down migrations drop everything ----
    apply_direction(&pool, &schema, "down").await;
    assert!(
        !table_exists(&pool, "jobs").await,
        "jobs table must be dropped by down"
    );
    assert!(
        !table_exists(&pool, "outbox_events").await,
        "outbox_events table must be dropped by down"
    );
    assert!(
        !table_exists(&pool, "idempotency_keys").await,
        "idempotency_keys table must be dropped by down"
    );

    teardown(&pool, &schema).await;
}

/// Split a SQL script into individual statements (honoring comments, string
/// literals, identifiers, and dollar-quoted bodies).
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
