//! Boot-time configuration (ENV.md §4): load env -> validate required vars ->
//! fail fast naming the missing variable, never logging its value.

use std::env;

use thiserror::Error;

#[derive(Debug, Error)]
pub enum ConfigError {
    #[error("missing required environment variable {0}")]
    Missing(&'static str),
    #[error("invalid environment variable {var}: {reason}")]
    Invalid { var: &'static str, reason: String },
}

/// Config every service binary needs at boot. Service-specific settings
/// (S3, RabbitMQ, internal URLs, …) are read by their own adapters when they
/// land — not here, to keep common transport-only.
#[derive(Debug, Clone)]
pub struct Config {
    pub env: String,
    pub service_name: String,
    /// `None` for worker-only services (e.g. processing) that expose no HTTP.
    pub bind_addr: Option<String>,
    pub database_url: String,
}

impl Config {
    /// `addr_var` is the per-service bind-address variable
    /// (e.g. `DOCUFLOW_IDENTITY_ADDR`); `None` for workers without HTTP.
    pub fn load(addr_var: Option<&'static str>) -> Result<Self, ConfigError> {
        Ok(Self {
            env: env::var("DOCUFLOW_ENV").unwrap_or_else(|_| "development".to_string()),
            service_name: require("DOCUFLOW_SERVICE_NAME")?,
            bind_addr: addr_var.map(require).transpose()?,
            database_url: require("DOCUFLOW_DATABASE_URL")?,
        })
    }
}

fn require(var: &'static str) -> Result<String, ConfigError> {
    match env::var(var) {
        Ok(v) if !v.is_empty() => Ok(v),
        Ok(_) => Err(ConfigError::Invalid {
            var,
            reason: "value is empty".to_string(),
        }),
        Err(_) => Err(ConfigError::Missing(var)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn missing_var_is_reported_by_name() {
        env::remove_var("DOCUFLOW_SERVICE_NAME");
        env::remove_var("DOCUFLOW_DATABASE_URL");
        let err = Config::load(Some("DOCUFLOW_TEST_ADDR")).unwrap_err();
        assert!(err.to_string().contains("DOCUFLOW_SERVICE_NAME"));
    }
}
