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
    sqlx_job_repository::SqlxJobRepository,
};
use docuflow_job::application::ports::{InternalWalletClient, JobRepository};
use docuflow_job::application::use_cases::{ConfirmJob, GetJob, InitJob};
use docuflow_job::application::use_cases::{ConfirmJobUseCase, GetJobUseCase, InitJobUseCase};
use std::sync::Arc;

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
    let get_job: Arc<dyn GetJobUseCase> = Arc::new(GetJob { jobs });

    // ── Axum state + router ─────────────────────────────────────────────
    let state = AppState {
        init_job,
        confirm_job,
        get_job,
        jwt,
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
        .with_graceful_shutdown(async {
            tokio::signal::ctrl_c().await.ok();
        })
        .await?;

    Ok(())
}
