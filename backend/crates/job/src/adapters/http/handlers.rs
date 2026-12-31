//! HTTP handlers for job service endpoints (Axum).
//! Thin layer: parses request, calls use case, returns JSON.
//! No business rules here (CODE_STYLE.md §2).

use crate::adapters::http::auth::{auth_middleware, AuthUser, JwtConfig};
use crate::application::use_cases::{
    ConfirmJobInput, ConfirmJobUseCase, GetJobInput, GetJobUseCase, InitJobInput, InitJobUseCase,
    MarkJobFailedUseCase, MarkJobSucceededUseCase, UseCaseError,
};
use axum::{
    extract::{Path, State},
    http::{header, HeaderMap, StatusCode},
    middleware,
    response::{IntoResponse, Response},
    routing::{get, post},
    Json, Router,
};
use docuflow_common::idempotency::{idempotency_middleware, IdempotencyStore};
use serde::{Deserialize, Serialize};
use std::sync::Arc;
use uuid::Uuid;

// ━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━

// AuthUser extractor: reads `AuthUser` (placed into request extensions by
// auth_middleware) from the router state `AppState`.
use axum::extract::FromRequestParts;
use axum::http::request::Parts;

impl FromRequestParts<AppState> for AuthUser {
    type Rejection = StatusCode;

    async fn from_request_parts(
        parts: &mut Parts,
        _state: &AppState,
    ) -> Result<Self, Self::Rejection> {
        parts
            .extensions
            .get::<AuthUser>()
            .cloned()
            .ok_or(StatusCode::UNAUTHORIZED)
    }
}

// ━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━
// State
// ━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━

#[derive(Clone)]
pub struct AppState {
    pub init_job: Arc<dyn InitJobUseCase>,
    pub confirm_job: Arc<dyn ConfirmJobUseCase>,
    pub get_job: Arc<dyn GetJobUseCase>,
    pub mark_succeeded: Arc<dyn MarkJobSucceededUseCase>,
    pub mark_failed: Arc<dyn MarkJobFailedUseCase>,
    pub jwt: Arc<JwtConfig>,
    pub internal_token: String,
    pub idempotency_store: Arc<dyn IdempotencyStore>,
    pub max_upload_bytes: i64,
}

// ━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━
// Request / response DTOs
// ━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━

/// `POST /v1/{platform}/jobs/init` request (API.md §3.1).
#[derive(Deserialize)]
pub struct InitRequest {
    pub filename: String,
    pub mime_type: String,
    pub size_bytes: i64,
    pub operation: String,
}

/// `POST /v1/{platform}/jobs/init` response (API.md §3.1).
#[derive(Serialize)]
pub struct InitResponse {
    pub job_id: String,
    pub presigned_upload_url: String,
    pub expires_in_seconds: u64,
    pub status: String,
}

/// `POST /v1/{platform}/jobs/{job_id}/confirm` response (API.md §3.3).
#[derive(Serialize)]
pub struct ConfirmResponse {
    pub job_id: String,
    pub status: String,
    pub credits_charged: i64,
    pub balance: i64,
}

/// `GET /v1/{platform}/jobs/{job_id}` response.
#[derive(Serialize)]
pub struct JobResponse {
    pub job_id: String,
    pub user_id: String,
    pub operation_code: String,
    pub status: String,
    pub source_object_key: String,
    pub result_object_key: Option<String>,
    pub input_size_bytes: i64,
    pub credits_charged: i64,
    pub failure_code: Option<String>,
    pub created_at: String,
    pub updated_at: String,
    pub completed_at: Option<String>,
}

impl From<crate::application::use_cases::JobDto> for JobResponse {
    fn from(dto: crate::application::use_cases::JobDto) -> Self {
        Self {
            job_id: dto.job_id,
            user_id: dto.user_id,
            operation_code: dto.operation_code,
            status: dto.status,
            source_object_key: dto.source_object_key,
            result_object_key: dto.result_object_key,
            input_size_bytes: dto.input_size_bytes,
            credits_charged: dto.credits_charged,
            failure_code: dto.failure_code,
            created_at: dto.created_at,
            updated_at: dto.updated_at,
            completed_at: dto.completed_at,
        }
    }
}

// ━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━
// Error helpers
// ━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━

#[derive(Serialize)]
struct ErrorBody {
    code: String,
    message: String,
}

impl ErrorBody {
    fn new(code: impl Into<String>, message: impl Into<String>) -> Self {
        Self {
            code: code.into(),
            message: message.into(),
        }
    }
}

