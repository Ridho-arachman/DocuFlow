//! Auth helpers for job service Axum handlers.
//! Verifies JWT access tokens (stateless, shared DOCUFLOW_JWT_SECRET — issuer is
//! identity) and sets the trusted `IdempotencyScope` extension required by the
//! idempotency middleware (T-023). No business rules here.

use axum::{
    extract::{Request, State},
    http::{header, StatusCode},
    middleware::Next,
    response::Response,
};
use hmac::{Hmac, Mac};
use sha2::Sha256;
use std::sync::Arc;
use tracing::warn;
use uuid::Uuid;

type HmacSha256 = Hmac<Sha256>;

/// Extracted authenticated user from a verified JWT.
#[derive(Debug, Clone)]
pub struct AuthUser {
    pub user_id: Uuid,
    pub role: String,
}

/// Trusted idempotency scope populated by the auth layer (server-side only).
/// The idempotency middleware FAILS CLOSED (401) when absent.
#[derive(Debug, Clone)]
pub struct IdempotencyScope {
    pub user_id: Uuid,
    pub operation: String,
}

pub const IDEMPOTENCY_SCOPE_OPERATION: &str = "confirm";

/// Config for JWT verification.
#[derive(Clone)]
pub struct JwtConfig {
    pub secret: Vec<u8>,
}

/// Auth middleware: extract JWT from Authorization header, verify it, and
/// insert `AuthUser` + `IdempotencyScope` into request extensions.
pub async fn auth_middleware(
    State(config): State<Arc<JwtConfig>>,
    mut request: Request,
    next: Next,
) -> Result<Response, StatusCode> {
    let token = request
        .headers()
        .get(header::AUTHORIZATION)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.strip_prefix("Bearer "));

    let Some(token) = token else {
        warn!(target: "auth", "no bearer token");
        return Err(StatusCode::UNAUTHORIZED);
    };

    let claims = match verify_jwt(&config.secret, token) {
        Ok(c) => c,
        Err(e) => {
            warn!(target: "auth", error = %e, "jwt verification failed");
            return Err(StatusCode::UNAUTHORIZED);
        }
    };

    request.extensions_mut().insert(claims.clone());
    // Trusted scope for the idempotency middleware (user + operation).
    request.extensions_mut().insert(IdempotencyScope {
        user_id: claims.user_id,
        operation: IDEMPOTENCY_SCOPE_OPERATION.to_string(),
    });

    Ok(next.run(request).await)
}

fn verify_jwt(secret: &[u8], token: &str) -> Result<AuthUser, StatusCode> {
    let parts: Vec<&str> = token.split('.').collect();
    if parts.len() != 3 {
        return Err(StatusCode::UNAUTHORIZED);
    }
    let signing_input = format!("{}.{}", parts[0], parts[1]);
    let mut mac = HmacSha256::new_from_slice(secret).expect("HMAC key any size");
    mac.update(signing_input.as_bytes());
    let digest = mac.finalize().into_bytes();
    let expected_sig = base64_url_encode(&digest);
    if expected_sig != parts[2] {
        return Err(StatusCode::UNAUTHORIZED);
    }
    let payload_bytes = base64_url_decode(parts[1]).map_err(|_| StatusCode::UNAUTHORIZED)?;
    let payload: serde_json::Value =
        serde_json::from_slice(&payload_bytes).map_err(|_| StatusCode::UNAUTHORIZED)?;
    let sub = payload["sub"].as_str().ok_or(StatusCode::UNAUTHORIZED)?;
    let user_id = Uuid::parse_str(sub).map_err(|_| StatusCode::UNAUTHORIZED)?;
    let exp = payload["exp"].as_i64().unwrap_or(0);
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0);
    if now >= exp {
        return Err(StatusCode::UNAUTHORIZED);
    }
    let role = payload["role"].as_str().unwrap_or("user").to_string();
    Ok(AuthUser { user_id, role })
}

fn base64_url_encode(input: &[u8]) -> String {
    use base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine};
    URL_SAFE_NO_PAD.encode(input)
}

fn base64_url_decode(input: &str) -> Result<Vec<u8>, base64::DecodeError> {
    use base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine};
    URL_SAFE_NO_PAD.decode(input)
}
