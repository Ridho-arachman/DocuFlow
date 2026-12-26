//! HTTP handlers for identity endpoints (Axum).
//! Thin layer: parses request, calls use case, sets cookies, returns JSON.
//! No business rules here (CODE_STYLE.md §2).

use crate::application::use_cases::{
    LoginInput, LogoutInput, RefreshInput, RegisterInput,
    RegisterUserUseCase, RefreshTokensUseCase, LoginUserUseCase, LogoutUseCase,
};
use crate::application::ports::TokenIssuer;
use crate::domain::DomainError;
use crate::adapters::http::auth::{authenticate, AuthUser};
use axum::{
    extract::{State, Json},
    http::{header, HeaderMap, StatusCode},
    response::{IntoResponse, Response},
    routing::post,
    Router,
};
use serde::{Deserialize, Serialize};
use std::sync::Arc;
use tracing::{error, instrument};
use axum::body::Body;

// ━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━
// State
// ━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━

#[derive(Clone)]
pub struct AppState {
    pub register: Arc<dyn RegisterUserUseCase + Send + Sync>,
    pub login: Arc<dyn LoginUserUseCase + Send + Sync>,
    pub refresh: Arc<dyn RefreshTokensUseCase + Send + Sync>,
    pub logout: Arc<dyn LogoutUseCase + Send + Sync>,
    pub users: Arc<dyn crate::application::ports::UserRepository + Send + Sync>,
    pub issuer: Arc<dyn TokenIssuer + Send + Sync>,
}

// ━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━
// Request / response DTOs
// ━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━

#[derive(Deserialize)]
pub struct RegisterRequest {
    pub email: String,
    pub password: String,
    pub platform: String,
}

#[derive(Deserialize)]
pub struct LoginRequest {
    pub email: String,
    pub password: String,
    pub platform: String,
}

#[derive(Deserialize)]
pub struct RefreshRequest {
    pub platform: String,
}

#[derive(Serialize)]
pub struct AuthResponse {
    pub user_id: String,
    pub access_token: String,
}

// AuthResponse is returned as JSON; implement IntoResponse manually
impl IntoResponse for AuthResponse {
    fn into_response(self) -> Response {
        let json = serde_json::to_string(&self).unwrap_or_default();
        (
            StatusCode::OK,
            [(header::CONTENT_TYPE, "application/json")],
            json,
        )
            .into_response()
    }
}

// ━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━
// Cookie helpers
// ━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━

const REFRESH_COOKIE_NAME: &str = "docuflow_refresh";

fn refresh_cookie(value: &str, secure: bool) -> String {
    let mut cookie = format!(
        "{}={}; HttpOnly; Path=/; SameSite=Lax",
        REFRESH_COOKIE_NAME, value
    );
    if secure {
        cookie.push_str("; Secure");
    }
    cookie
}

fn map_error(e: DomainError) -> Response {
    let (status, body) = match e {
        DomainError::UserAlreadyExists(_) => (StatusCode::CONFLICT, "user already exists"),
        DomainError::InvalidCredentials => (StatusCode::UNAUTHORIZED, "invalid credentials"),
        DomainError::UserNotFound => (StatusCode::NOT_FOUND, "user not found"),
        DomainError::RefreshTokenNotFound
        | DomainError::RefreshTokenRevoked
        | DomainError::RefreshTokenExpired
        | DomainError::RefreshTokenReuseDetected => {
            (StatusCode::UNAUTHORIZED, "refresh token invalid")
        }
    };
    Response::builder()
        .status(status)
        .body(body.into())
        .unwrap()
}

// ━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━
// Handlers
// ━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━

