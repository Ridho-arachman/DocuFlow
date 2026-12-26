//! Auth helpers for Axum handlers.
//! Extracts JWT from Authorization header or HttpOnly cookie, verifies it,
//! and returns the authenticated user. Provides RBAC helpers.
//! No business rules here — translation only (CODE_STYLE.md §2).

use axum::{
    extract::State,
    http::{header, HeaderMap, StatusCode},
    response::Response,
};
use crate::application::ports::TokenIssuer;
use crate::domain::DomainError;
use crate::adapters::http::handlers::AppState;
use std::sync::Arc;
use tracing::{error, warn};
use uuid::Uuid;
use axum::body::Body;

/// Extracted user identity from a verified JWT.
#[derive(Debug, Clone)]
pub struct AuthUser {
    pub user_id: uuid::Uuid,
    pub email: String,
    pub role: String,
}

/// Authenticate a request: extract JWT from Authorization header or HttpOnly
/// cookie, verify it, look up user in DB. Returns AuthUser on success or
/// an HTTP error response on failure.
pub async fn authenticate(
    state: &AppState,
    headers: &HeaderMap,
) -> Result<AuthUser, Response> {
    let token = extract_token_from_headers(headers);

    let token = match token {
        Some(t) => t,
        None => {
            warn!(target: "auth", "no token in request");
            return Err(Response::builder()
                .status(StatusCode::UNAUTHORIZED)
                .body(Body::empty())
                .unwrap());
        }
    };

    let user_id = match state.issuer.verify_access_token(&token).await {
        Ok(uid) => uid,
        Err(e) => {
            warn!(target: "auth", error = %e, "jwt verification failed");
            return Err(Response::builder()
                .status(StatusCode::UNAUTHORIZED)
                .body(Body::empty())
                .unwrap());
        }
    };

    let user = match state.users.find_by_id(user_id).await {
        Ok(Some(u)) => u,
        Ok(None) => {
            warn!(target: "auth", user_id = %user_id, "user not found");
            return Err(Response::builder()
                .status(StatusCode::UNAUTHORIZED)
                .body(Body::empty())
                .unwrap());
        }
        Err(e) => {
            error!(target: "auth", error = %e, "db lookup failed");
            return Err(Response::builder()
                .status(StatusCode::INTERNAL_SERVER_ERROR)
                .body(Body::empty())
                .unwrap());
        }
    };

    Ok(AuthUser {
        user_id: user.id,
        email: user.email,
        role: user.role,
    })
}

/// Extract JWT token from Authorization header or Cookie header.
fn extract_token_from_headers(headers: &HeaderMap) -> Option<String> {
    // Try Authorization: Bearer <token> first
    if let Some(auth) = headers.get(header::AUTHORIZATION).and_then(|v| v.to_str().ok()) {
        if let Some(token) = auth.strip_prefix("Bearer ") {
            return Some(token.to_string());
        }
    }

    // Try Cookie: docuflow_refresh=<token>
    if let Some(cookie) = headers.get(header::COOKIE).and_then(|v| v.to_str().ok()) {
        for part in cookie.split(';') {
            let part = part.trim();
            if part.starts_with("docuflow_refresh=") {
                return part.splitn(2, '=').nth(1).map(|v| v.to_string());
            }
        }
    }

    None
}

/// Check that the authenticated user is an admin.
pub fn require_admin(user: &AuthUser) -> Result<(), Response> {
    if user.role == "admin" {
        Ok(())
    } else {
        Err(Response::builder()
            .status(StatusCode::FORBIDDEN)
            .body(Body::empty())
            .unwrap())
    }
}

/// Check that the authenticated user owns the resource (or is admin).
pub fn require_ownership(user: &AuthUser, resource_owner_id: uuid::Uuid) -> Result<(), Response> {
    if user.user_id == resource_owner_id || user.role == "admin" {
        Ok(())
    } else {
        Err(Response::builder()
            .status(StatusCode::FORBIDDEN)
            .body(Body::empty())
            .unwrap())
    }
}
