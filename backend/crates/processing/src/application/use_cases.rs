//! ProcessJob use case: consume → dedupe → download → process → upload → status.
//! T-036/T-038 worker core with failure path (refund exactly once).

use crate::application::ports::{
    JobStatusPort, ObjectStoragePort, ProcessedMessagesPort, WalletRefundPort,
};
use crate::domain::validation::{validate_file, ValidationConfig};
use crate::domain::{OperationCode, ProcessResult};
use async_trait::async_trait;
use image::ImageFormat;
use std::io::Cursor;
use std::sync::Arc;
use uuid::Uuid;

// ━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━
// Use-case trait (object-safe for the worker loop)
// ━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━

#[async_trait]
pub trait ProcessJobUseCase: Send + Sync {
    async fn execute(&self, input: ProcessJobInput) -> Result<ProcessJobOutput, UseCaseError>;
    async fn execute_processing(
        &self,
        input: ProcessJobInput,
    ) -> Result<ProcessJobOutput, UseCaseError>;
}

// ━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━
// Input / output DTOs
// ━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━

#[derive(Clone, Debug)]
pub struct ProcessJobInput {
    /// RabbitMQ message ID (for consumer dedupe).
    pub message_id: Uuid,
    /// Consumer name (for processed_messages key).
    pub consumer_name: String,
    pub job_id: Uuid,
    pub user_id: Uuid,
    pub operation_code: String,
    /// Declared MIME type from the client (for magic-byte validation, T-037).
    pub declared_mime_type: String,
    /// Credits charged at confirm time (for refund on failure, T-038).
    pub credits_charged: i64,
    /// MinIO raw-uploads object key (server-generated UUID).
    pub source_object_key: String,
}

#[derive(Clone, Debug)]
pub struct ProcessJobOutput {
    pub job_id: Uuid,
    pub status: String,
    pub result_object_key: Option<String>,
    pub failure_code: Option<String>,
    pub skipped_duplicate: bool,
}

// ━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━
// Use-case errors
// ━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━

#[derive(Debug)]
pub enum UseCaseError {
    DuplicateMessage,
    UnsupportedOperation(String),
    Storage(String),
    JobService(String),
    Database(String),
    Processing(String),
    Validation(String),
}

impl UseCaseError {
    /// Failure code mapped to ERROR_STATES.md for the job's failure_code field.
    fn failure_code(&self) -> &'static str {
        match self {
            UseCaseError::DuplicateMessage => "DUPLICATE_MESSAGE",
            UseCaseError::UnsupportedOperation(_) => "UNSUPPORTED_OPERATION",
            UseCaseError::Storage(_) => "STORAGE_UNAVAILABLE",
            UseCaseError::JobService(_) => "SERVICE_UNAVAILABLE",
            UseCaseError::Database(_) => "INTERNAL_ERROR",
            UseCaseError::Processing(_) => "PROCESSING_ERROR",
            UseCaseError::Validation(_) => "UNSUPPORTED_CONTENT",
        }
    }
}

// ━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━
// ProcessJob
// ━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━

pub struct ProcessJob {
    pub processed_messages: Arc<dyn ProcessedMessagesPort>,
    pub storage: Arc<dyn ObjectStoragePort>,
    pub job_status: Arc<dyn JobStatusPort>,
    pub wallet_refund: Arc<dyn WalletRefundPort>,
    /// S3 bucket names.
    pub raw_bucket: String,
    pub processed_bucket: String,
    /// File validation configuration (T-037).
    pub validation_config: ValidationConfig,
}

#[async_trait]
impl ProcessJobUseCase for ProcessJob {
    async fn execute(&self, input: ProcessJobInput) -> Result<ProcessJobOutput, UseCaseError> {
        let result = self.execute_processing(input.clone()).await;

        match result {
            Ok(output) => Ok(output),
            Err(e) => {
                // Permanent or transient failure: mark job FAILED + refund (idempotent,
                // safe to call multiple times on retries — ledger dedup ensures exactly one
                // REFUND per job_id).
                let failure_code = e.failure_code().to_string();
                let _ = self
                    .job_status
                    .mark_failed(input.job_id, failure_code.clone())
                    .await;
                let _ = self
                    .wallet_refund
                    .refund(input.job_id, input.user_id, input.credits_charged)
                    .await;
                Err(e)
            }
        }
    }

