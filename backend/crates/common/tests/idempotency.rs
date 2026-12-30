//! Integration tests for the idempotency middleware (T-023).
//!
//! Real PostgreSQL 16 via `DOCUFLOW_TEST_DATABASE_URL`; skipped when unset so
//! unit-only runs stay green (TESTING.md §3). CI provides the database so these
//! MUST run there, not skip.
//!
//! Security behaviour (T-023 HIGH / T-024 MEDIUM):
//!  - `user_id`/`operation` come ONLY from the trusted `IdempotencyScope`
//!    extension installed by the auth layer; the middleware FAILS CLOSED (401)
//!    when absent;
//!  - client `x-idempotency-user` / `x-idempotency-operation` headers are
//!    stripped and never trusted (no IDOR / broken access control);
//!  - `Idempotency-Key` validated: non-empty, <=255 (`VARCHAR(255)`), safe
//!    charset — rejected (400), never silently truncated;
//!  - request body capped at 1 MiB before `to_bytes` (413 when exceeded);
//!  - scope `(user, operation, key)` independent; replay / 409 / expiry /
//!    concurrency as before.

use axum::{
    body::Body,
    extract::{Request, State},
    http::{Request as HttpRequest, StatusCode},
    middleware::{from_fn, from_fn_with_state, Next},
    response::Response,
    routing::post,
    Router,
};
use docuflow_common::idempotency::{IdempotencyScope, IdempotencyStore, SqlxIdempotencyStore};
use serde_json::{from_str as json_from_str, Value};
use sqlx::postgres::PgPoolOptions;
use sqlx::{Connection, Executor, PgConnection, PgPool, Row};
use std::str::FromStr;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;
use tower::util::ServiceExt;
use uuid::Uuid;

const MIGRATIONS_DIR: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/../../migrations/wallet");

/// Trusted user ids set by the auth layer (never from client headers).
const USER_A: &str = "11111111-1111-1111-1111-111111111111";
const USER_B: &str = "22222222-2222-2222-2222-222222222222";

const CACHED_BODY: &str = r#"{"ok":true,"credits_charged":1}"#;
const B_CACHED_BODY: &str = r#"{"b":true}"#;

fn json_eq(a: &str, b: &str) -> bool {
    json_from_str::<Value>(a).ok() == json_from_str::<Value>(b).ok()
}

#[derive(Clone)]
struct AppState {
    store: Arc<dyn IdempotencyStore>,
    counter: Arc<AtomicUsize>,
}

async fn echo_handler(State(state): State<AppState>) -> (StatusCode, String) {
    state.counter.fetch_add(1, Ordering::SeqCst);
    (
        StatusCode::OK,
        r#"{"ok":true,"credits_charged":1}"#.to_string(),
    )
}

/// Build a router where the auth layer has already installed a trusted
/// `IdempotencyScope { user_id, operation }` in request extensions.
/// Client `x-idempotency-user` / `x-idempotency-operation` headers are ignored.
fn app_with(
    store: SqlxIdempotencyStore,
    counter: Arc<AtomicUsize>,
    user_id: Uuid,
    operation: &str,
) -> Router {
    let state = AppState {
        store: Arc::new(store) as Arc<dyn IdempotencyStore>,
        counter,
    };
    let scope = IdempotencyScope {
        user_id,
        operation: operation.to_string(),
    };
    Router::new()
        .route("/", post(echo_handler))
        .with_state(state.clone())
        // Inner: idempotency middleware reads the trusted scope.
        .layer(from_fn_with_state(state, idempotency_mw))
        // Outer: auth-layer simulation installs the trusted scope first.
        .layer(from_fn(move |mut request: Request, next: Next| {
            let scope = scope.clone();
            async move {
                request.extensions_mut().insert(scope);
                next.run(request).await
            }
        }))
}

/// Router with NO trusted scope (auth layer absent) — asserts fail-closed 401.
fn app_without_scope(store: SqlxIdempotencyStore, counter: Arc<AtomicUsize>) -> Router {
    let state = AppState {
        store: Arc::new(store) as Arc<dyn IdempotencyStore>,
        counter,
    };
    Router::new()
        .route("/", post(echo_handler))
        .with_state(state.clone())
        .layer(from_fn_with_state(state, idempotency_mw))
}

/// Exposes the store from `AppState` to the transport-level `idempotency_middleware`.
async fn idempotency_mw(
    State(state): State<AppState>,
    request: Request,
    next: Next,
) -> Result<Response, StatusCode> {
    docuflow_common::idempotency::idempotency_middleware(State(state.store), request, next).await
}

