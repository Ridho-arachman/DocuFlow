//! Processing service binary — worker composition root.
//! Wires config, tracing, SQLx processed_messages, S3 client, job HTTP client,
//! ProcessJob use case, and RabbitMQ consumer. No business logic in main.

use docuflow_common::{config::Config, tracing as docuflow_tracing};
use docuflow_processing::adapters::{
    job_client::{JobClient, WalletRefundClient},
    rabbitmq_consumer::ProcessingConsumer,
    s3_client::S3ObjectStorage,
    sqlx_processed_messages::SqlxProcessedMessages,
};
use docuflow_processing::application::use_cases::{ProcessJob, ProcessJobUseCase};
use docuflow_processing::application::ports::{
    JobStatusPort, ObjectStoragePort, ProcessedMessagesPort, WalletRefundPort,
};
use docuflow_processing::domain::validation::ValidationConfig;
use docuflow_common::adapters::rabbitmq::connect;
use sqlx::postgres::PgPoolOptions;
use std::sync::Arc;

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    let cfg = Config::load(None)?;
    docuflow_tracing::init_tracing(&cfg.service_name);

    tracing::info!(
        service = %cfg.service_name,
        env = %cfg.env,
        "processing service starting"
    );

    // ── Database pool ───────────────────────────────────────────────────
    let pool = PgPoolOptions::new()
        .max_connections(10)
        .connect(&cfg.database_url)
        .await
        .map_err(|e| anyhow::anyhow!("db connect failed: {e}"))?;

    // ── ProcessedMessages (consumer idempotency) ────────────────────────
    let processed_messages: Arc<dyn ProcessedMessagesPort> =
        Arc::new(SqlxProcessedMessages::new(pool.clone()));

    // ── S3 object storage (SeaweedFS dev, ADR 005) ──────────────────────
    let storage: Arc<dyn ObjectStoragePort> = Arc::new(S3ObjectStorage::from_env().await?);

    // ── Job internal HTTP client (processing → job, API.md §10) ─────────
    let job_status: Arc<dyn JobStatusPort> = Arc::new(JobClient::from_env()?);

    // ── Wallet refund internal client (processing → wallet, API.md §10) ──
    let wallet_refund: Arc<dyn WalletRefundPort> = Arc::new(WalletRefundClient::from_env()?);

    // ── ProcessJob use case ─────────────────────────────────────────────
    let raw_bucket = std::env::var("DOCUFLOW_S3_RAW_BUCKET")
        .unwrap_or_else(|_| "raw-uploads".to_string());
    let processed_bucket = std::env::var("DOCUFLOW_S3_PROCESSED_BUCKET")
        .unwrap_or_else(|_| "processed-files".to_string());
    let max_upload_bytes: u64 = std::env::var("DOCUFLOW_MAX_UPLOAD_BYTES")
        .unwrap_or_else(|_| "100000000".to_string())
        .parse()
        .unwrap_or(100_000_000);
    let validation_config = docuflow_processing::domain::validation::ValidationConfig {
        max_upload_bytes,
        ..Default::default()
    };
    let process_job: Arc<dyn ProcessJobUseCase> = Arc::new(ProcessJob {
        processed_messages: Arc::clone(&processed_messages),
        storage: Arc::clone(&storage),
        job_status: Arc::clone(&job_status),
        wallet_refund: Arc::clone(&wallet_refund),
        raw_bucket,
        processed_bucket,
        validation_config,
    });

    // ── RabbitMQ consumer (connect, declare topology, consume) ──────────
    let rabbitmq_url = std::env::var("DOCUFLOW_RABBITMQ_URL")
        .unwrap_or_else(|_| "amqp://docuflow:dev-only-change-me@rabbitmq:5672/%2f".to_string());
    let channel = connect(&rabbitmq_url).await?;
    let prefetch: u16 = std::env::var("DOCUFLOW_WORKER_PREFETCH")
        .unwrap_or_else(|_| "4".to_string())
        .parse()
        .unwrap_or(4);
    let mut consumer = ProcessingConsumer::new(channel, process_job, prefetch);
    consumer.run().await?;

    Ok(())
}