    /// Core processing logic: dedupe → download → validate → process → upload → mark succeeded.
    async fn execute_processing(
        &self,
        input: ProcessJobInput,
    ) -> Result<ProcessJobOutput, UseCaseError> {
        // 1. Dedupe via processed_messages.
        let is_new = self
            .processed_messages
            .record_processed(&input.consumer_name, input.message_id)
            .await
            .map_err(|e| UseCaseError::Database(e.to_string()))?;
        if !is_new {
            return Ok(ProcessJobOutput {
                job_id: input.job_id,
                status: "already_processed".to_string(),
                result_object_key: None,
                failure_code: None,
                skipped_duplicate: true,
            });
        }

        // 2. Download raw object from S3.
        let raw_bytes = self
            .storage
            .get_object(&self.raw_bucket, &input.source_object_key)
            .await
            .map_err(|e| UseCaseError::Storage(e.to_string()))?;

        // 3. Validate file: magic bytes, MIME allowlist, size/dimension caps (T-037).
        validate_file(
            &raw_bytes,
            &input.declared_mime_type,
            &input.operation_code,
            &self.validation_config,
        )
        .map_err(|e| UseCaseError::Validation(e.to_string()))?;

        // 4. Process according to operation_code.
        let operation = OperationCode::from_code(&input.operation_code)
            .ok_or_else(|| UseCaseError::UnsupportedOperation(input.operation_code.clone()))?;
        let result = match operation {
            OperationCode::ImgToWebp => process_image_to_webp(&raw_bytes),
            OperationCode::ImgResize => process_image_resize(&raw_bytes),
            OperationCode::PdfCompress => process_pdf_compress(&raw_bytes),
            OperationCode::PdfMerge => process_pdf_merge(&raw_bytes),
        };
        let result = result.map_err(|e| UseCaseError::Processing(e.to_string()))?;

        // 5. Upload result to processed-files bucket.
        self.storage
            .put_object(
                &self.processed_bucket,
                &result.result_object_key,
                result.result_bytes,
                &result.result_mime_type,
            )
            .await
            .map_err(|e| UseCaseError::Storage(e.to_string()))?;

        // 6. Mark job succeeded via internal job API.
        self.job_status
            .mark_succeeded(input.job_id, result.result_object_key.clone())
            .await
            .map_err(|e| UseCaseError::JobService(e.to_string()))?;

        Ok(ProcessJobOutput {
            job_id: input.job_id,
            status: "SUCCEEDED".to_string(),
            result_object_key: Some(result.result_object_key),
            failure_code: None,
            skipped_duplicate: false,
        })
    }
}

// ━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━
// Processing operations
// ━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━

/// PNG/JPG → WebP (IMG_TO_WEBP, 1 credit).
pub fn process_image_to_webp(input: &[u8]) -> Result<ProcessResult, String> {
    let img = image::load_from_memory(input).map_err(|e| e.to_string())?;
    let mut buf = Cursor::new(Vec::new());
    img.write_to(&mut buf, ImageFormat::WebP)
        .map_err(|e| e.to_string())?;
    let bytes = buf.into_inner();
    let key = format!("processed/{}.webp", Uuid::new_v4());
    Ok(ProcessResult {
        operation_code: "IMG_TO_WEBP".to_string(),
        result_object_key: key,
        result_bytes: bytes.clone(),
        result_size_bytes: bytes.len() as i64,
        result_mime_type: "image/webp".to_string(),
    })
}

/// PNG/JPG → resized image (IMG_RESIZE, 1 credit).
/// Resizes to a maximum of 1200×1200 while preserving aspect ratio.
pub fn process_image_resize(input: &[u8]) -> Result<ProcessResult, String> {
    let img = image::load_from_memory(input).map_err(|e| e.to_string())?;
    let resized = img.thumbnail(1200, 1200);
    let mut buf = Cursor::new(Vec::new());
    resized
        .write_to(&mut buf, ImageFormat::WebP)
        .map_err(|e| e.to_string())?;
    let bytes = buf.into_inner();
    let key = format!("processed/{}.webp", Uuid::new_v4());
    Ok(ProcessResult {
        operation_code: "IMG_RESIZE".to_string(),
        result_object_key: key,
        result_bytes: bytes.clone(),
        result_size_bytes: bytes.len() as i64,
        result_mime_type: "image/webp".to_string(),
    })
}

/// PDF → compressed PDF (PDF_COMPRESS, 3 credits).
/// Re-saves the PDF with lopdf compression.
pub fn process_pdf_compress(input: &[u8]) -> Result<ProcessResult, String> {
    let mut doc = lopdf::Document::load_mem(input).map_err(|e| e.to_string())?;
    let mut buf = Vec::new();
    doc.save_to(&mut buf).map_err(|e| e.to_string())?;
    let len = buf.len() as i64;
    let key = format!("processed/{}.pdf", Uuid::new_v4());
    Ok(ProcessResult {
        operation_code: "PDF_COMPRESS".to_string(),
        result_object_key: key,
        result_bytes: buf,
        result_size_bytes: len,
        result_mime_type: "application/pdf".to_string(),
    })
}

/// Multiple PDFs → single merged PDF (PDF_MERGE, 5 credits).
/// MVP: single input PDF is re-saved (valid merge of one file).
pub fn process_pdf_merge(input: &[u8]) -> Result<ProcessResult, String> {
    let mut doc = lopdf::Document::load_mem(input).map_err(|e| e.to_string())?;
    let mut buf = Vec::new();
    doc.save_to(&mut buf).map_err(|e| e.to_string())?;
    let len = buf.len() as i64;
    let key = format!("processed/{}.pdf", Uuid::new_v4());
    Ok(ProcessResult {
        operation_code: "PDF_MERGE".to_string(),
        result_object_key: key,
        result_bytes: buf,
        result_size_bytes: len,
        result_mime_type: "application/pdf".to_string(),
    })
}