/// Build a request carrying only the `Idempotency-Key` header + body. No
/// `x-idempotency-user` / `x-idempotency-operation` headers (those are ignored).
fn req(key: &str, body: &str) -> HttpRequest<Body> {
    HttpRequest::post("/")
        .header("idempotency-key", key)
        .header("content-type", "application/json")
        .body(Body::from(body.to_string()))
        .unwrap()
}

/// Build a request that forges `x-idempotency-user` and `x-idempotency-operation`
/// (both must be ignored by the middleware).
fn req_spoofed(
    key: &str,
    body: &str,
    forged_user: &str,
    forged_operation: &str,
) -> HttpRequest<Body> {
    HttpRequest::post("/")
        .header("idempotency-key", key)
        .header("x-idempotency-user", forged_user)
        .header("x-idempotency-operation", forged_operation)
        .header("content-type", "application/json")
        .body(Body::from(body.to_string()))
        .unwrap()
}

async fn status_and_body(resp: axum::response::Response) -> (StatusCode, String) {
    let status = resp.status();
    let bytes = axum::body::to_bytes(resp.into_body(), usize::MAX)
        .await
        .expect("read response body");
    (status, String::from_utf8_lossy(&bytes).to_string())
}

/// Connect, create an isolated schema, apply the wallet idempotency migrations
/// (000005 create + 000006 request_hash) fresh, return pool + schema name.
async fn fresh_idempotency_db() -> Option<(PgPool, String)> {
    let url = std::env::var("DOCUFLOW_TEST_DATABASE_URL").ok()?;
    let mut conn = PgConnection::connect(&url)
        .await
        .expect("connect to DOCUFLOW_TEST_DATABASE_URL");

    // UUID-based schema name: unique per test, safe against concurrent-test collisions.
    let schema = format!("t023_idem_{}", Uuid::new_v4().as_simple());
    conn.execute(format!("CREATE SCHEMA {schema}").as_str())
        .await
        .expect("create test schema");
    conn.execute(format!("SET search_path TO {schema}").as_str())
        .await
        .expect("set search_path");

    // Apply only the idempotency_keys migrations (simple SQL, no dollar quoting).
    let mut paths: Vec<_> = std::fs::read_dir(MIGRATIONS_DIR)
        .expect("read migrations dir")
        .filter_map(|e| e.ok().map(|e| e.path()))
        .filter(|p| {
            p.extension().and_then(|s| s.to_str()) == Some("sql")
                && p.file_name()
                    .and_then(|n| n.to_str())
                    .is_some_and(|n| n.ends_with(".up.sql") && n.contains("idempotency"))
        })
        .collect();
    paths.sort();
    assert!(
        !paths.is_empty(),
        "no idempotency migrations in {MIGRATIONS_DIR}"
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

/// Count idempotency_keys rows for a scope.
async fn count_keys(pool: &PgPool, user: &str, operation: &str, key: &str) -> i64 {
    let user_id = Uuid::parse_str(user).expect("valid uuid");
    sqlx::query(
        "SELECT count(*) AS n FROM idempotency_keys
         WHERE user_id = $1 AND operation = $2 AND key = $3",
    )
    .bind(user_id)
    .bind(operation)
    .bind(key)
    .fetch_one(pool)
    .await
    .expect("count keys")
    .try_get::<i64, _>("n")
    .expect("count as i64")
}

// ━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━
// Replay
// ━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━

#[tokio::test]
async fn replay_returns_cached_response_without_re_execution() {
    let Some((pool, schema)) = fresh_idempotency_db().await else {
        return;
    };
    let counter = Arc::new(AtomicUsize::new(0));
    let store = SqlxIdempotencyStore::new(pool.clone());
    let app = app_with(
        store,
        Arc::clone(&counter),
        Uuid::parse_str(USER_A).unwrap(),
        "topup",
    );

    let (status, body) =
        status_and_body(app.clone().oneshot(req("k-1", r#"{"a":1}"#)).await.unwrap()).await;
    assert_eq!(status, StatusCode::OK);
    assert!(
        json_eq(&body, CACHED_BODY),
        "replayed body mismatch: {body}"
    );
    assert_eq!(
        counter.load(Ordering::SeqCst),
        1,
        "first request executes handler"
    );

    // Replay: same key + same body ⇒ cached response, handler NOT re-executed.
    let (status, body) =
        status_and_body(app.clone().oneshot(req("k-1", r#"{"a":1}"#)).await.unwrap()).await;
    assert_eq!(status, StatusCode::OK);
    assert!(
        json_eq(&body, CACHED_BODY),
        "replayed body mismatch: {body}"
    );
    assert_eq!(
        counter.load(Ordering::SeqCst),
        1,
        "replay must not re-execute handler"
    );

    // Exactly one cached row.
    assert_eq!(count_keys(&pool, USER_A, "topup", "k-1").await, 1);

    teardown(&pool, &schema).await;
}

// ━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━
// Same key, different body => 409
// ━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━

#[tokio::test]
async fn same_key_different_body_returns_409() {
    let Some((pool, schema)) = fresh_idempotency_db().await else {
        return;
    };
    let counter = Arc::new(AtomicUsize::new(0));
    let store = SqlxIdempotencyStore::new(pool.clone());
    let app = app_with(
        store,
        Arc::clone(&counter),
        Uuid::parse_str(USER_A).unwrap(),
        "topup",
    );

    let (status, _) =
        status_and_body(app.clone().oneshot(req("k-2", r#"{"a":1}"#)).await.unwrap()).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(counter.load(Ordering::SeqCst), 1);

    // Same key, different body ⇒ 409 IDEMPOTENCY_KEY_REUSED, handler not re-executed.
    let (status, body) =
        status_and_body(app.clone().oneshot(req("k-2", r#"{"a":2}"#)).await.unwrap()).await;
    assert_eq!(status, StatusCode::CONFLICT);
    assert!(
        body.contains("IDEMPOTENCY_KEY_REUSED"),
        "body must name the error code: {body}"
    );
    assert_eq!(
        counter.load(Ordering::SeqCst),
        1,
        "conflict must not re-execute handler"
    );

    teardown(&pool, &schema).await;
}

// ━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━
// Scope: user and operation are independent
// ━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━

#[tokio::test]
async fn scope_user_and_operation_are_independent() {
    let Some((pool, schema)) = fresh_idempotency_db().await else {
        return;
    };
    let counter = Arc::new(AtomicUsize::new(0));
    let store = SqlxIdempotencyStore::new(pool.clone());

    // Same key, different user ⇒ independent.
    let app_a = app_with(
        store.clone(),
        Arc::clone(&counter),
        Uuid::parse_str(USER_A).unwrap(),
        "topup",
    );
    let (s1, _) = status_and_body(
        app_a
            .clone()
            .oneshot(req("k-shared", r#"{"b":1}"#))
            .await
            .unwrap(),
    )
    .await;
    assert_eq!(s1, StatusCode::OK);
    assert_eq!(counter.load(Ordering::SeqCst), 1);

    let app_b = app_with(
        store.clone(),
        Arc::clone(&counter),
        Uuid::parse_str(USER_B).unwrap(),
        "topup",
    );
    let (s2, _) = status_and_body(
        app_b
            .clone()
            .oneshot(req("k-shared", r#"{"b":1}"#))
            .await
            .unwrap(),
    )
    .await;
    assert_eq!(s2, StatusCode::OK);
    assert_eq!(counter.load(Ordering::SeqCst), 2);

    // Same key, same user, different operation ⇒ independent.
    let app_refund = app_with(
        store.clone(),
        Arc::clone(&counter),
        Uuid::parse_str(USER_A).unwrap(),
        "refund",
    );
    let (s3, _) = status_and_body(
        app_refund
            .clone()
            .oneshot(req("k-shared", r#"{"b":1}"#))
            .await
            .unwrap(),
    )
    .await;
    assert_eq!(s3, StatusCode::OK);
    assert_eq!(counter.load(Ordering::SeqCst), 3);

    // Replay of the first scope (USER_A/topup/k-shared) ⇒ no re-execution.
    let (s4, _) = status_and_body(
        app_a
            .clone()
            .oneshot(req("k-shared", r#"{"b":1}"#))
            .await
            .unwrap(),
    )
    .await;
    assert_eq!(s4, StatusCode::OK);
    assert_eq!(
        counter.load(Ordering::SeqCst),
        3,
        "replay must not re-execute"
    );

    // Distinct rows confirm scope independence at the DB level.
    assert_eq!(count_keys(&pool, USER_A, "topup", "k-shared").await, 1);
    assert_eq!(count_keys(&pool, USER_B, "topup", "k-shared").await, 1);
    assert_eq!(count_keys(&pool, USER_A, "refund", "k-shared").await, 1);

    teardown(&pool, &schema).await;
}

// ━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━
// Expired key => treated as new
// ━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━

#[tokio::test]
async fn expired_key_treated_as_new_request() {
    let Some((pool, schema)) = fresh_idempotency_db().await else {
        return;
    };
    let counter = Arc::new(AtomicUsize::new(0));
    let store = SqlxIdempotencyStore::new(pool.clone());
    let app = app_with(
        store,
        Arc::clone(&counter),
        Uuid::parse_str(USER_A).unwrap(),
        "topup",
    );

    let user_id = Uuid::parse_str(USER_A).expect("valid uuid");
    // Pre-insert an EXPIRED row for the same scope+key so expiry must be honoured.
    sqlx::query(
        "INSERT INTO idempotency_keys
             (user_id, operation, key, response_status, response_body, request_hash,
              created_at, expires_at)
          VALUES ($1, 'topup', 'k-exp', 200, '{}'::jsonb, 'stale', NOW() - interval '1 hour',
                  NOW() - interval '1 minute')",
    )
    .bind(user_id)
    .execute(&pool)
    .await
    .expect("insert expired row");

    // Expired key ⇒ treated as new: handler executes.
    let (status, _) = status_and_body(
        app.clone()
            .oneshot(req("k-exp", r#"{"c":1}"#))
            .await
            .unwrap(),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(
        counter.load(Ordering::SeqCst),
        1,
        "expired key must re-execute handler"
    );

    teardown(&pool, &schema).await;
}

// ━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━
// Concurrency: same key + same body executes effect exactly once
// ━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━

#[tokio::test]
async fn concurrent_same_key_executes_once() {
    let Some((pool, schema)) = fresh_idempotency_db().await else {
        return;
    };
    let counter = Arc::new(AtomicUsize::new(0));
    let store = SqlxIdempotencyStore::new(pool.clone());
    let app = app_with(
        store,
        Arc::clone(&counter),
        Uuid::parse_str(USER_A).unwrap(),
        "topup",
    );

    const N: usize = 20;
    let mut set = tokio::task::JoinSet::new();
    for _ in 0..N {
        let app = app.clone();
        set.spawn(async move {
            let resp = app
                .clone()
                .oneshot(req("k-conc", r#"{"d":1}"#))
                .await
                .unwrap();
            let status = resp.status();
            let bytes = axum::body::to_bytes(resp.into_body(), usize::MAX)
                .await
                .expect("body");
            (status, String::from_utf8_lossy(&bytes).to_string())
        });
    }

    let mut ok = 0;
    let mut bodies = Vec::new();
    while let Some(res) = set.join_next().await {
        let (status, body) = res.expect("task joined");
        if status == StatusCode::OK {
            ok += 1;
        }
        bodies.push(body);
    }

    // All responses successful and identical (cached or original).
    assert_eq!(ok, N, "all concurrent requests must succeed: {bodies:?}");
    assert!(
        bodies.iter().all(|b| json_eq(b, CACHED_BODY)),
        "bodies must be identical: {bodies:?}"
    );
    // Effect executed exactly once: no double charge.
    assert_eq!(
        counter.load(Ordering::SeqCst),
        1,
        "handler must execute exactly once under concurrency"
    );
    // Exactly one cached row.
    assert_eq!(count_keys(&pool, USER_A, "topup", "k-conc").await, 1);

    teardown(&pool, &schema).await;
}

// ━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━
// Security: trusted identity (fail closed), client headers ignored
// ━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━

#[tokio::test]
async fn missing_trusted_scope_is_rejected_with_401() {
    let Some((pool, schema)) = fresh_idempotency_db().await else {
        return;
    };
    let counter = Arc::new(AtomicUsize::new(0));
    let store = SqlxIdempotencyStore::new(pool.clone());
    let app = app_without_scope(store, counter);

    // No `IdempotencyScope` extension ⇒ fail closed, handler never executes.
    let (status, _) =
        status_and_body(app.clone().oneshot(req("k-1", r#"{"a":1}"#)).await.unwrap()).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);

    teardown(&pool, &schema).await;
}

#[tokio::test]
async fn forged_user_header_does_not_read_another_users_cache() {
    let Some((pool, schema)) = fresh_idempotency_db().await else {
        return;
    };
    let counter = Arc::new(AtomicUsize::new(0));
    let store = SqlxIdempotencyStore::new(pool.clone());
    let app = app_with(
        store,
        Arc::clone(&counter),
        Uuid::parse_str(USER_A).unwrap(),
        "topup",
    );

    // Pre-store a cached response for USER_B's scope+key (as if B had cached it).
    let user_b = Uuid::parse_str(USER_B).expect("valid uuid");
    sqlx::query(
        "INSERT INTO idempotency_keys
             (user_id, operation, key, response_status, response_body, request_hash,
              created_at, expires_at)
          VALUES ($1, 'topup', 'k-spoof', 200, $2::jsonb, 'stale', NOW(),
                  NOW() + interval '1 hour')",
    )
    .bind(user_b)
    .bind(B_CACHED_BODY)
    .execute(&pool)
    .await
    .expect("insert B's cache");

    // Client A (trusted scope = USER_A) forges x-idempotency-user: USER_B +
    // x-idempotency-operation: topup. Both must be ignored ⇒ A gets no hit for
    // B's cache; handler executes as USER_A.
    let (status, body) = status_and_body(
        app.clone()
            .oneshot(req_spoofed("k-spoof", r#"{"a":1}"#, USER_B, "topup"))
            .await
            .unwrap(),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::OK,
        "A must execute as USER_A, not replay B"
    );
    assert!(
        json_eq(&body, CACHED_BODY),
        "body must be A's handler body, not B's cache: {body}"
    );
    assert_eq!(
        counter.load(Ordering::SeqCst),
        1,
        "handler must execute once for A"
    );
    // B's cache row must be untouched; A's own row now exists.
    assert_eq!(
        count_keys(&pool, USER_B, "topup", "k-spoof").await,
        1,
        "B's cache row must not be overwritten"
    );
    assert_eq!(
        count_keys(&pool, USER_A, "topup", "k-spoof").await,
        1,
        "A's new cache row must exist"
    );

    teardown(&pool, &schema).await;
}

// ━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━
// Security: Idempotency-Key validation (rejected, never truncated)
// ━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━

#[tokio::test]
async fn invalid_idempotency_key_is_rejected_with_400() {
    let Some((pool, schema)) = fresh_idempotency_db().await else {
        return;
    };
    let counter = Arc::new(AtomicUsize::new(0));
    let store = SqlxIdempotencyStore::new(pool.clone());
    let app = app_with(
        store,
        Arc::clone(&counter),
        Uuid::parse_str(USER_A).unwrap(),
        "topup",
    );

    // Empty key ⇒ 400.
    let (status, _) =
        status_and_body(app.clone().oneshot(req("", r#"{"a":1}"#)).await.unwrap()).await;
    assert_eq!(
        status,
        StatusCode::BAD_REQUEST,
        "empty key must be rejected"
    );

    // Overlong key (> VARCHAR(255)) ⇒ 400.
    let overlong = "a".repeat(256);
    let (status, _) = status_and_body(
        app.clone()
            .oneshot(req(&overlong, r#"{"a":1}"#))
            .await
            .unwrap(),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::BAD_REQUEST,
        "overlong key must be rejected"
    );

    // Unsafe characters ⇒ 400.
    let (status, _) = status_and_body(
        app.clone()
            .oneshot(req("key;DROP TABLE", r#"{"a":1}"#))
            .await
            .unwrap(),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::BAD_REQUEST,
        "unsafe key must be rejected"
    );

    // Valid key ⇒ OK and handler executes.
    let (status, _) = status_and_body(
        app.clone()
            .oneshot(req("valid-key_123", r#"{"a":1}"#))
            .await
            .unwrap(),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "valid key must be accepted");
    assert_eq!(counter.load(Ordering::SeqCst), 1);

    teardown(&pool, &schema).await;
}

// ━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━
// Security: request body capped before to_bytes (413 when exceeded)
// ━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━

#[tokio::test]
async fn oversized_body_is_rejected_with_413() {
    let Some((pool, schema)) = fresh_idempotency_db().await else {
        return;
    };
    let counter = Arc::new(AtomicUsize::new(0));
    let store = SqlxIdempotencyStore::new(pool.clone());
    let app = app_with(
        store,
        Arc::clone(&counter),
        Uuid::parse_str(USER_A).unwrap(),
        "topup",
    );

    // Body larger than MAX_BODY_BYTES (1 MiB) ⇒ 413 before `to_bytes`.
    let big_body = "a".repeat(1_048_577);
    let (status, _) =
        status_and_body(app.clone().oneshot(req("k-big", &big_body)).await.unwrap()).await;
    assert_eq!(
        status,
        StatusCode::PAYLOAD_TOO_LARGE,
        "oversized body must be rejected"
    );
    assert_eq!(
        counter.load(Ordering::SeqCst),
        0,
        "handler must not execute for oversized body"
    );

    teardown(&pool, &schema).await;
}