/// Require a valid `X-Internal-Token` header (internal service-to-service auth).
fn require_internal_token(headers: &HeaderMap, expected: &str) -> Result<(), StatusCode> {
    let token = headers
        .get(header::HeaderName::from_static("x-internal-token"))
        .and_then(|v| v.to_str().ok());
    match token {
        Some(t) if t == expected => Ok(()),
        _ => Err(StatusCode::UNAUTHORIZED),
    }
}

fn use_case_error_to_response(err: &UseCaseError) -> (StatusCode, ErrorBody) {
    match err {
        UseCaseError::JobNotFound => (
            StatusCode::NOT_FOUND,
            ErrorBody::new("JOB_NOT_FOUND", "job not found"),
        ),
        UseCaseError::UnsupportedOperation => (
            StatusCode::UNPROCESSABLE_ENTITY,
            ErrorBody::new("UNSUPPORTED_OPERATION", "operation code not supported"),
        ),
        UseCaseError::InsufficientBalance { have, need } => (
            StatusCode::PAYMENT_REQUIRED,
            ErrorBody::new(
                "INSUFFICIENT_BALANCE",
                format!("insufficient balance: have {have}, need {need}"),
            ),
        ),
        UseCaseError::InvalidTransition => (
            StatusCode::CONFLICT,
            ErrorBody::new("INVALID_STATE_TRANSITION", "invalid job state transition"),
        ),
        UseCaseError::FileNotFound => (
            StatusCode::CONFLICT,
            ErrorBody::new(
                "UPLOAD_VERIFICATION_FAILED",
                "object missing or corrupt at confirm-time check",
            ),
        ),
        UseCaseError::SizeExceeded { size, max } => (
            StatusCode::UNPROCESSABLE_ENTITY,
            ErrorBody::new("FILE_TOO_LARGE", format!("size {size} exceeds limit {max}")),
        ),
        UseCaseError::Storage(_) => (
            StatusCode::BAD_GATEWAY,
            ErrorBody::new("STORAGE_UNAVAILABLE", "storage unavailable"),
        ),
        UseCaseError::Wallet(_) => (
            StatusCode::BAD_GATEWAY,
            ErrorBody::new("SERVICE_UNAVAILABLE", "wallet service unavailable"),
        ),
        UseCaseError::Database(_) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            ErrorBody::new("INTERNAL_ERROR", "database error"),
        ),
    }
}

fn error_response(
    status: StatusCode,
    code: impl Into<String>,
    message: impl Into<String>,
) -> Response {
    let body = serde_json::to_string(&ErrorBody::new(code, message)).unwrap_or_default();
    (status, [(header::CONTENT_TYPE, "application/json")], body).into_response()
}

// ━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━
// Handlers
// ━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━

/// POST /v1/{platform}/jobs/init
pub async fn init(
    State(state): State<AppState>,
    auth: AuthUser,
    Json(payload): Json<InitRequest>,
) -> Result<Response, StatusCode> {
    let output = match state
        .init_job
        .execute(InitJobInput {
            user_id: auth.user_id,
            operation_code: payload.operation,
            filename: payload.filename,
            mime_type: payload.mime_type,
            size_bytes: payload.size_bytes,
            max_upload_bytes: state.max_upload_bytes,
        })
        .await
    {
        Ok(o) => o,
        Err(e) => {
            let (status, body) = use_case_error_to_response(&e);
            return Ok(error_response(status, body.code, body.message));
        }
    };
    Ok(Json(InitResponse {
        job_id: output.job_id,
        presigned_upload_url: output.presigned_upload_url,
        expires_in_seconds: output.expires_in_seconds,
        status: output.status,
    })
    .into_response())
}

/// POST /v1/{platform}/jobs/{job_id}/confirm
/// Wrapped by auth_middleware (sets IdempotencyScope) and idempotency_middleware.
pub async fn confirm(
    State(state): State<AppState>,
    auth: AuthUser,
    Path(job_id_str): Path<String>,
) -> Result<Response, StatusCode> {
    let job_id = Uuid::parse_str(&job_id_str).map_err(|_| StatusCode::BAD_REQUEST)?;
    let output = match state
        .confirm_job
        .execute(ConfirmJobInput {
            job_id,
            user_id: auth.user_id,
        })
        .await
    {
        Ok(o) => o,
        Err(e) => {
            let (status, body) = use_case_error_to_response(&e);
            return Ok(error_response(status, body.code, body.message));
        }
    };
    Ok(Json(ConfirmResponse {
        job_id: output.job_id,
        status: output.status,
        credits_charged: output.credits_charged,
        balance: output.balance,
    })
    .into_response())
}

