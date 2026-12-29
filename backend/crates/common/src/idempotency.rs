//! Transport-level idempotency middleware (Axum) + store abstraction.
//!
//! Implements [API.md §7] and [DATABASE.md §3.5]: scope is `(user_id, operation, key)`,
//! replay returns the cached response, same key + different body ⇒ `409 IDEMPOTENCY_KEY_REUSED`,
//! and an expired key is treated as a new request. The key is not consumed on handler
//! failure ([ERROR_STATES.md §3]).
//!
//! This module is transport-level: it knows HTTP bodies and status codes but no business
//! rules. Persistence is abstracted behind `IdempotencyStore`; each service implements it
//! against its own `idempotency_keys` table (wallet_db for top-up, job_db for confirm).
//! No cross-service types are introduced here (ADR 004).

use async_trait::async_trait;
use axum::{
    body::{to_bytes, Body},
    extract::{Request, State},
    http::{header, HeaderName, StatusCode},
    middleware::Next,
    response::Response,
};
use serde_json;
use sha2::{Digest, Sha256};
use std::sync::Arc;
use thiserror::Error;
use tokio;
use uuid::Uuid;

// ━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━
// Configuration
// ━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━

/// TTL for cached idempotency responses: 24 hours (API.md §7 recommendation).
const IDEMPOTENCY_TTL_SECONDS: i32 = 86_400;

/// `response_status` sentinel meaning "claimed but handler response not yet published".
/// Real HTTP statuses are 100..=599, so 0 safely marks an in-flight claim.
const STATUS_PROCESSING: i32 = 0;

/// How many times a follower request retries `reserve` while another request executes.
const MAX_RESERVE_RETRIES: u32 = 200;

// ━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━
// Headers & context
// ━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━

pub const IDEMPOTENCY_KEY_HEADER: HeaderName = HeaderName::from_static("idempotency-key");
pub const IDEMPOTENCY_USER_HEADER: HeaderName = HeaderName::from_static("x-idempotency-user");
pub const IDEMPOTENCY_OPERATION_HEADER: HeaderName =
    HeaderName::from_static("x-idempotency-operation");

/// Authentication/context supplied upstream (e.g. by an auth middleware that resolves
/// the JWT to a user_id, and the route to the operation). The idempotency middleware
/// reads this from request extensions and combines it with the `Idempotency-Key` header.
#[derive(Debug, Clone)]
pub struct IdempotencyContext {
    pub user_id: Uuid,
    pub operation: String,
}

/// Full idempotency scope: `(user_id, operation, key)` (DATABASE.md §3.5 / API.md §7).
#[derive(Debug, Clone)]
pub struct IdempotencyScope {
    pub user_id: Uuid,
    pub operation: String,
    pub key: String,
}

/// Axum middleware that extracts `user_id`/`operation` from the `x-idempotency-user` and
/// `x-idempotency-operation` headers and stores them in request extensions for the
/// idempotency middleware to consume. In production these are set by the auth layer.
pub async fn idempotency_context_middleware(
    mut request: Request,
    next: Next,
) -> Result<Response, StatusCode> {
    // Extract owned values from headers first so the immutable header borrows end
    // before we mutably borrow `request.extensions()`.
    let user_id = request
        .headers()
        .get(IDEMPOTENCY_USER_HEADER)
        .and_then(|v| v.to_str().ok())
        .and_then(|s| Uuid::parse_str(s).ok());
    let operation = request
        .headers()
        .get(IDEMPOTENCY_OPERATION_HEADER)
        .and_then(|v| v.to_str().ok())
        .map(|s| s.to_string());
    if let (Some(user_id), Some(operation)) = (user_id, operation) {
        request
            .extensions_mut()
            .insert(IdempotencyContext { user_id, operation });
    }
    Ok(next.run(request).await)
}

// ━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━
// Store abstraction
// ━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━

/// Outcome of `IdempotencyStore::reserve`.
#[derive(Debug, Clone)]
pub enum Outcome {
    /// A cached response exists for this scope+hash: replay it without re-executing.
    Replay(CachedEntry),
    /// This request claimed the key: it should execute the handler and then `publish`.
    Reserved,
    /// Same key, different body (and already resolved): `409 IDEMPOTENCY_KEY_REUSED`.
    Conflict,
    /// Another request is executing the same key+body right now: caller should retry.
    Processing,
}

/// Cached response returned for replay.
#[derive(Debug, Clone)]
pub struct CachedEntry {
    pub status: u16,
    pub body: Vec<u8>,
    pub request_hash: String,
}

#[async_trait]
pub trait IdempotencyStore: Send + Sync {
    /// Atomically claim or resolve the idempotency key.
    ///
    /// Concurrency safety: the first caller to `INSERT` the key (unique PK on
    /// `(user_id, operation, key)`) wins `Reserved` and executes the handler.
    /// Concurrent callers with the same body observe `Processing` (and retry until
    /// `Replay`) or `Conflict` (different body). No effect is executed twice.
    async fn reserve(
        &self,
        scope: &IdempotencyScope,
        request_hash: &str,
    ) -> Result<Outcome, StoreError>;

