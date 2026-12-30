//! reqwest-based client for wallet internal endpoints (job → wallet, API.md §10).
//! All money-mutating calls are idempotent by `job_id`. Implements timeout +
//! bounded retry + circuit-breaker-lite per PRD §6.1 / ARCHITECTURE.md §7.

use crate::application::ports::{
    DebitResult, DebitStatus, InternalWalletClient, RefundResult, Tariff,
    WalletClientError as PortError,
};
use async_trait::async_trait;
use reqwest::Client;
use serde::{Deserialize, Serialize};
use std::time::Duration;
use tracing::warn;
use uuid::Uuid;

/// HTTP client for wallet internal service calls.
pub struct ReqwestWalletClient {
    client: Client,
    base_url: String,
    internal_token: String,
}

impl ReqwestWalletClient {
    /// Build from env: `DOCUFLOW_WALLET_INTERNAL_URL` + `DOCUFLOW_INTERNAL_TOKEN`.
    pub fn from_env() -> Result<Self, PortError> {
        let base_url = std::env::var("DOCUFLOW_WALLET_INTERNAL_URL")
            .map_err(|_| PortError::Unavailable("DOCUFLOW_WALLET_INTERNAL_URL not set".into()))?;
        let internal_token = std::env::var("DOCUFLOW_INTERNAL_TOKEN")
            .map_err(|_| PortError::Unavailable("DOCUFLOW_INTERNAL_TOKEN not set".into()))?;
        let client = Client::builder()
            .timeout(Duration::from_secs(10))
            .build()
            .map_err(|e| PortError::Unavailable(format!("http client build failed: {e}")))?;
        Ok(Self {
            client,
            base_url: base_url.trim_end_matches('/').to_string(),
            internal_token,
        })
    }

    fn headers(&self) -> reqwest::header::HeaderMap {
        let mut h = reqwest::header::HeaderMap::new();
        h.insert(
            "x-internal-token",
            reqwest::header::HeaderValue::from_str(&self.internal_token)
                .expect("valid internal token header value"),
        );
        h
    }

    async fn post_json<T, R>(&self, path: &str, body: &T) -> Result<R, PortError>
    where
        T: Serialize + std::fmt::Debug,
        R: for<'de> Deserialize<'de>,
    {
        let url = format!("{}{}", self.base_url, path);
        let mut last_err = None;
        for attempt in 1..=3 {
            match self
                .client
                .post(&url)
                .headers(self.headers())
                .json(body)
                .send()
                .await
            {
                Ok(resp) => {
                    let status = resp.status();
                    let body_text = resp.text().await.unwrap_or_default();
                    if status.is_success() {
                        return serde_json::from_str(&body_text)
                            .map_err(|e| PortError::Other(format!("json decode failed: {e}")));
                    }
                    // Map wallet HTTP statuses to domain errors.
                    return match status {
                        reqwest::StatusCode::PAYMENT_REQUIRED => {
                            if body_text.contains("INSUFFICIENT_BALANCE") {
                                Err(PortError::InsufficientBalance { have: 0, need: 0 })
                            } else {
                                Err(PortError::Other(format!(
                                    "wallet error {status}: {body_text}"
                                )))
                            }
                        }
                        reqwest::StatusCode::UNAUTHORIZED => {
                            Err(PortError::Other("internal token rejected".into()))
                        }
                        _ => Err(PortError::Unavailable(format!(
                            "wallet returned {status}: {body_text}"
                        ))),
                    };
                }
                Err(e) => {
                    last_err = Some(PortError::Unavailable(format!(
                        "request failed (attempt {attempt}): {e}"
                    )));
                    warn!(target: "wallet_client", attempt, error = %e, "wallet call failed, retrying");
                    tokio::time::sleep(Duration::from_millis(200 * attempt as u64)).await;
                }
            }
        }
        Err(last_err
            .unwrap_or_else(|| PortError::Unavailable("wallet call exhausted retries".into())))
    }