/// GET /v1/{platform}/jobs/{job_id}
pub async fn get_job(
    State(state): State<AppState>,
    auth: AuthUser,
    Path(job_id_str): Path<String>,
) -> Result<Response, StatusCode> {
    let job_id = Uuid::parse_str(&job_id_str).map_err(|_| StatusCode::BAD_REQUEST)?;
    let dto = match state
        .get_job
        .execute(GetJobInput {
            job_id,
            user_id: auth.user_id,
        })
        .await
    {
        Ok(o) => o,
        Err(e) => {
            let (status, body) = use_case_error_to_response(&e);
            return Ok(error_response(status, body.code, body.message));
        }
    };
    Ok(Json(JobResponse::from(dto)).into_response())
}

/// POST /internal/v1/jobs/{job_id}/result — processing worker marks job succeeded.
pub async fn job_result(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(job_id_str): Path<String>,
    Json(payload): Json<serde_json::Value>,
) -> Result<Response, StatusCode> {
    require_internal_token(&headers, &state.internal_token)?;
    let job_id = Uuid::parse_str(&job_id_str).map_err(|_| StatusCode::BAD_REQUEST)?;
    let result_object_key = payload
        .get("result_object_key")
        .and_then(|v| v.as_str())
        .ok_or(StatusCode::BAD_REQUEST)?
        .to_string();
    let output = match state
        .mark_succeeded
        .execute(crate::application::use_cases::MarkJobSucceededInput {
            job_id,
            result_object_key,
        })
        .await
    {
        Ok(o) => o,
        Err(e) => {
            let (status, body) = use_case_error_to_response(&e);
            return Ok(error_response(status, body.code, body.message));
        }
    };
    Ok(Json(output).into_response())
}

/// POST /internal/v1/jobs/{job_id}/fail — processing worker marks job failed.
pub async fn job_fail(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(job_id_str): Path<String>,
    Json(payload): Json<serde_json::Value>,
) -> Result<Response, StatusCode> {
    require_internal_token(&headers, &state.internal_token)?;
    let job_id = Uuid::parse_str(&job_id_str).map_err(|_| StatusCode::BAD_REQUEST)?;
    let failure_code = payload
        .get("failure_code")
        .and_then(|v| v.as_str())
        .ok_or(StatusCode::BAD_REQUEST)?
        .to_string();
    let output = match state
        .mark_failed
        .execute(crate::application::use_cases::MarkJobFailedInput {
            job_id,
            failure_code,
        })
        .await
    {
        Ok(o) => o,
        Err(e) => {
            let (status, body) = use_case_error_to_response(&e);
            return Ok(error_response(status, body.code, body.message));
        }
    };
    Ok(Json(output).into_response())
}

// ━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━
// Router
// ━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━

// ━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━
// Router
// ━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━

/// Build the job service HTTP router.
///
/// `/v1/:platform/jobs/*` routes require a valid JWT (auth_middleware, which
/// also sets the trusted `IdempotencyScope`). `confirm` is additionally
/// wrapped by the idempotency middleware (T-023): replay returns the cached
/// response; same key + different body ⇒ `409 IDEMPOTENCY_KEY_REUSED`.
///
/// `/internal/v1/jobs/*` routes are internal service-to-service endpoints
/// protected by `X-Internal-Token` (checked in handlers).
pub fn router(state: AppState) -> Router {
    let idempotency_state = state.idempotency_store.clone();

    // Public job routes (require JWT auth).
    let public = Router::new()
        .route("/v1/:platform/jobs/init", post(init))
        .route("/v1/:platform/jobs/:job_id/confirm", post(confirm))
        .route_layer(middleware::from_fn_with_state(
            idempotency_state,
            idempotency_middleware,
        ))
        .route("/v1/:platform/jobs/:job_id", get(get_job))
        .layer(middleware::from_fn_with_state(
            Arc::clone(&state.jwt),
            auth_middleware,
        ))
        .with_state(state.clone());

    // Internal service-to-service routes (protected by X-Internal-Token in handlers).
    let internal = Router::new()
        .route("/internal/v1/jobs/:job_id/result", post(job_result))
        .route("/internal/v1/jobs/:job_id/fail", post(job_fail))
        .with_state(state.clone());

    Router::new()
        .merge(public)
        .merge(internal)
        .with_state(state)
}
