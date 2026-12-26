//! Tracing init + correlation ID propagation.
//! Reads `X-Correlation-ID` from incoming request headers (or generates one),
//! puts it into a tracing span for every request.
//! Zero business logic — transport concern only (ARCHITECTURE.md §2).

use http::{Request, Response};
use tower_http::trace::TraceLayer;
use tracing::Span;
use tracing_subscriber::{layer::SubscriberExt, util::SubscriberInitExt};
use uuid::Uuid;

/// Initialize tracing: JSON format, correlation ID in spans, level from env.
pub fn init_tracing(service_name: &str) {
    let filter = tracing_subscriber::EnvFilter::try_from_env("DOCUFLOW_LOG_LEVEL")
        .or_else(|_| tracing_subscriber::EnvFilter::try_from_default_env())
        .unwrap_or_else(|_| tracing_subscriber::EnvFilter::new("info"));

    tracing_subscriber::registry()
        .with(filter)
        .with(
            tracing_subscriber::fmt::layer()
                .with_ansi(false)
                .with_target(false)
                .with_thread_names(false)
                .with_file(false)
                .with_line_number(false),
        )
        .init();

    tracing::info!(
        service = %service_name,
        "tracing initialized"
    );
}

/// Axum `tower_http::trace::TraceLayer` that extracts/creates correlation ID
/// per request and puts it into the span.
pub fn trace_layer() -> impl tower::Layer<axum::Router> + Clone {
    TraceLayer::new_for_http()
        .make_span_with(|req: &Request<()>| {
            let cid: String = req
                .headers()
                .get("x-correlation-id")
                .and_then(|v| v.to_str().ok())
                .map(|s| s.to_string())
                .unwrap_or_else(|| Uuid::new_v4().to_string());
            tracing::trace_span!(
                "http_request",
                correlation_id = %cid,
                method = %req.method(),
                uri = %req.uri(),
            )
        })
        .on_request(|_req: &Request<()>, span: &Span| {
            if let Some(cid) = _req
                .headers()
                .get("x-correlation-id")
                .and_then(|v| v.to_str().ok())
            {
                span.record("correlation_id", tracing::field::display(cid));
            }
        })
        .on_response(
            |resp: &Response<()>, latency: std::time::Duration, span: &Span| {
                span.record("status", resp.status().as_u16());
                span.record("latency_ms", latency.as_millis() as u64);
            },
        )
}
