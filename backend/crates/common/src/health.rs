//! Liveness/readiness probes shared by all HTTP services.
//! Compose healthchecks and Nginx depend on `/healthz` (docker-compose.yml).
//! `/healthz` = liveness (process alive). `/readyz` = readiness (DB + AMQP up).

use axum::{routing::get, Router};
use sqlx::PgPool;
use std::time::Duration;

/// Health router: `/healthz` (liveness) + `/readyz` (readiness).
/// `db_pool` and `amqp_url` are `Option` — services that don't use a dep pass
/// `None` and that check is skipped.
pub fn router(
    db_pool: Option<PgPool>,
    amqp_url: Option<String>,
) -> Router {
    Router::new()
        .route("/healthz", get(healthz))
        .route(
            "/readyz",
            get(move || readyz(db_pool.clone(), amqp_url.clone())),
        )
}

/// Liveness: always returns ok if the process is running.
pub async fn healthz() -> &'static str {
    "ok"
}

/// Readiness: checks DB + RabbitMQ. Returns 200 only when all required deps
/// are up. Skips checks for deps the service doesn't use (None).
pub async fn readyz(
    db_pool: Option<PgPool>,
    amqp_url: Option<String>,
) -> Result<&'static str, axum::http::StatusCode> {
    if let Some(pool) = db_pool {
        if sqlx::query("SELECT 1")
            .fetch_one(&pool)
            .await
            .is_err()
        {
            return Err(axum::http::StatusCode::SERVICE_UNAVAILABLE);
        }
    }
    if let Some(url) = amqp_url {
        let host_port = url
            .strip_prefix("amqp://")
            .and_then(|s| s.split('@').nth(1))
            .and_then(|s| s.split('/').next())
            .unwrap_or("localhost:5672");
        if tokio::net::TcpStream::connect(host_port).await.is_err() {
            return Err(axum::http::StatusCode::SERVICE_UNAVAILABLE);
        }
    }
    Ok("ok")
}