#[instrument(skip(state, body), fields(http.route = "/v1/auth/register"))]
pub async fn register(
    State(state): State<AppState>,
    Json(body): Json<RegisterRequest>,
) -> impl IntoResponse {
    let input = RegisterInput {
        email: body.email,
        password: body.password,
        platform: body.platform,
    };

    match state.register.execute(input).await {
        Ok(out) => {
            let mut resp = AuthResponse {
                user_id: out.user_id.to_string(),
                access_token: out.access_token,
            }
            .into_response();
            resp.headers_mut().insert(
                header::SET_COOKIE,
                refresh_cookie(&out.refresh_token, false).parse().unwrap(),
            );
            resp
        }
        Err(e) => map_error(e),
    }
}

#[instrument(skip(state, body), fields(http.route = "/v1/auth/login"))]
pub async fn login(
    State(state): State<AppState>,
    Json(body): Json<LoginRequest>,
) -> impl IntoResponse {
    let input = LoginInput {
        email: body.email,
        password: body.password,
        platform: body.platform,
    };

    match state.login.execute(input).await {
        Ok(out) => {
            let mut resp = AuthResponse {
                user_id: out.user_id.to_string(),
                access_token: out.access_token,
            }
            .into_response();
            resp.headers_mut().insert(
                header::SET_COOKIE,
                refresh_cookie(&out.refresh_token, false).parse().unwrap(),
            );
            resp
        }
        Err(e) => map_error(e),
    }
}

#[instrument(skip(state, body), fields(http.route = "/v1/auth/refresh"))]
pub async fn refresh(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(body): Json<RefreshRequest>,
) -> impl IntoResponse {
    // Authenticate via JWT
    match authenticate(&state, &headers).await {
        Ok(_auth_user) => {
            let input = RefreshInput {
                refresh_token: extract_refresh_token(&headers),
                platform: body.platform,
            };

            match state.refresh.execute(input).await {
                Ok(out) => {
                    let mut resp = AuthResponse {
                        user_id: String::new(),
                        access_token: out.access_token,
                    }
                    .into_response();
                    resp.headers_mut().insert(
                        header::SET_COOKIE,
                        refresh_cookie(&out.refresh_token, false).parse().unwrap(),
                    );
                    resp
                }
                Err(e) => map_error(e),
            }
        }
        Err(resp) => resp,
    }
}

#[instrument(skip(state), fields(http.route = "/v1/auth/logout"))]
pub async fn logout(
    State(state): State<AppState>,
    headers: HeaderMap,
) -> impl IntoResponse {
    // Authenticate via JWT
    match authenticate(&state, &headers).await {
        Ok(_auth_user) => {
            let refresh_token = extract_refresh_token(&headers);

            let input = LogoutInput { refresh_token };

            match state.logout.execute(input).await {
                Ok(_) => {
                    let mut resp = Response::builder()
                        .status(StatusCode::NO_CONTENT)
                        .body(Body::empty())
                        .unwrap();
                    resp.headers_mut().insert(
                        header::SET_COOKIE,
                        format!("{}; HttpOnly; Path=/; Max-Age=0", REFRESH_COOKIE_NAME)
                            .parse()
                            .unwrap(),
                    );
                    resp
                }
                Err(e) => map_error(e),
            }
        }
        Err(resp) => resp,
    }
}

/// Extract refresh token from Cookie header.
fn extract_refresh_token(headers: &HeaderMap) -> String {
    let cookie_header = headers
        .get(header::COOKIE)
        .and_then(|v| v.to_str().ok())
        .unwrap_or("");
    cookie_header
        .split(';')
        .find_map(|part| {
            let part = part.trim();
            let prefix = format!("{}=", REFRESH_COOKIE_NAME);
            if part.starts_with(prefix.as_str()) {
                part.splitn(2, '=').nth(1).map(|v| v.to_string())
            } else {
                None
            }
        })
        .unwrap_or_default()
}

pub fn routes() -> Router<AppState> {
    Router::new()
        .route("/v1/auth/register", post(register))
        .route("/v1/auth/login", post(login))
        .route("/v1/auth/refresh", post(refresh))
        .route("/v1/auth/logout", post(logout))
}
