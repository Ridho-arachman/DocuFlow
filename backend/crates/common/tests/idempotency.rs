//! Integration tests for the idempotency middleware (T-023).
//!
//! Real PostgreSQL 16 via `DOCUFLOW_TEST_DATABASE_URL`; skipped when unset so
//! unit-only runs stay green (TESTING.md §3). CI provides the database so these
//! MUST run there, not skip.
//!
//! Behaviour under test (API.md §7, ERROR_STATES.md §3, DATABASE.md §3.5):
//!  - replay returns the cached response (handler not re-executed);
//!  - same key + different body ⇒ 409 IDEMPOTENCY_KEY_REUSED;
//!  - scope is (user_id, operation, key);
//!  - expired key ⇒ treated as a new request;
//!  - concurrent same-key requests execute the effect exactly once.

use axum::{
    body::Body,
    extract::{Request, State},
    http::{Request as HttpRequest, StatusCode},
    middleware::{from_fn, from_fn_with_state, Next},
    response::Response,
    routing::post,
    Router,
};
use docuflow_common::idempotency::{
    idempotency_context_middleware, idempotency_middleware, IdempotencyStore, SqlxIdempotencyStore,
};
use serde_json::{from_str as json_from_str, Value};
use sqlx::postgres::PgPoolOptions;
use sqlx::{Connection, Executor, PgConnection, PgPool, Row};
use std::str::FromStr;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;
use tower::util::ServiceExt;
use uuid::Uuid;

const MIGRATIONS_DIR: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/../../migrations/wallet");

/// Valid UUIDs used as `x-idempotency-user` (the middleware parses them as `Uuid`).
const USER_A: &str = "11111111-1111-1111-1111-111111111111";
const USER_B: &str = "22222222-2222-2222-2222-222222222222";

const CACHED_BODY: &str = r#"{"ok":true,"credits_charged":1}"#;

/// Compare two JSON strings by value (ignores key ordering introduced by the
/// JSONB round-trip).
fn json_eq(a: &str, b: &str) -> bool {
    json_from_str::<Value>(a).ok() == json_from_str::<Value>(b).ok()
}

/// Router state shared by the handler and the idempotency middleware.
#[derive(Clone)]
struct AppState {
    store: Arc<dyn IdempotencyStore>,
    counter: Arc<AtomicUsize>,
}

/// Test handler: counts executions and returns a fixed cacheable response.
async fn echo_handler(State(state): State<AppState>) -> (StatusCode, String) {
    state.counter.fetch_add(1, Ordering::SeqCst);
    (
        StatusCode::OK,
        r#"{"ok":true,"credits_charged":1}"#.to_string(),
    )
}

fn app_with(store: SqlxIdempotencyStore, counter: Arc<AtomicUsize>) -> Router {
    let state = AppState {
        store: Arc::new(store) as Arc<dyn IdempotencyStore>,
        counter,
    };
    Router::new()
        .route("/", post(echo_handler))
        .with_state(state.clone())
        .layer(from_fn_with_state(state, idempotency_mw))
        .layer(from_fn(idempotency_context_middleware))
}

/// Exposes the store from `AppState` to the transport-level `idempotency_middleware`.
async fn idempotency_mw(
    State(state): State<AppState>,
    request: Request,
    next: Next,
) -> Result<Response, StatusCode> {
    idempotency_middleware(State(state.store), request, next).await
}

