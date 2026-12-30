//! Internal HTTP handlers for wallet service (`/internal/v1/*`).
//! Called by job service for debit/refund/reconciliation/tariffs.
//! Thin layer: parses request, calls use case / repository, returns JSON.
//! No business rules here (CODE_STYLE.md §2).

use crate::application::ports::{LedgerRepository, TariffRepository, WalletRepository};
use crate::application::use_cases::{DebitUseCase, RefundUseCase};
use crate::domain::{DomainError, TransactionType};
use axum::{
    extract::{Path, State},
    http::{header, HeaderMap, StatusCode},
    response::{IntoResponse, Response},
    Json,
};
use serde::{Deserialize, Serialize};
use std::sync::Arc;
use tracing::warn;
use uuid::Uuid;

// ━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━
// State
// ━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━

#[derive(Clone)]
pub struct AppState {
    pub debit: Arc<dyn DebitUseCase + Send + Sync>,
    pub refund: Arc<dyn RefundUseCase + Send + Sync>,
    pub wallets: Arc<dyn WalletRepository + Send + Sync>,
    pub ledger: Arc<dyn LedgerRepository + Send + Sync>,
    pub tariffs: Arc<dyn TariffRepository + Send + Sync>,
    pub internal_token: String,
}

// ━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━
// Request / response DTOs
// ━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━

/// `POST /internal/v1/debit` — job service debits a job's cost (idempotent by job_id).
#[derive(Deserialize)]
pub struct DebitRequest {
    pub user_id: Uuid,
    pub job_id: String,
    pub amount: i64,
    pub operation_code: String,
}

#[derive(Serialize)]
pub struct DebitResponse {
    pub debited: bool,
    pub balance: i64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
}

/// `POST /internal/v1/refund` — job service refunds a failed job (idempotent by job_id).
#[derive(Deserialize)]
pub struct RefundRequest {
    pub user_id: Uuid,
    pub job_id: String,
    pub amount: i64,
}

#[derive(Serialize)]
pub struct RefundResponse {
    pub refunded: bool,
    pub balance: i64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
}

/// `GET /internal/v1/debits/{job_id}` — reconciliation: was this job debited?
#[derive(Serialize)]
pub struct DebitStatusResponse {
    pub debited: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub balance: Option<i64>,
}

/// `GET /internal/v1/tariffs` — current credit tariffs.
#[derive(Serialize)]
pub struct TariffItem {
    pub operation_code: String,
    pub cost: i64,
    pub platforms: Vec<String>,
    pub active: bool,
}

#[derive(Serialize)]
pub struct TariffsResponse {
    pub tariffs: Vec<TariffItem>,
}

/// `GET /internal/v1/wallets/{user_id}/balance` — credit sufficiency check.
#[derive(Serialize)]
pub struct WalletBalanceResponse {
    pub user_id: String,
    pub balance: i64,
}

// ━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━
// Auth & error helpers
// ━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━

/// Require a valid `X-Internal-Token` header (SECURITY.md §7b).
/// The token value is never logged.
fn require_internal_token(headers: &HeaderMap, expected: &str) -> Result<(), StatusCode> {
    let token = headers
        .get(header::HeaderName::from_static("x-internal-token"))
        .and_then(|v| v.to_str().ok());
    match token {
        Some(t) if t == expected => Ok(()),
        _ => {
            warn!(target: "internal_auth", "invalid or missing X-Internal-Token");
            Err(StatusCode::UNAUTHORIZED)
        }
    }
}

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

