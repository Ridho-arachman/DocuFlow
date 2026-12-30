//! wallet service binary — composition root (ADR 004).
//! Wires config, tracing, SQLx repositories, debit/refund use cases, and Axum
//! HTTP routes (public + internal). No business logic in main — only DI.

use docuflow_common::tracing as docuflow_tracing;
use docuflow_common::{config::Config, health, metrics};
use docuflow_wallet::adapters::{
    http::router, sqlx_ledger_repository::SqlxLedgerRepository,
    sqlx_tariff_repository::SqlxTariffRepository, sqlx_wallet_repository::SqlxWalletRepository,
};
use docuflow_wallet::application::ports::{LedgerRepository, TariffRepository, WalletRepository};
use docuflow_wallet::application::use_cases::{Debit, DebitUseCase, Refund, RefundUseCase};
use std::sync::Arc;

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    let cfg = Config::load(Some("DOCUFLOW_WALLET_ADDR"))?;
    docuflow_tracing::init_tracing(&cfg.service_name);

    tracing::info!(
        service = %cfg.service_name,
        env = %cfg.env,
        addr = %cfg.bind_addr.as_deref().unwrap_or("-"),
        "wallet service starting"
    );

    // ── Database pool ───────────────────────────────────────────────────
    let pool = sqlx::postgres::PgPoolOptions::new()
        .max_connections(10)
        .connect(&cfg.database_url)
        .await
        .map_err(|e| anyhow::anyhow!("db connect failed: {e}"))?;

    let pool_for_readyz = pool.clone();

    // ── Repositories ────────────────────────────────────────────────────
    let wallets: Arc<dyn WalletRepository> = Arc::new(SqlxWalletRepository::new(pool.clone()));
    let ledger: Arc<dyn LedgerRepository> = Arc::new(SqlxLedgerRepository::new(pool.clone()));
    let tariffs: Arc<dyn TariffRepository> = Arc::new(SqlxTariffRepository::new(pool));

    // ── Use cases ───────────────────────────────────────────────────────
    let debit: Arc<dyn DebitUseCase + Send + Sync> = Arc::new(Debit {
        wallets: Arc::clone(&wallets),
        ledger: Arc::clone(&ledger),
    });
    let refund: Arc<dyn RefundUseCase + Send + Sync> = Arc::new(Refund {
        wallets: Arc::clone(&wallets),
        ledger: Arc::clone(&ledger),
    });

    // ── Internal auth config ────────────────────────────────────────────
    let internal_token = std::env::var("DOCUFLOW_INTERNAL_TOKEN")
        .map_err(|_| anyhow::anyhow!("DOCUFLOW_INTERNAL_TOKEN not set"))?;

    // ── Axum state + router ─────────────────────────────────────────────
    let state = docuflow_wallet::adapters::http::handlers::AppState {
        debit,
        refund,
        wallets,
        ledger,
        tariffs,
        internal_token,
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

    let addr = cfg.bind_addr.as_deref().unwrap_or("0.0.0.0:8082");
    let listener = tokio::net::TcpListener::bind(addr).await?;
    tracing::info!(addr = %addr, "wallet service listening");

    axum::serve(listener, app)
        .with_graceful_shutdown(async {
            tokio::signal::ctrl_c().await.ok();
        })
        .await?;

    Ok(())
}
