//! job service binary — composition root (ADR 004).
//! Wires config, tracing, SQLx job repository, S3 client, wallet HTTP client,
//! idempotency store, use cases, and Axum HTTP routes. No business logic in
//! main — only dependency injection.

use docuflow_common::adapters::s3::{ObjectStoragePort, S3Client};
use docuflow_common::idempotency::SqlxIdempotencyStore;
use docuflow_common::tracing as docuflow_tracing;
use docuflow_common::{config::Config, health, metrics};
use docuflow_job::adapters::{
    http::{router, AppState},
    internal_wallet_client::ReqwestWalletClient,
    outbox_poller::{LapinOutboxPoller, LapinPublisher},
    sqlx_job_repository::SqlxJobRepository,
};
use docuflow_job::application::ports::{InternalWalletClient, JobRepository};
use docuflow_job::application::use_cases::{
    ConfirmJob, GetJob, InitJob, MarkJobFailed, MarkJobSucceeded,
};
use docuflow_job::application::use_cases::{
    ConfirmJobUseCase, GetJobUseCase, InitJobUseCase, MarkJobFailedUseCase, MarkJobSucceededUseCase,
};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Duration;

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    let cfg = Config::load(Some("DOCUFLOW_JOB_ADDR"))?;
    docuflow_tracing::init_tracing(&cfg.service_name);

    tracing::info!(
        service = %cfg.service_name,
        env = %cfg.env,
        addr = %cfg.bind_addr.as_deref().unwrap_or("-"),
        "job service starting"
    );

    // ── Database pool ───────────────────────────────────────────────────
    let pool = sqlx::postgres::PgPoolOptions::new()
        .max_connections(10)
        .connect(&cfg.database_url)
        .await
        .map_err(|e| anyhow::anyhow!("db connect failed: {e}"))?;
    let pool_for_readyz = pool.clone();

    // ── Repositories ────────────────────────────────────────────────────
    let jobs: Arc<dyn JobRepository> = Arc::new(SqlxJobRepository::new(pool.clone()));

    // ── Idempotency store (job_db.idempotency_keys, T-023) ──────────────
    let idempotency_store: Arc<dyn docuflow_common::idempotency::IdempotencyStore> =
        Arc::new(SqlxIdempotencyStore::new(pool.clone()));

    // ── S3 object storage (SeaweedFS dev, ADR 005) ──────────────────────
    let storage: Arc<dyn ObjectStoragePort> = Arc::new(S3Client::from_env().await?);

    // ── Wallet internal HTTP client (job → wallet, API.md §10) ──────────
    let wallet: Arc<dyn InternalWalletClient> = Arc::new(ReqwestWalletClient::from_env()?);

    // ── Outbox poller (publish PENDING → RabbitMQ, mark PUBLISHED, T-034) ─
    let rabbitmq_url = std::env::var("DOCUFLOW_RABBITMQ_URL")
        .unwrap_or_else(|_| "amqp://docuflow:dev-only-change-me@rabbitmq:5672/%2f".to_string());
    let publisher = LapinPublisher::connect(&rabbitmq_url, "docuflow.events").await?;
    let poller: Arc<LapinOutboxPoller> = Arc::new(LapinOutboxPoller::new(
        pool.clone(),
        Arc::new(publisher),
        "docuflow.events",
    ));
    let poll_shutdown = Arc::new(AtomicBool::new(false));
    let poller_clone = Arc::clone(&poller);
    let shutdown_clone = Arc::clone(&poll_shutdown);
    tokio::spawn(async move {
        let _ = docuflow_job::adapters::outbox_poller::poll_loop(
            poller_clone.as_ref(),
            Duration::from_secs(2),
            shutdown_clone.as_ref(),
        )
        .await;
        tracing::warn!(target: "outbox_poller", "poll loop exited");
    });

    // ── Use cases ───────────────────────────────────────────────────────
    let max_upload_bytes: i64 = std::env::var("DOCUFLOW_MAX_UPLOAD_BYTES")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(100_000_000); // 100 MB safe default (PRD §9 TBD → config)

    let jwt_secret = std::env::var("DOCUFLOW_JWT_SECRET")
        .map_err(|_| anyhow::anyhow!("DOCUFLOW_JWT_SECRET not set"))?;
    let jwt = Arc::new(docuflow_job::adapters::http::auth::JwtConfig {
        secret: jwt_secret.into_bytes(),
    });

    let internal_token = std::env::var("DOCUFLOW_INTERNAL_TOKEN")
        .map_err(|_| anyhow::anyhow!("DOCUFLOW_INTERNAL_TOKEN not set"))?;

    let init_job: Arc<dyn InitJobUseCase> = Arc::new(InitJob {
        jobs: Arc::clone(&jobs),
        wallet: Arc::clone(&wallet),
        storage: Arc::clone(&storage),
        clock: Arc::new(docuflow_job::application::ports::SystemClock),
    });
    let confirm_job: Arc<dyn ConfirmJobUseCase> = Arc::new(ConfirmJob {
        jobs: Arc::clone(&jobs),
        wallet: Arc::clone(&wallet),
        storage: Arc::clone(&storage),
    });
    let get_job: Arc<dyn GetJobUseCase> = Arc::new(GetJob {
        jobs: Arc::clone(&jobs),
    });
    let mark_succeeded: Arc<dyn MarkJobSucceededUseCase> = Arc::new(MarkJobSucceeded {
        jobs: Arc::clone(&jobs),
    });
    let mark_failed: Arc<dyn MarkJobFailedUseCase> = Arc::new(MarkJobFailed {
        jobs: Arc::clone(&jobs),
    });

    // ── Axum state + router ─────────────────────────────────────────────
    let state = AppState {
        init_job,
        confirm_job,
        get_job,
        mark_succeeded,
        mark_failed,
        jwt,
        internal_token,
        idempotency_store,
        max_upload_bytes,
    };
    let app = router(state);

    let app = app
        .route("/healthz", axum::routing::get(health::healthz))
        .route(
            "/readyz",
            axum::routing::get(move || health::readyz(Some(pool_for_readyz.clone()), None)),
        )
        .route(
            "/metrics",
            axum::routing::get(|| async { metrics::encode_metrics() }),
        );

    let addr = cfg.bind_addr.as_deref().unwrap_or("0.0.0.0:8083");
    let listener = tokio::net::TcpListener::bind(addr).await?;
    tracing::info!(addr = %addr, "job service listening");

    axum::serve(listener, app)
        .with_graceful_shutdown(async move {
            tokio::signal::ctrl_c().await.ok();
            poll_shutdown.store(true, Ordering::SeqCst);
        })
        .await?;

    Ok(())
}
