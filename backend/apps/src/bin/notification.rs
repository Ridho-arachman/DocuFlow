//! notification service binary — composition root (ADR 004):
//! config -> tracing -> HTTP health server. Use-case wiring lands per TASKS.md.

use docuflow_common::{config::Config, health};

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    let cfg = Config::load(Some("DOCUFLOW_NOTIFICATION_ADDR"))?;
    docuflow_common::init_tracing();
    tracing::info!(service = %cfg.service_name, env = %cfg.env, addr = %cfg.bind_addr.as_deref().unwrap_or("-"), "notification service starting");
    let listener =
        tokio::net::TcpListener::bind(cfg.bind_addr.as_deref().unwrap_or("0.0.0.0:8084")).await?;
    axum::serve(listener, health::router(None, None))
        .with_graceful_shutdown(async {
            tokio::signal::ctrl_c().await.ok();
        })
        .await?;
    Ok(())
}