/// Build a request carrying idempotency context (user, operation) and key/body.
fn req(user: &str, operation: &str, key: &str, body: &str) -> HttpRequest<Body> {
    HttpRequest::post("/")
        .header("x-idempotency-user", user)
        .header("x-idempotency-operation", operation)
        .header("idempotency-key", key)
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
        for stmt in sql.split(';') {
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

// ━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━
// Replay
// ━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━

#[tokio::test]
async fn replay_returns_cached_response_without_re_execution() {
    let Some((pool, schema)) = fresh_idempotency_db().await else {
        return;
    };
    let counter = Arc::new(AtomicUsize::new(0));
    let store = SqlxIdempotencyStore::new(pool.clone());
    let app = app_with(store, Arc::clone(&counter));

    let (status, body) = status_and_body(
        app.clone()
            .oneshot(req(USER_A, "topup", "k-1", r#"{"a":1}"#))
            .await
            .unwrap(),
    )
    .await;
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
    let (status, body) = status_and_body(
        app.clone()
            .oneshot(req(USER_A, "topup", "k-1", r#"{"a":1}"#))
            .await
            .unwrap(),
    )
    .await;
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

// ━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━
// Same key, different body => 409
// ━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━

#[tokio::test]
async fn same_key_different_body_returns_409() {
    let Some((pool, schema)) = fresh_idempotency_db().await else {
        return;
    };
    let counter = Arc::new(AtomicUsize::new(0));
    let store = SqlxIdempotencyStore::new(pool.clone());
    let app = app_with(store, Arc::clone(&counter));

    let (status, _) = status_and_body(
        app.clone()
            .oneshot(req(USER_A, "topup", "k-2", r#"{"a":1}"#))
            .await
            .unwrap(),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(counter.load(Ordering::SeqCst), 1);

    // Same key, different body ⇒ 409 IDEMPOTENCY_KEY_REUSED, handler not re-executed.
    let (status, body) = status_and_body(
        app.clone()
            .oneshot(req(USER_A, "topup", "k-2", r#"{"a":2}"#))
            .await
            .unwrap(),
    )
    .await;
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

// ━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━
// Scope: user and operation are independent
// ━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━

#[tokio::test]
async fn scope_user_and_operation_are_independent() {
    let Some((pool, schema)) = fresh_idempotency_db().await else {
        return;
    };
    let counter = Arc::new(AtomicUsize::new(0));
    let store = SqlxIdempotencyStore::new(pool.clone());
    let app = app_with(store, Arc::clone(&counter));

    // Same key, different user ⇒ independent.
    let (s1, _) = status_and_body(
        app.clone()
            .oneshot(req(USER_A, "topup", "k-shared", r#"{"b":1}"#))
            .await
            .unwrap(),
    )
    .await;
    let (s2, _) = status_and_body(
        app.clone()
            .oneshot(req(USER_B, "topup", "k-shared", r#"{"b":1}"#))
            .await
            .unwrap(),
    )
    .await;
    assert_eq!(s1, StatusCode::OK);
    assert_eq!(s2, StatusCode::OK);
    assert_eq!(counter.load(Ordering::SeqCst), 2);

    // Same key, same user, different operation ⇒ independent.
    let (s3, _) = status_and_body(
        app.clone()
            .oneshot(req(USER_A, "refund", "k-shared", r#"{"b":1}"#))
            .await
            .unwrap(),
    )
    .await;
    assert_eq!(s3, StatusCode::OK);
    assert_eq!(counter.load(Ordering::SeqCst), 3);

    // Replay of the first scope ⇒ no re-execution.
    let (s4, _) = status_and_body(
        app.clone()
            .oneshot(req(USER_A, "topup", "k-shared", r#"{"b":1}"#))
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

    teardown(&pool, &schema).await;
}

// ━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━
// Expired key => treated as new
// ━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━

#[tokio::test]
async fn expired_key_treated_as_new_request() {
    let Some((pool, schema)) = fresh_idempotency_db().await else {
        return;
    };
    let counter = Arc::new(AtomicUsize::new(0));
    let store = SqlxIdempotencyStore::new(pool.clone());
    let app = app_with(store, Arc::clone(&counter));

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
            .oneshot(req(USER_A, "topup", "k-exp", r#"{"c":1}"#))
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

// ━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━
// Concurrency: same key + same body executes effect exactly once
// ━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━

#[tokio::test]
async fn concurrent_same_key_executes_once() {
    let Some((pool, schema)) = fresh_idempotency_db().await else {
        return;
    };
    let counter = Arc::new(AtomicUsize::new(0));
    let store = SqlxIdempotencyStore::new(pool.clone());
    let app = app_with(store, Arc::clone(&counter));

    const N: usize = 20;
    let mut set = tokio::task::JoinSet::new();
    for _ in 0..N {
        let app = app.clone();
        set.spawn(async move {
            let resp = app
                .oneshot(req(USER_A, "topup", "k-conc", r#"{"d":1}"#))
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
