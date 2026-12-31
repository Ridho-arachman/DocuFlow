//! S3 object storage adapter (ObjectStoragePort).
//! Wraps docuflow_common::adapters::s3::S3Client (SeaweedFS dev, ADR 005).

use crate::application::ports::DomainError;
use async_trait::async_trait;
use docuflow_common::adapters::s3::{ObjectStoragePort as CommonObjectStoragePort, S3Client};
use std::sync::Arc;

/// S3-backed object storage.
pub struct S3ObjectStorage {
    client: Arc<S3Client>,
}

impl S3ObjectStorage {
    pub async fn from_env() -> Result<Self, DomainError> {
        let client = S3Client::from_env()
            .await
            .map_err(|e| DomainError::Storage(e.to_string()))?;
        Ok(Self {
            client: Arc::new(client),
        })
    }
}

#[async_trait]
impl crate::application::ports::ObjectStoragePort for S3ObjectStorage {
    async fn get_object(&self, bucket: &str, key: &str) -> Result<Vec<u8>, DomainError> {
        CommonObjectStoragePort::get_object(&*self.client, bucket, key)
            .await
            .map_err(|e| DomainError::Storage(e.to_string()))
    }

    async fn put_object(
        &self,
        bucket: &str,
        key: &str,
        body: Vec<u8>,
        content_type: &str,
    ) -> Result<(), DomainError> {
        CommonObjectStoragePort::put_object(&*self.client, bucket, key, body, content_type)
            .await
            .map_err(|e| DomainError::Storage(e.to_string()))
    }
}
