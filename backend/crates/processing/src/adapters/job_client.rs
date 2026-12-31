//! reqwest-based client for job service internal endpoints (processing → job).
//! POST /internal/v1/jobs/{id}/result and POST /internal/v1/jobs/{id}/fail.

use crate::application::ports::{DomainError, JobFailed, JobStatusPort, JobSucceeded};
use async_trait::async_trait;
use reqwest::Client;
use serde_json::json;
use std::time::Duration;
use tracing::{error, warn};
use uuid::Uuid;

/// HTTP client for job internal service calls.
pub struct JobClient {
    client: Client,
    base_url: String,
    internal_token: String,
}

impl JobClient {
    /// Build from env: `DOCUFLOW_JOB_INTERNAL_URL` + `DOCUFLOW_INTERNAL_TOKEN`.
    pub fn from_env() -> Result<Self, DomainError> {
        let base_url = std::env::var("DOCUFLOW_JOB_INTERNAL_URL")
            .map_err(|_| DomainError::JobService("DOCUFLOW_JOB_INTERNAL_URL not set".into()))?;
        let internal_token = std::env::var("DOCUFLOW_INTERNAL_TOKEN")
            .map_err(|_| DomainError::JobService("DOCUFLOW_INTERNAL_TOKEN not set".into()))?;
        let client = Client::builder()
            .timeout(Duration::from_secs(10))
            .build()
            .map_err(|e| DomainError::JobService(format!("http client build failed: {e}")))?;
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
}

#[async_trait]
impl JobStatusPort for JobClient {
    async fn mark_succeeded(
        &self,
        job_id: Uuid,
        result_object_key: String,
    ) -> Result<JobSucceeded, DomainError> {
        let url = format!("{}/internal/v1/jobs/{job_id}/result", self.base_url);
        let body = json!({ "result_object_key": result_object_key });
        let resp = self
            .client
            .post(&url)
            .headers(self.headers())
            .json(&body)
            .send()
            .await
            .map_err(|e| DomainError::JobService(format!("request failed: {e}")))?;
        let status = resp.status();
        if !status.is_success() {
            let text = resp.text().await.unwrap_or_default();
            warn!(target: "job_client", job_id = %job_id, status = %status, body = %text, "mark_succeeded failed");
            return Err(DomainError::JobService(format!(
                "job service returned {status}: {text}"
            )));
        }
        Ok(JobSucceeded {
            job_id,
            status: "SUCCEEDED".to_string(),
        })
    }

    async fn mark_failed(
        &self,
        job_id: Uuid,
        failure_code: String,
    ) -> Result<JobFailed, DomainError> {
        let url = format!("{}/internal/v1/jobs/{job_id}/fail", self.base_url);
        let body = json!({ "failure_code": failure_code });
        let resp = self
            .client
            .post(&url)
            .headers(self.headers())
            .json(&body)
            .send()
            .await
            .map_err(|e| DomainError::JobService(format!("request failed: {e}")))?;
        let status = resp.status();
        if !status.is_success() {
            let text = resp.text().await.unwrap_or_default();
            error!(target: "job_client", job_id = %job_id, status = %status, body = %text, "mark_failed failed");
            return Err(DomainError::JobService(format!(
                "job service returned {status}: {text}"
            )));
        }
        Ok(JobFailed {
            job_id,
            status: "FAILED".to_string(),
            failure_code,
        })
    }
}

// ━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━
// WalletRefundClient (POST /internal/v1/refund)
// ━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━

/// HTTP client for wallet internal refund endpoint (processing → wallet).
pub struct WalletRefundClient {
    client: Client,
    base_url: String,
    internal_token: String,
}

impl WalletRefundClient {
    /// Build from env: `DOCUFLOW_JOB_INTERNAL_URL` + `DOCUFLOW_INTERNAL_TOKEN`.
    pub fn from_env() -> Result<Self, DomainError> {
        let base_url = std::env::var("DOCUFLOW_JOB_INTERNAL_URL")
            .map_err(|_| DomainError::JobService("DOCUFLOW_JOB_INTERNAL_URL not set".into()))?;
        let internal_token = std::env::var("DOCUFLOW_INTERNAL_TOKEN")
            .map_err(|_| DomainError::JobService("DOCUFLOW_INTERNAL_TOKEN not set".into()))?;
        let client = Client::builder()
            .timeout(Duration::from_secs(10))
            .build()
            .map_err(|e| DomainError::JobService(format!("http client build failed: {e}")))?;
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
}

#[async_trait]
impl crate::application::ports::WalletRefundPort for WalletRefundClient {
    async fn refund(
        &self,
        job_id: Uuid,
        user_id: Uuid,
        amount: i64,
    ) -> Result<crate::application::ports::JobRefunded, DomainError> {
        let url = format!("{}/internal/v1/refund", self.base_url);
        let body = json!({
            "user_id": user_id,
            "job_id": job_id,
            "amount": amount,
        });
        let resp = self
            .client
            .post(&url)
            .headers(self.headers())
            .json(&body)
            .send()
            .await
            .map_err(|e| DomainError::JobService(format!("request failed: {e}")))?;
        let status = resp.status();
        if !status.is_success() {
            let text = resp.text().await.unwrap_or_default();
            error!(target: "wallet_client", job_id = %job_id, status = %status, body = %text, "refund failed");
            return Err(DomainError::JobService(format!(
                "wallet service returned {status}: {text}"
            )));
        }
        Ok(crate::application::ports::JobRefunded {
            job_id,
            balance: 0, // wallet service doesn't return balance in refund response currently
        })
    }
}
