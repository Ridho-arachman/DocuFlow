//! Amazon S3-compatible object storage client (SeaweedFS in dev, ADR 005).
//!
//! Provides presigned PUT/GET URLs, HEAD object verification, and get/put
//! object operations. Used by the job service (init/confirm/download) and the
//! processing worker (download raw, upload processed). Client filenames are
//! never used as object keys — keys are server-generated UUIDs (SECURITY.md §5).
//!
//! Zero business logic: pure infra transport (CODE_STYLE §2).

use async_trait::async_trait;
use aws_sdk_s3::config::{BehaviorVersion, Region};
use aws_sdk_s3::error::ProvideErrorMetadata;
use aws_sdk_s3::primitives::ByteStream;
use aws_sdk_s3::Client;
use chrono::Utc;
use serde::{Deserialize, Serialize};
use std::time::Duration;
use thiserror::Error;

/// Object storage configuration. Endpoint-based so the same client works
/// against SeaweedFS (dev) or any S3-compatible service (production).
#[derive(Debug, Clone)]
pub struct S3Config {
    /// Endpoint URL, e.g. `http://seaweedfs:9000`.
    pub endpoint: String,
    pub access_key: String,
    pub secret_key: String,
    /// Region (S3 requires one; SeaweedFS accepts any, e.g. `us-east-1`).
    pub region: String,
}

impl S3Config {
    /// Build config from `DOCUFLOW_S3_*` environment variables.
    /// Endpoint, access key and secret key are required (fail fast, naming the
    /// missing variable — never log its value).
    pub fn from_env() -> Result<Self, ObjectStorageError> {
        let endpoint = std::env::var("DOCUFLOW_S3_ENDPOINT").map_err(|_| {
            ObjectStorageError::Infra(anyhow::anyhow!("missing DOCUFLOW_S3_ENDPOINT"))
        })?;
        let access_key = std::env::var("DOCUFLOW_S3_ACCESS_KEY_ID").map_err(|_| {
            ObjectStorageError::Infra(anyhow::anyhow!("missing DOCUFLOW_S3_ACCESS_KEY_ID"))
        })?;
        let secret_key = std::env::var("DOCUFLOW_S3_SECRET_ACCESS_KEY").map_err(|_| {
            ObjectStorageError::Infra(anyhow::anyhow!("missing DOCUFLOW_S3_SECRET_ACCESS_KEY"))
        })?;
        let region =
            std::env::var("DOCUFLOW_S3_REGION").unwrap_or_else(|_| "us-east-1".to_string());
        Ok(Self {
            endpoint,
            access_key,
            secret_key,
            region,
        })
    }
}

/// Metadata returned by a HEAD object check.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ObjectHead {
    pub content_length: u64,
    pub content_type: Option<String>,
}

/// Errors from the object storage port.
#[derive(Debug, Error)]
pub enum ObjectStorageError {
    #[error("object storage error: {0}")]
    Infra(#[from] anyhow::Error),
    #[error("object not found: bucket={bucket} key={key}")]
    NotFound { bucket: String, key: String },
}

/// Port for object storage operations. Implementations may target S3-compatible
/// storage (SeaweedFS/AWS S3/MinIO). No HTTP or queue types here.
#[async_trait]
pub trait ObjectStoragePort: Send + Sync {
    /// Generate a presigned PUT URL for uploading an object. The client PUTs
    /// directly to storage; the API never proxies file bytes.
    async fn presigned_put(
        &self,
        bucket: &str,
        key: &str,
        content_type: &str,
        expires_seconds: u64,
    ) -> Result<String, ObjectStorageError>;

    /// Generate a presigned GET URL for downloading an object (short-lived).
    async fn presigned_get(
        &self,
        bucket: &str,
        key: &str,
        expires_seconds: u64,
    ) -> Result<String, ObjectStorageError>;

    /// HEAD an object to verify existence and size. Returns `None` when absent.
    async fn head_object(
        &self,
        bucket: &str,
        key: &str,
    ) -> Result<Option<ObjectHead>, ObjectStorageError>;

    /// Download an object's bytes (used by the processing worker).
    async fn get_object(&self, bucket: &str, key: &str) -> Result<Vec<u8>, ObjectStorageError>;

    /// Upload an object's bytes (used by the processing worker for results).
    async fn put_object(
        &self,
        bucket: &str,
        key: &str,
        body: Vec<u8>,
        content_type: &str,
    ) -> Result<(), ObjectStorageError>;
}

/// AWS-SDK-backed S3 client.
pub struct S3Client {
    client: Client,
}

impl S3Client {
    /// Build a client from `DOCUFLOW_S3_*` environment variables.
    pub async fn from_env() -> Result<Self, ObjectStorageError> {
        let config = S3Config::from_env()?;
        let creds = aws_sdk_s3::config::Credentials::new(
            &config.access_key,
            &config.secret_key,
            None,
            None,
            "static",
        );
        let shared = aws_config::defaults(BehaviorVersion::latest())
            .endpoint_url(config.endpoint)
            .region(Region::new(config.region))
            .credentials_provider(creds)
            .load()
            .await;
        Ok(Self {
            client: Client::new(&shared),
        })
    }

