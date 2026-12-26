//! processing service binary — worker composition root (ADR 004).
//! Workers expose no HTTP port (ENV.md §2.1), so no bind address is required.

use docuflow_common::config::Config;

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    let cfg = Config::load(None)?;
    docuflow_common::init_tracing();
    tracing::info!(service = %cfg.service_name, env = %cfg.env, "processing worker starting");
    // shortcut: no queue consumer yet — the process idles until T-036 wires
    // RabbitMQ; it stays "Up" so the dev stack runs end to end.
    tokio::signal::ctrl_c().await.ok();
    Ok(())
}