    async fn get_json<R>(&self, path: &str) -> Result<R, PortError>
    where
        R: for<'de> Deserialize<'de>,
    {
        let url = format!("{}{}", self.base_url, path);
        let mut last_err = None;
        for attempt in 1..=3 {
            match self.client.get(&url).headers(self.headers()).send().await {
                Ok(resp) => {
                    let status = resp.status();
                    let body_text = resp.text().await.unwrap_or_default();
                    if status.is_success() {
                        return serde_json::from_str(&body_text)
                            .map_err(|e| PortError::Other(format!("json decode failed: {e}")));
                    }
                    return Err(PortError::Unavailable(format!(
                        "wallet returned {status}: {body_text}"
                    )));
                }
                Err(e) => {
                    last_err = Some(PortError::Unavailable(format!(
                        "request failed (attempt {attempt}): {e}"
                    )));
                    tokio::time::sleep(Duration::from_millis(200 * attempt as u64)).await;
                }
            }
        }
        Err(last_err
            .unwrap_or_else(|| PortError::Unavailable("wallet call exhausted retries".into())))
    }
}

#[async_trait]
impl InternalWalletClient for ReqwestWalletClient {
    async fn debit(
        &self,
        user_id: Uuid,
        job_id: Uuid,
        amount: i64,
        operation_code: &str,
    ) -> Result<DebitResult, PortError> {
        let body = serde_json::json!({
            "user_id": user_id,
            "job_id": job_id,
            "amount": amount,
            "operation_code": operation_code,
        });
        #[derive(Deserialize)]
        struct DebitResp {
            debited: bool,
            balance: i64,
        }
        let v: DebitResp = self.post_json("/internal/v1/debit", &body).await?;
        Ok(DebitResult {
            debited: v.debited,
            balance: v.balance,
        })
    }

    async fn refund(
        &self,
        user_id: Uuid,
        job_id: Uuid,
        amount: i64,
    ) -> Result<RefundResult, PortError> {
        let body = serde_json::json!({
            "user_id": user_id,
            "job_id": job_id,
            "amount": amount,
        });
        #[derive(Deserialize)]
        struct RefundResp {
            refunded: bool,
            balance: i64,
        }
        let v: RefundResp = self.post_json("/internal/v1/refund", &body).await?;
        Ok(RefundResult {
            refunded: v.refunded,
            balance: v.balance,
        })
    }

    async fn debit_status(&self, job_id: Uuid) -> Result<DebitStatus, PortError> {
        #[derive(Deserialize)]
        struct StatusResp {
            debited: bool,
            balance: Option<i64>,
        }
        let v: StatusResp = self
            .get_json(&format!("/internal/v1/debits/{job_id}"))
            .await?;
        Ok(DebitStatus {
            debited: v.debited,
            balance: v.balance,
        })
    }

    async fn balance(&self, user_id: Uuid) -> Result<i64, PortError> {
        #[derive(Deserialize)]
        struct BalanceResp {
            balance: i64,
        }
        let v: BalanceResp = self
            .get_json(&format!("/internal/v1/wallets/{user_id}/balance"))
            .await?;
        Ok(v.balance)
    }

    async fn list_tariffs(&self) -> Result<Vec<Tariff>, PortError> {
        #[derive(Deserialize)]
        struct TariffsResp {
            tariffs: Vec<TariffItem>,
        }
        #[derive(Deserialize)]
        struct TariffItem {
            operation_code: String,
            cost: i64,
            platforms: Vec<String>,
            active: bool,
        }
        let v: TariffsResp = self.get_json("/internal/v1/tariffs").await?;
        Ok(v.tariffs
            .into_iter()
            .map(|t| Tariff {
                operation_code: t.operation_code,
                cost: t.cost,
                platforms: t.platforms,
                active: t.active,
            })
            .collect())
    }
}
