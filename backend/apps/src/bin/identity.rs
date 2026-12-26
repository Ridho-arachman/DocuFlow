//! identity service binary — composition root (ADR 004).
//! Wires config, tracing, SQLx repositories, Argon2id/JWT adapters, use cases,
//! and Axum HTTP routes. No business logic in main — only dependency injection.

use docuflow_common::{config::Config, health, metrics};
use docuflow_common::tracing as docuflow_tracing;
use docuflow_identity::adapters::{
    auth::{argon2_hasher::Argon2idHasher, jwt_issuer::JwtIssuer},
    http::handlers,
    repositories::{refresh_token_repository::SqlxRefreshTokenRepository,
                   user_repository::SqlxUserRepository},
};
use docuflow_identity::application::use_cases::{
    LoginUser, Logout, RefreshTokens, RegisterUser,
};
use docuflow_identity::application::ports::{
    Clock, EventPublisher, EventPublisherStub, SystemClock,
};
use std::sync::Arc;

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    let cfg = Config::load(Some("DOCUFLOW_IDENTITY_ADDR"))?;
    docuflow_tracing::init_tracing(&cfg.service_name);

    tracing::info!(
        service = %cfg.service_name,
        env = %cfg.env,
        addr = %cfg.bind_addr.as_deref().unwrap_or("-"),
        "identity service starting"
    );

    // ── Database pool ───────────────────────────────────────────────────
    let pool = sqlx::postgres::PgPoolOptions::new()
        .max_connections(10)
        .connect(&cfg.database_url)
        .await
        .map_err(|e| anyhow::anyhow!("db connect failed: {e}"))?;

    // ── Adapters (shared via Arc) ───────────────────────────────────────
    let pool_clone = pool.clone();
    let pool_for_readyz = pool.clone();
    let user_repo: Arc<dyn docuflow_identity::application::ports::UserRepository + Send + Sync> =
        Arc::new(SqlxUserRepository::new(pool_clone));
    let token_repo: Arc<dyn docuflow_identity::application::ports::RefreshTokenRepository + Send + Sync> =
        Arc::new(SqlxRefreshTokenRepository::new(pool));
    let hasher: Arc<dyn docuflow_identity::application::ports::PasswordHasher + Send + Sync> =
        Arc::new(Argon2idHasher::new());

    let jwt_secret = std::env::var("DOCUFLOW_JWT_SECRET")
        .map_err(|_| anyhow::anyhow!("DOCUFLOW_JWT_SECRET not set"))?;
    let issuer: Arc<dyn docuflow_identity::application::ports::TokenIssuer + Send + Sync> =
        Arc::new(JwtIssuer::new(&jwt_secret, 900)); // 15 min access token

    let events: Arc<dyn EventPublisher + Send + Sync> =
        Arc::new(EventPublisherStub);
    let clock: Arc<dyn Clock + Send + Sync> = Arc::new(SystemClock);

    // ── Use cases ───────────────────────────────────────────────────────
    let register_uc: Arc<dyn docuflow_identity::application::use_cases::RegisterUserUseCase + Send + Sync> =
        Arc::new(RegisterUser {
            users: Arc::clone(&user_repo),
            tokens: Arc::clone(&token_repo),
            hasher: Arc::clone(&hasher),
            issuer: Arc::clone(&issuer),
            events: Arc::clone(&events),
            clock: Arc::clone(&clock),
        });

    let login_uc: Arc<dyn docuflow_identity::application::use_cases::LoginUserUseCase + Send + Sync> =
        Arc::new(LoginUser {
            users: Arc::clone(&user_repo),
            tokens: Arc::clone(&token_repo),
            hasher: Arc::clone(&hasher),
            issuer: Arc::clone(&issuer),
            events: Arc::clone(&events),
            clock: Arc::clone(&clock),
        });

    let refresh_uc: Arc<dyn docuflow_identity::application::use_cases::RefreshTokensUseCase + Send + Sync> =
        Arc::new(RefreshTokens {
            users: Arc::clone(&user_repo),
            tokens: Arc::clone(&token_repo),
            hasher: Arc::clone(&hasher),
            issuer: Arc::clone(&issuer),
            clock: Arc::clone(&clock),
        });

    let logout_uc: Arc<dyn docuflow_identity::application::use_cases::LogoutUseCase + Send + Sync> =
        Arc::new(Logout {
            tokens: Arc::clone(&token_repo),
            hasher: Arc::clone(&hasher),
            clock: Arc::clone(&clock),
        });

    // ── Axum state + router ─────────────────────────────────────────────
    let state = handlers::AppState {
        register: register_uc,
        login: login_uc,
        refresh: refresh_uc,
        logout: logout_uc,
        users: Arc::clone(&user_repo),
        issuer: Arc::clone(&issuer),
    };

    let app = axum::Router::new()
        // Public routes (no auth required)
        .route("/v1/auth/register", axum::routing::post(handlers::register))
        .route("/v1/auth/login", axum::routing::post(handlers::login))
        // Auth-required routes (need valid JWT)
        .route("/v1/auth/refresh", axum::routing::post(handlers::refresh))
        .route("/v1/auth/logout", axum::routing::post(handlers::logout))
        // Observability
        .route("/metrics", axum::routing::get(|| async { metrics::encode_metrics() }))
        .route("/healthz", axum::routing::get(health::healthz))
        .route(
            "/readyz",
            axum::routing::get(move || health::readyz(Some(pool_for_readyz.clone()), None)),
        )
        .with_state(state);

    let addr = cfg.bind_addr.as_deref().unwrap_or("0.0.0.0:8081");
    let listener = tokio::net::TcpListener::bind(addr).await?;
    tracing::info!(addr = %addr, "identity service listening");

    axum::serve(listener, app)
        .with_graceful_shutdown(async {
            tokio::signal::ctrl_c().await.ok();
        })
        .await?;

    Ok(())
}
