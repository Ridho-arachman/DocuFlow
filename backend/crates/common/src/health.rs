//! Liveness/readiness probes shared by all HTTP services.
//! Compose healthchecks and Nginx depend on `/healthz` (docker-compose.yml).

use axum::{routing::get, Router};

// shortcut: readyz is static until DB/AMQP adapters exist (T-012/T-015);
// upgrade it to probe real dependencies then.
pub fn router() -> Router {
    Router::new()
        .route("/healthz", get(|| async { "ok" }))
        .route("/readyz", get(|| async { "ok" }))
}