/// Map a domain error to an HTTP error response.
fn domain_error_to_response(err: &DomainError) -> (StatusCode, ErrorBody) {
    match err {
        DomainError::WalletNotFound(_) => (
            StatusCode::NOT_FOUND,
            ErrorBody::new("WALLET_NOT_FOUND", "wallet not found for user"),
        ),
        DomainError::WalletAlreadyExists(_) => (
            StatusCode::CONFLICT,
            ErrorBody::new("WALLET_ALREADY_EXISTS", "wallet already exists for user"),
        ),
        DomainError::InsufficientBalance { balance, required } => (
            StatusCode::PAYMENT_REQUIRED,
            ErrorBody::new(
                "INSUFFICIENT_BALANCE",
                format!("insufficient balance: have {balance}, need {required}"),
            ),
        ),
        DomainError::InvalidAmount(_) => (
            StatusCode::BAD_REQUEST,
            ErrorBody::new("INVALID_AMOUNT", "invalid amount"),
        ),
        DomainError::LedgerEntryExists(_, _) => (
            StatusCode::OK,
            ErrorBody::new("LEDGER_ENTRY_EXISTS", "ledger entry already exists"),
        ),
        DomainError::Database(_) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            ErrorBody::new("INTERNAL_ERROR", "database error"),
        ),
        DomainError::IdempotencyKeyConflict(_) => (
            StatusCode::CONFLICT,
            ErrorBody::new("IDEMPOTENCY_KEY_REUSED", "idempotency key already used"),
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

/// POST /internal/v1/debit
pub async fn debit(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(payload): Json<DebitRequest>,
) -> Result<Response, StatusCode> {
    require_internal_token(&headers, &state.internal_token)?;

    let input = crate::application::use_cases::DebitInput {
        user_id: payload.user_id,
        amount: payload.amount,
        job_id: payload.job_id.clone(),
    };

    match state.debit.execute(input).await {
        Ok(output) => Ok(Json(DebitResponse {
            debited: true,
            balance: output.wallet.balance,
            reason: None,
        })
        .into_response()),
        Err(err) => match err {
            DomainError::LedgerEntryExists(_, _) => {
                // Idempotent replay: this job_id was already debited.
                let balance = get_wallet_balance(&state.wallets, payload.user_id).await?;
                Ok(Json(DebitResponse {
                    debited: true,
                    balance,
                    reason: Some("already_debited".to_string()),
                })
                .into_response())
            }
            DomainError::InsufficientBalance { .. } => {
                let balance = get_wallet_balance(&state.wallets, payload.user_id).await?;
                Ok(error_response(
                    StatusCode::PAYMENT_REQUIRED,
                    "INSUFFICIENT_BALANCE",
                    format!(
                        "insufficient balance for job {} (needs {}, have {})",
                        payload.job_id, payload.amount, balance
                    ),
                )
                .into_response())
            }
            other => {
                let (status, body) = domain_error_to_response(&other);
                Ok(error_response(status, body.code, body.message).into_response())
            }
        },
    }
}

/// POST /internal/v1/refund
pub async fn refund(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(payload): Json<RefundRequest>,
) -> Result<Response, StatusCode> {
    require_internal_token(&headers, &state.internal_token)?;

    let input = crate::application::use_cases::RefundInput {
        user_id: payload.user_id,
        amount: payload.amount,
        job_id: payload.job_id.clone(),
    };

    match state.refund.execute(input).await {
        Ok(output) => Ok(Json(RefundResponse {
            refunded: true,
            balance: output.wallet.balance,
            reason: None,
        })
        .into_response()),
        Err(err) => match err {
            DomainError::LedgerEntryExists(_, _) => {
                // Idempotent replay: this job_id was already refunded.
                let balance = get_wallet_balance(&state.wallets, payload.user_id).await?;
                Ok(Json(RefundResponse {
                    refunded: true,
                    balance,
                    reason: Some("already_refunded".to_string()),
                })
                .into_response())
            }
            other => {
                let (status, body) = domain_error_to_response(&other);
                Ok(error_response(status, body.code, body.message).into_response())
            }
        },
    }
}

/// GET /internal/v1/debits/{job_id}
pub async fn debit_status(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(job_id): Path<String>,
) -> Result<Response, StatusCode> {
    require_internal_token(&headers, &state.internal_token)?;

    let entry = state
        .ledger
        .find_by_reference(&job_id, TransactionType::Debit)
        .await
        .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;
    let debited = entry.is_some();
    let balance = match &entry {
        Some(e) => state
            .wallets
            .find_by_user_id(e.user_id)
            .await
            .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?
            .map(|w| w.balance),
        None => None,
    };
    Ok(Json(DebitStatusResponse { debited, balance }).into_response())
}

/// GET /internal/v1/tariffs
pub async fn tariffs(
    State(state): State<AppState>,
    headers: HeaderMap,
) -> Result<Response, StatusCode> {
    require_internal_token(&headers, &state.internal_token)?;

    let list = state
        .tariffs
        .list_active()
        .await
        .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;
    let items = list
        .into_iter()
        .map(|t| TariffItem {
            operation_code: t.operation_code,
            cost: t.cost,
            platforms: t.platforms,
            active: t.active,
        })
        .collect();
    Ok(Json(TariffsResponse { tariffs: items }).into_response())
}

// ━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━
// Helpers
// ━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━

async fn get_wallet_balance(
    wallets: &Arc<dyn WalletRepository + Send + Sync>,
    user_id: Uuid,
) -> Result<i64, StatusCode> {
    Ok(wallets
        .find_by_user_id(user_id)
        .await
        .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?
        .map(|w| w.balance)
        .unwrap_or(0))
}

impl IntoResponse for DebitResponse {
    fn into_response(self) -> Response {
        Json(self).into_response()
    }
}

impl IntoResponse for RefundResponse {
    fn into_response(self) -> Response {
        Json(self).into_response()
    }
}

impl IntoResponse for DebitStatusResponse {
    fn into_response(self) -> Response {
        Json(self).into_response()
    }
}

impl IntoResponse for TariffsResponse {
    fn into_response(self) -> Response {
        Json(self).into_response()
    }
}

/// GET /internal/v1/wallets/{user_id}/balance
pub async fn wallet_balance(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(user_id_str): Path<String>,
) -> Result<Response, StatusCode> {
    require_internal_token(&headers, &state.internal_token)?;

    let user_id = Uuid::parse_str(&user_id_str).map_err(|_| StatusCode::BAD_REQUEST)?;
    let wallet = state
        .wallets
        .find_by_user_id(user_id)
        .await
        .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;
    let balance = wallet.map(|w| w.balance).unwrap_or(0);
    Ok(Json(WalletBalanceResponse {
        user_id: user_id.to_string(),
        balance,
    })
    .into_response())
}