    /// Publish the successful handler response for a claimed key.
    async fn publish(
        &self,
        scope: &IdempotencyScope,
        status: u16,
        body: &[u8],
        request_hash: &str,
    ) -> Result<(), StoreError>;

    /// Remove a processing claim so the key is reusable (handler failure does not
    /// consume the key — ERROR_STATES.md §3).
    async fn delete_claim(&self, scope: &IdempotencyScope) -> Result<(), StoreError>;
}

#[derive(Debug, Error)]
pub enum StoreError {
    #[error("idempotency store error: {0}")]
    Store(String),
    #[error("database error: {0}")]
    Database(#[from] sqlx::Error),
}

// ━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━
// Axum middleware
// ━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━

/// Axum idempotency middleware.
///
/// Wrap routes that require idempotency (e.g. `jobs/{id}/confirm`, `wallet/top-up`).
/// An upstream layer must install `IdempotencyContext` in request extensions
/// (see `idempotency_context_middleware`).
///
/// Behaviour:
///  - no `Idempotency-Key` header or no context ⇒ request passes through untouched;
///  - cached hit with same body ⇒ replay cached status/body, handler not executed;
///  - cached hit with different body ⇒ `409`;
///  - no cache entry ⇒ execute handler; on success (200/202) cache and return;
///  - on failure ⇒ claim removed, key reusable, response returned as-is.
pub async fn idempotency_middleware(
    State(store): State<Arc<dyn IdempotencyStore>>,
    request: Request,
    next: Next,
) -> Result<Response, StatusCode> {
    let context = match request.extensions().get::<IdempotencyContext>().cloned() {
        Some(c) => c,
        None => return Ok(next.run(request).await),
    };
    let key = match request
        .headers()
        .get(IDEMPOTENCY_KEY_HEADER)
        .and_then(|v| v.to_str().ok())
        .filter(|k| !k.is_empty())
    {
        Some(k) => k.to_string(),
        None => return Ok(next.run(request).await),
    };
    let scope = IdempotencyScope {
        user_id: context.user_id,
        operation: context.operation,
        key,
    };

    // Buffer the request body and fingerprint it (SHA-256 hex) so reuse with a
    // different body is detectable as IDEMPOTENCY_KEY_REUSED.
    let (parts, body) = request.into_parts();
    let bytes = to_bytes(body, usize::MAX)
        .await
        .map_err(|_| StatusCode::BAD_REQUEST)?;
    let request_hash = sha256_hex(&bytes);
    let request = Request::from_parts(parts, Body::from(bytes));

    let mut retries = 0;
    loop {
        match store.reserve(&scope, &request_hash).await {
            Ok(Outcome::Replay(cached)) => return build_cached_response(&cached),
            Ok(Outcome::Reserved) => break,
            Ok(Outcome::Conflict) => return Ok(conflict_response()),
            Ok(Outcome::Processing) => {
                // Another request is executing the same key+body. Yield so the leader
                // can run its handler and publish, then retry until we can replay.
                retries += 1;
                if retries >= MAX_RESERVE_RETRIES {
                    return Err(StatusCode::CONFLICT);
                }
                tokio::task::yield_now().await;
                continue;
            }
            Err(e) => {
                tracing::error!(error = %e, "idempotency store failed");
                return Err(StatusCode::INTERNAL_SERVER_ERROR);
            }
        }
    }

    let response = next.run(request).await;
    let status = response.status();

    // Only cache successful, cacheable responses (minimal 200/202). Failures do not
    // consume the key: remove the claim so a retry is safe.
    if status == StatusCode::OK || status == StatusCode::ACCEPTED {
        let (resp_parts, resp_body) = response.into_parts();
        let resp_bytes = match to_bytes(resp_body, usize::MAX).await {
            Ok(b) => b.to_vec(),
            Err(e) => {
                tracing::error!(error = %e, "idempotency store failed");
                return Err(StatusCode::INTERNAL_SERVER_ERROR);
            }
        };
        let _ = store
            .publish(&scope, status.as_u16(), &resp_bytes, &request_hash)
            .await;
        Ok(Response::from_parts(resp_parts, Body::from(resp_bytes)))
    } else {
        let _ = store.delete_claim(&scope).await;
        Ok(response)
    }
}

/// Build an Axum response from a cached entry.
fn build_cached_response(cached: &CachedEntry) -> Result<Response, StatusCode> {
    let status =
        StatusCode::from_u16(cached.status).map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;
    let mut response = Response::new(Body::from(cached.body.clone()));
    *response.status_mut() = status;
    Ok(response)
}

/// `409 IDEMPOTENCY_KEY_REUSED` error response (API.md §7, ERROR_STATES.md §3).
fn conflict_response() -> Response {
    let body = r#"{"error":{"code":"IDEMPOTENCY_KEY_REUSED","message":"Idempotency key already used with a different request body"}}"#;
    Response::builder()
        .status(StatusCode::CONFLICT)
        .header(header::CONTENT_TYPE, "application/json")
        .body(Body::from(body))
        .expect("build conflict response")
}

/// Hex SHA-256 fingerprint of `bytes`. No `hex` crate dependency: hand-rolled encoder.
fn sha256_hex(bytes: &[u8]) -> String {
    let digest = Sha256::digest(bytes);
    let mut out = String::with_capacity(64);
    for b in digest {
        out.push_str(&format!("{b:02x}"));
    }
    out
}

// ━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━
// SQLx store implementation
// ━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━

/// SQLx-backed idempotency store backed by the `idempotency_keys` table
/// (DATABASE.md §3.5). A claimed-but-unpublished response is marked by
/// `response_status = 0` (sentinel; real HTTP statuses are 100..=599).
#[derive(Debug, Clone)]
pub struct SqlxIdempotencyStore {
    pool: sqlx::PgPool,
}

impl SqlxIdempotencyStore {
    pub fn new(pool: sqlx::PgPool) -> Self {
        Self { pool }
    }
}

#[async_trait]
impl IdempotencyStore for SqlxIdempotencyStore {
    async fn reserve(
        &self,
        scope: &IdempotencyScope,
        request_hash: &str,
    ) -> Result<Outcome, StoreError> {
        loop {
            let mut tx = self.pool.begin().await?;

            let existing: Option<(i32, serde_json::Value, String)> = sqlx::query_as(
                "SELECT response_status, response_body, request_hash
                 FROM idempotency_keys
                 WHERE user_id = $1 AND operation = $2 AND key = $3
                   AND expires_at > NOW()
                 FOR UPDATE",
            )
            .bind(scope.user_id)
            .bind(&scope.operation)
            .bind(&scope.key)
            .fetch_optional(&mut *tx)
            .await?;

            let outcome = match existing {
                Some((status, body, stored_hash)) => {
                    tx.commit().await?;
                    if status == STATUS_PROCESSING {
                        // Claimed but not yet published by another request.
                        if stored_hash == request_hash {
                            Outcome::Processing
                        } else {
                            Outcome::Conflict
                        }
                    } else if stored_hash == request_hash {
                        Outcome::Replay(CachedEntry {
                            status: status as u16,
                            body: serde_json::to_vec(&body)
                                .expect("serializing cached json response body"),
                            request_hash: stored_hash,
                        })
                    } else {
                        Outcome::Conflict
                    }
                }
                None => {
                    let res = sqlx::query(
                        "INSERT INTO idempotency_keys
                             (user_id, operation, key, response_status, response_body,
                              request_hash, created_at, expires_at)
                         VALUES ($1, $2, $3, $4, '{}'::jsonb, $5, NOW(),
                                 NOW() + ($6 * interval '1 second'))
                         ON CONFLICT (user_id, operation, key) DO NOTHING",
                    )
                    .bind(scope.user_id)
                    .bind(&scope.operation)
                    .bind(&scope.key)
                    .bind(STATUS_PROCESSING)
                    .bind(request_hash)
                    .bind(IDEMPOTENCY_TTL_SECONDS)
                    .execute(&mut *tx)
                    .await?;
                    if res.rows_affected() > 0 {
                        tx.commit().await?;
                        Outcome::Reserved
                    } else {
                        // PK conflict: an existing row for this scope blocks insert.
                        // Purge any expired row for this scope within the same transaction
                        // so the key can be reused as new (expired key ⇒ new request).
                        // A concurrent non-expired row survives this and decides on the
                        // next iteration (Replay / Conflict / Processing).
                        sqlx::query(
                            "DELETE FROM idempotency_keys
                             WHERE user_id = $1 AND operation = $2 AND key = $3
                               AND expires_at <= NOW()",
                        )
                        .bind(scope.user_id)
                        .bind(&scope.operation)
                        .bind(&scope.key)
                        .execute(&mut *tx)
                        .await?;
                        tx.commit().await?;
                        continue;
                    }
                }
            };
            return Ok(outcome);
        }
    }

    async fn publish(
        &self,
        scope: &IdempotencyScope,
        status: u16,
        body: &[u8],
        _request_hash: &str,
    ) -> Result<(), StoreError> {
        sqlx::query(
            "UPDATE idempotency_keys
             SET response_status = $1, response_body = CAST($2 AS jsonb)
             WHERE user_id = $3 AND operation = $4 AND key = $5
               AND response_status = $6",
        )
        .bind(status as i32)
        .bind(String::from_utf8_lossy(body).into_owned())
        .bind(scope.user_id)
        .bind(&scope.operation)
        .bind(&scope.key)
        .bind(STATUS_PROCESSING)
        .execute(&self.pool)
        .await?;
        Ok(())
    }

    async fn delete_claim(&self, scope: &IdempotencyScope) -> Result<(), StoreError> {
        sqlx::query(
            "DELETE FROM idempotency_keys
             WHERE user_id = $1 AND operation = $2 AND key = $3
               AND response_status = $4",
        )
        .bind(scope.user_id)
        .bind(&scope.operation)
        .bind(&scope.key)
        .bind(STATUS_PROCESSING)
        .execute(&self.pool)
        .await?;
        Ok(())
    }
}