    /// Build a client with explicit config (useful in tests).
    pub async fn with_config(config: S3Config) -> Result<Self, ObjectStorageError> {
        let creds = aws_sdk_s3::config::Credentials::new(
            &config.access_key,
            &config.secret_key,
            None,
            None,
            "static",
        );
        let shared = aws_config::defaults(BehaviorVersion::latest())
            .endpoint_url(config.endpoint)
            .region(Region::new(config.region))
            .credentials_provider(creds)
            .load()
            .await;
        Ok(Self {
            client: Client::new(&shared),
        })
    }
}

#[async_trait]
impl ObjectStoragePort for S3Client {
    async fn presigned_put(
        &self,
        bucket: &str,
        key: &str,
        content_type: &str,
        expires_seconds: u64,
    ) -> Result<String, ObjectStorageError> {
        let presigned_config = aws_sdk_s3::presigning::PresigningConfig::expires_in(
            Duration::from_secs(expires_seconds),
        )
        .map_err(|e| ObjectStorageError::Infra(anyhow::Error::from(e)))?;
        let presigned = self
            .client
            .put_object()
            .bucket(bucket)
            .key(key)
            .content_type(content_type)
            .presigned(presigned_config)
            .await
            .map_err(|e| ObjectStorageError::Infra(anyhow::Error::from(e)))?;
        Ok(presigned.uri().to_string())
    }

    async fn presigned_get(
        &self,
        bucket: &str,
        key: &str,
        expires_seconds: u64,
    ) -> Result<String, ObjectStorageError> {
        let presigned_config = aws_sdk_s3::presigning::PresigningConfig::expires_in(
            Duration::from_secs(expires_seconds),
        )
        .map_err(|e| ObjectStorageError::Infra(anyhow::Error::from(e)))?;
        let presigned = self
            .client
            .get_object()
            .bucket(bucket)
            .key(key)
            .presigned(presigned_config)
            .await
            .map_err(|e| ObjectStorageError::Infra(anyhow::Error::from(e)))?;
        Ok(presigned.uri().to_string())
    }

    async fn head_object(
        &self,
        bucket: &str,
        key: &str,
    ) -> Result<Option<ObjectHead>, ObjectStorageError> {
        match self
            .client
            .head_object()
            .bucket(bucket)
            .key(key)
            .send()
            .await
        {
            Ok(out) => Ok(Some(ObjectHead {
                content_length: out.content_length.map(|v| v as u64).unwrap_or(0),
                content_type: out.content_type.map(|s| s.to_string()),
            })),
            Err(e) => {
                // SeaweedFS/S3 returns NotFound (404) when the object is absent.
                let is_not_found = e
                    .as_service_error()
                    .and_then(|se| se.code().map(|c| c == "NotFound"))
                    .unwrap_or(false)
                    || e.to_string().contains("NotFound");
                if is_not_found {
                    Ok(None)
                } else {
                    Err(ObjectStorageError::Infra(anyhow::Error::from(e)))
                }
            }
        }
    }

    async fn get_object(&self, bucket: &str, key: &str) -> Result<Vec<u8>, ObjectStorageError> {
        let out = self
            .client
            .get_object()
            .bucket(bucket)
            .key(key)
            .send()
            .await
            .map_err(|e| ObjectStorageError::Infra(anyhow::Error::from(e)))?;
        let bytes = out
            .body
            .collect()
            .await
            .map_err(|e| ObjectStorageError::Infra(anyhow::Error::from(e)))?
            .into_bytes()
            .to_vec();
        Ok(bytes)
    }

    async fn put_object(
        &self,
        bucket: &str,
        key: &str,
        body: Vec<u8>,
        content_type: &str,
    ) -> Result<(), ObjectStorageError> {
        self.client
            .put_object()
            .bucket(bucket)
            .key(key)
            .body(ByteStream::from(body))
            .content_type(content_type)
            .send()
            .await
            .map_err(|e| ObjectStorageError::Infra(anyhow::Error::from(e)))?;
        Ok(())
    }
}

impl S3Client {
    /// Logical bucket names (SECURITY.md §6: buckets are private, presigned-only).
    pub const RAW_BUCKET: &str = "raw-uploads";
    pub const PROCESSED_BUCKET: &str = "processed-files";

    /// Presigned upload URL validity (PRD §4.2: 5 minutes).
    pub const PRESIGNED_URL_SECONDS: u64 = 300;

    /// Timestamp marker for tests / tracing (never logs file content).
    #[allow(dead_code)]
    pub fn now() -> chrono::DateTime<Utc> {
        Utc::now()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn buckets_are_private_names() {
        assert_eq!(S3Client::RAW_BUCKET, "raw-uploads");
        assert_eq!(S3Client::PROCESSED_BUCKET, "processed-files");
    }

    #[test]
    fn presigned_url_validity_is_5_minutes() {
        assert_eq!(S3Client::PRESIGNED_URL_SECONDS, 300);
    }
}
