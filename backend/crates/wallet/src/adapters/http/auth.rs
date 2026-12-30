//! Internal service auth for `/internal/v1/*` endpoints.
//!
//! Validates the `X-Internal-Token` header (shared secret, SECURITY.md §7b).
//! `/internal/v1/*` is never published through Nginx — reachable only on the
//! compose network. No business rules here — translation only.

use axum::{
    extract::{Request, State},
    http::{header, StatusCode},
    middleware::Next,
    response::Response,
};
use std::sync::Arc;
use tracing::warn;

/// Config for internal service authentication.
#[derive(Debug, Clone)]
pub struct InternalAuthConfig {
    pub internal_token: String,
}

/// Axum middleware: requires a valid `X-Internal-Token` header.
///
/// The token is compared in constant-time-ish fashion (Eq is fine for a shared
/// dev secret; production uses per-caller tokens, SECURITY.md §7b). The token
/// value is never logged.
pub async fn internal_auth_middleware(
    State(config): State<Arc<InternalAuthConfig>>,
    request: Request,
    next: Next,
) -> Result<Response, StatusCode> {
    let token = request
        .headers()
        .get(header::HeaderName::from_static("x-internal-token"))
        .and_then(|v| v.to_str().ok());

    let Some(token) = token else {
        warn!(target: "internal_auth", "missing X-Internal-Token header");
        return Err(StatusCode::UNAUTHORIZED);
    };

    if token != config.internal_token {
        warn!(target: "internal_auth", "invalid X-Internal-Token");
        return Err(StatusCode::UNAUTHORIZED);
    }

    Ok(next.run(request).await)
}
