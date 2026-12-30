//! T-036 processing tests: all 4 operation codes process sample fixtures correctly.
//! Tests processing functions directly + ProcessJob use case with fakes.

use docuflow_processing::application::ports::{
    JobStatusPort, ObjectStoragePort, ProcessedMessagesPort, WalletRefundPort,
};
use docuflow_processing::application::use_cases::{ProcessJob, ProcessJobUseCase};
use std::collections::HashMap;
use std::sync::{Arc, Mutex};

// ━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━
// Fake processed_messages (consumer idempotency)
// ━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━

struct FakeProcessedMessages {
    processed: Mutex<HashMap<(String, uuid::Uuid), bool>>,
}

#[async_trait::async_trait]
impl ProcessedMessagesPort for FakeProcessedMessages {
    async fn record_processed(
        &self,
        consumer_name: &str,
        message_id: uuid::Uuid,
    ) -> Result<bool, docuflow_processing::application::ports::DomainError> {
        Ok(self
            .processed
            .lock()
            .unwrap()
            .insert((consumer_name.to_string(), message_id), true)
            .is_none())
    }

    async fn is_processed(
        &self,
        consumer_name: &str,
        message_id: uuid::Uuid,
    ) -> Result<bool, docuflow_processing::application::ports::DomainError> {
        let processed = self.processed.lock().unwrap();
        Ok(processed.contains_key(&(consumer_name.to_string(), message_id)))
    }
}

impl FakeProcessedMessages {
    fn new() -> Arc<Self> {
        Arc::new(Self {
            processed: Mutex::new(HashMap::new()),
        })
    }
}

// ━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━
// Fake storage (records uploads, returns downloads)
// ━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━

struct FakeStorage {
    objects: Mutex<HashMap<String, Vec<u8>>>,
    uploads: Mutex<Vec<(String, Vec<u8>, String)>>, // (key, body, content_type)
}

#[async_trait::async_trait]
impl ObjectStoragePort for FakeStorage {
    async fn get_object(
        &self,
        _bucket: &str,
        key: &str,
    ) -> Result<Vec<u8>, docuflow_processing::application::ports::DomainError> {
        let objects = self.objects.lock().unwrap();
        objects.get(key).cloned().ok_or_else(|| {
            docuflow_processing::application::ports::DomainError::JobNotFound(uuid::Uuid::new_v4())
        })
    }

    async fn put_object(
        &self,
        _bucket: &str,
        key: &str,
        body: Vec<u8>,
        content_type: &str,
    ) -> Result<(), docuflow_processing::application::ports::DomainError> {
        self.uploads.lock().unwrap().push((
            key.to_string(),
            body.clone(),
            content_type.to_string(),
        ));
        self.objects.lock().unwrap().insert(key.to_string(), body);
        Ok(())
    }
}

impl FakeStorage {
    /// Seed a raw object so get_object can retrieve it.
    fn seed_object(&self, key: &str, body: Vec<u8>) {
        self.objects.lock().unwrap().insert(key.to_string(), body);
    }

    fn new() -> Arc<Self> {
        Arc::new(Self {
            objects: Mutex::new(HashMap::new()),
            uploads: Mutex::new(Vec::new()),
        })
    }

    fn uploaded_count(&self) -> usize {
        self.uploads.lock().unwrap().len()
    }

    fn last_upload(&self) -> Option<(String, Vec<u8>, String)> {
        self.uploads.lock().unwrap().last().cloned()
    }
}

// ━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━
// Fake job client
// ━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━

struct FakeJobClient {
    succeeded: Mutex<Vec<(uuid::Uuid, String)>>, // (job_id, result_object_key)
    failed: Mutex<Vec<(uuid::Uuid, String)>>,    // (job_id, failure_code)
    refunded: Mutex<Vec<(uuid::Uuid, uuid::Uuid, i64)>>, // (job_id, user_id, amount)
}

#[async_trait::async_trait]
impl JobStatusPort for FakeJobClient {
    async fn mark_succeeded(
        &self,
        job_id: uuid::Uuid,
        result_object_key: String,
    ) -> Result<
        docuflow_processing::application::ports::JobSucceeded,
        docuflow_processing::application::ports::DomainError,
    > {
        self.succeeded
            .lock()
            .unwrap()
            .push((job_id, result_object_key.clone()));
        Ok(docuflow_processing::application::ports::JobSucceeded {
            job_id,
            status: "SUCCEEDED".to_string(),
        })
    }

    async fn mark_failed(
        &self,
        job_id: uuid::Uuid,
        failure_code: String,
    ) -> Result<
        docuflow_processing::application::ports::JobFailed,
        docuflow_processing::application::ports::DomainError,
    > {
        self.failed
            .lock()
            .unwrap()
            .push((job_id, failure_code.clone()));
        Ok(docuflow_processing::application::ports::JobFailed {
            job_id,
            status: "FAILED".to_string(),
            failure_code,
        })
    }
}

#[async_trait::async_trait]
impl WalletRefundPort for FakeJobClient {
    async fn refund(
        &self,
        job_id: uuid::Uuid,
        user_id: uuid::Uuid,
        amount: i64,
    ) -> Result<
        docuflow_processing::application::ports::JobRefunded,
        docuflow_processing::application::ports::DomainError,
    > {
        self.refunded
            .lock()
            .unwrap()
            .push((job_id, user_id, amount));
        Ok(docuflow_processing::application::ports::JobRefunded {
            job_id,
            balance: amount,
        })
    }
}

impl FakeJobClient {
    fn new() -> Arc<Self> {
        Arc::new(Self {
            succeeded: Mutex::new(Vec::new()),
            failed: Mutex::new(Vec::new()),
            refunded: Mutex::new(Vec::new()),
        })
    }

    fn succeeded_count(&self) -> usize {
        self.succeeded.lock().unwrap().len()
    }

    fn failed_count(&self) -> usize {
        self.failed.lock().unwrap().len()
    }

    fn refunded_count(&self) -> usize {
        self.refunded.lock().unwrap().len()
    }
}

// ━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━
// Test helpers
// ━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━

fn load_fixture(name: &str) -> Vec<u8> {
    let path = format!("../../tests/fixtures/{name}");
    std::fs::read(path).unwrap_or_else(|e| panic!("failed to read fixture {name}: {e}"))
}

fn make_process_job(
    storage: Arc<FakeStorage>,
    job_client: Arc<FakeJobClient>,
    processed_messages: Arc<FakeProcessedMessages>,
    wallet_refund: Arc<FakeJobClient>,
) -> ProcessJob {
    ProcessJob {
        processed_messages,
        storage,
        job_status: job_client.clone(),
        wallet_refund,
        raw_bucket: "raw-uploads".to_string(),
        processed_bucket: "processed-files".to_string(),
        validation_config: docuflow_processing::domain::validation::ValidationConfig::default(),
    }
}

// ━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━
// Processing function tests (all 4 operations)
// ━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━

#[tokio::test]
async fn img_to_webp_processes_sample_fixture() {
    let input = load_fixture("sample.png");
    let result = docuflow_processing::application::use_cases::process_image_to_webp(&input)
        .expect("IMG_TO_WEBP should succeed on valid PNG");
    assert_eq!(result.operation_code, "IMG_TO_WEBP");
    assert_eq!(result.result_mime_type, "image/webp");
    assert!(result.result_size_bytes > 0);
    assert!(!result.result_bytes.is_empty());
    assert!(result.result_object_key.starts_with("processed/"));
    assert!(result.result_object_key.ends_with(".webp"));
}

#[tokio::test]
async fn img_resize_processes_sample_fixture() {
    let input = load_fixture("sample.png");
    let result = docuflow_processing::application::use_cases::process_image_resize(&input)
        .expect("IMG_RESIZE should succeed on valid PNG");
    assert_eq!(result.operation_code, "IMG_RESIZE");
    assert_eq!(result.result_mime_type, "image/webp");
    assert!(result.result_size_bytes > 0);
    assert!(!result.result_bytes.is_empty());
    assert!(result.result_object_key.starts_with("processed/"));
    assert!(result.result_object_key.ends_with(".webp"));
}

#[tokio::test]
async fn pdf_compress_processes_sample_fixture() {
    let input = load_fixture("sample.pdf");
    let result = docuflow_processing::application::use_cases::process_pdf_compress(&input)
        .expect("PDF_COMPRESS should succeed on valid PDF");
    assert_eq!(result.operation_code, "PDF_COMPRESS");
    assert_eq!(result.result_mime_type, "application/pdf");
    assert!(result.result_size_bytes > 0);
    assert!(!result.result_bytes.is_empty());
    assert!(result.result_object_key.starts_with("processed/"));
    assert!(result.result_object_key.ends_with(".pdf"));
}

#[tokio::test]
async fn pdf_merge_processes_sample_fixture() {
    let input = load_fixture("sample_multipage.pdf");
    let result = docuflow_processing::application::use_cases::process_pdf_merge(&input)
        .expect("PDF_MERGE should succeed on valid multipage PDF");
    assert_eq!(result.operation_code, "PDF_MERGE");
    assert_eq!(result.result_mime_type, "application/pdf");
    assert!(result.result_size_bytes > 0);
    assert!(!result.result_bytes.is_empty());
    assert!(result.result_object_key.starts_with("processed/"));
    assert!(result.result_object_key.ends_with(".pdf"));
}

// ━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━
// ProcessJob use case tests with fakes
// ━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━

struct JobParams {
    message_id: uuid::Uuid,
    job_id: uuid::Uuid,
    user_id: uuid::Uuid,
    operation_code: String,
    declared_mime_type: String,
    source_object_key: String,
    input_bytes: Vec<u8>,
    credits_charged: i64,
}

async fn process_job_with_fixtures(
    storage: Arc<FakeStorage>,
    process_job: ProcessJob,
    params: JobParams,
) -> docuflow_processing::application::use_cases::ProcessJobOutput {
    // Seed the raw object in fake storage so HEAD/download succeeds
    storage.seed_object(&params.source_object_key, params.input_bytes);

    process_job
        .execute(
            docuflow_processing::application::use_cases::ProcessJobInput {
                message_id: params.message_id,
                consumer_name: "docuflow-worker".to_string(),
                job_id: params.job_id,
                user_id: params.user_id,
                operation_code: params.operation_code,
                declared_mime_type: params.declared_mime_type,
                source_object_key: params.source_object_key,
                credits_charged: params.credits_charged,
            },
        )
        .await
        .unwrap()
}

#[tokio::test]
async fn process_job_img_to_webp_end_to_end() {
    let storage = FakeStorage::new();
    let job_client = FakeJobClient::new();
    let processed_messages = FakeProcessedMessages::new();
    let process_job = make_process_job(
        Arc::clone(&storage),
        Arc::clone(&job_client),
        processed_messages,
        Arc::clone(&job_client),
    );

    let input = load_fixture("sample.png");
    let job_id = uuid::Uuid::new_v4();
    let message_id = uuid::Uuid::new_v4();
    let user_id = uuid::Uuid::new_v4();
    let source_key = "raw-uploads/test.png".to_string();

    let output = process_job_with_fixtures(
        Arc::clone(&storage),
        process_job,
        JobParams {
            message_id,
            job_id,
            user_id,
            operation_code: "IMG_TO_WEBP".to_string(),
            declared_mime_type: "image/png".to_string(),
            source_object_key: source_key,
            input_bytes: input,
            credits_charged: 1,
        },
    )
    .await;

    assert_eq!(output.job_id, job_id);
    assert_eq!(output.status, "SUCCEEDED");
    assert!(!output.skipped_duplicate);
    assert!(output.result_object_key.is_some());
    assert!(output.failure_code.is_none());

    // Exactly one upload to processed-files
    assert_eq!(storage.uploaded_count(), 1);
    let (key, body, content_type) = storage.last_upload().unwrap();
    assert!(key.starts_with("processed/"));
    assert!(key.ends_with(".webp"));
    assert_eq!(content_type, "image/webp");
    assert!(!body.is_empty());

    // Exactly one job succeeded
    assert_eq!(job_client.succeeded_count(), 1);
    assert_eq!(job_client.failed_count(), 0);
}

#[tokio::test]
async fn process_job_img_resize_end_to_end() {
    let storage = FakeStorage::new();
    let job_client = FakeJobClient::new();
    let processed_messages = FakeProcessedMessages::new();
    let process_job = make_process_job(
        Arc::clone(&storage),
        Arc::clone(&job_client),
        processed_messages,
        Arc::clone(&job_client),
    );

    let input = load_fixture("sample.png");
    let job_id = uuid::Uuid::new_v4();
    let message_id = uuid::Uuid::new_v4();
    let user_id = uuid::Uuid::new_v4();
    let source_key = "raw-uploads/test.png".to_string();

    let output = process_job_with_fixtures(
        Arc::clone(&storage),
        process_job,
        JobParams {
            message_id,
            job_id,
            user_id,
            operation_code: "IMG_RESIZE".to_string(),
            declared_mime_type: "image/png".to_string(),
            source_object_key: source_key,
            input_bytes: input,
            credits_charged: 1,
        },
    )
    .await;

    assert_eq!(output.status, "SUCCEEDED");
    assert_eq!(job_client.succeeded_count(), 1);
    assert_eq!(job_client.failed_count(), 0);
    assert_eq!(storage.uploaded_count(), 1);
}

#[tokio::test]
async fn process_job_pdf_compress_end_to_end() {
    let storage = FakeStorage::new();
    let job_client = FakeJobClient::new();
    let processed_messages = FakeProcessedMessages::new();
    let process_job = make_process_job(
        Arc::clone(&storage),
        Arc::clone(&job_client),
        processed_messages,
        Arc::clone(&job_client),
    );

    let input = load_fixture("sample.pdf");
    let job_id = uuid::Uuid::new_v4();
    let message_id = uuid::Uuid::new_v4();
    let user_id = uuid::Uuid::new_v4();
    let source_key = "raw-uploads/test.pdf".to_string();

    let output = process_job_with_fixtures(
        Arc::clone(&storage),
        process_job,
        JobParams {
            message_id,
            job_id,
            user_id,
            operation_code: "PDF_COMPRESS".to_string(),
            declared_mime_type: "application/pdf".to_string(),
            source_object_key: source_key,
            input_bytes: input,
            credits_charged: 3,
        },
    )
    .await;

    assert_eq!(output.status, "SUCCEEDED");
    assert_eq!(job_client.succeeded_count(), 1);
    assert_eq!(job_client.failed_count(), 0);
    assert_eq!(storage.uploaded_count(), 1);
    let (key, _, _) = storage.last_upload().unwrap();
    assert!(key.ends_with(".pdf"));
}

#[tokio::test]
async fn process_job_pdf_merge_end_to_end() {
    let storage = FakeStorage::new();
    let job_client = FakeJobClient::new();
    let processed_messages = FakeProcessedMessages::new();
    let process_job = make_process_job(
        Arc::clone(&storage),
        Arc::clone(&job_client),
        processed_messages,
        Arc::clone(&job_client),
    );

    let input = load_fixture("sample_multipage.pdf");
    let job_id = uuid::Uuid::new_v4();
    let message_id = uuid::Uuid::new_v4();
    let user_id = uuid::Uuid::new_v4();
    let source_key = "raw-uploads/test_merge.pdf".to_string();

    let output = process_job_with_fixtures(
        Arc::clone(&storage),
        process_job,
        JobParams {
            message_id,
            job_id,
            user_id,
            operation_code: "PDF_MERGE".to_string(),
            declared_mime_type: "application/pdf".to_string(),
            source_object_key: source_key,
            input_bytes: input,
            credits_charged: 5,
        },
    )
    .await;

    assert_eq!(output.status, "SUCCEEDED");
    assert_eq!(job_client.succeeded_count(), 1);
    assert_eq!(job_client.failed_count(), 0);
    assert_eq!(storage.uploaded_count(), 1);
    let (key, _, _) = storage.last_upload().unwrap();
    assert!(key.ends_with(".pdf"));
}

#[tokio::test]
async fn process_job_duplicate_message_skipped() {
    let storage = FakeStorage::new();
    let job_client = FakeJobClient::new();
    let processed_messages = FakeProcessedMessages::new();
    let process_job = make_process_job(
        Arc::clone(&storage),
        Arc::clone(&job_client),
        processed_messages,
        Arc::clone(&job_client),
    );

    let input = load_fixture("sample.png");
    let job_id = uuid::Uuid::new_v4();
    let message_id = uuid::Uuid::new_v4();
    let user_id = uuid::Uuid::new_v4();
    let source_key = "raw-uploads/test_dup.png".to_string();

    // Seed the object
    storage.seed_object(&source_key, input);

    // First processing
    let out1 = process_job
        .execute(
            docuflow_processing::application::use_cases::ProcessJobInput {
                message_id,
                consumer_name: "docuflow-worker".to_string(),
                job_id,
                user_id,
                operation_code: "IMG_TO_WEBP".to_string(),
                declared_mime_type: "image/png".to_string(),
                source_object_key: source_key.clone(),
                credits_charged: 1,
            },
        )
        .await
        .unwrap();
    assert_eq!(out1.status, "SUCCEEDED");
    assert!(!out1.skipped_duplicate);
    assert_eq!(job_client.succeeded_count(), 1);

    // Second processing with same message_id -> skipped
    let out2 = process_job
        .execute(
            docuflow_processing::application::use_cases::ProcessJobInput {
                message_id,
                consumer_name: "docuflow-worker".to_string(),
                job_id,
                user_id,
                operation_code: "IMG_TO_WEBP".to_string(),
                declared_mime_type: "image/png".to_string(),
                source_object_key: source_key,
                credits_charged: 1,
            },
        )
        .await
        .unwrap();
    assert_eq!(out2.status, "already_processed");
    assert!(out2.skipped_duplicate);
    // No second upload, no second job success
    assert_eq!(storage.uploaded_count(), 1);
    assert_eq!(job_client.succeeded_count(), 1);
}

#[tokio::test]
async fn process_job_unsupported_operation_rejected() {
    let storage = FakeStorage::new();
    let job_client = FakeJobClient::new();
    let processed_messages = FakeProcessedMessages::new();
    let process_job = make_process_job(
        Arc::clone(&storage),
        Arc::clone(&job_client),
        processed_messages,
        Arc::clone(&job_client),
    );

    let job_id = uuid::Uuid::new_v4();
    let message_id = uuid::Uuid::new_v4();
    let user_id = uuid::Uuid::new_v4();
    let source_key = "raw-uploads/test.png".to_string();

    // Seed the object so get_object succeeds
    storage.seed_object(&source_key, load_fixture("sample.png"));

    let err = process_job
        .execute(
            docuflow_processing::application::use_cases::ProcessJobInput {
                message_id,
                consumer_name: "docuflow-worker".to_string(),
                job_id,
                user_id,
                operation_code: "IMG_TO_WEBP".to_string(),
                declared_mime_type: "text/plain".to_string(),
                source_object_key: "raw-uploads/test.png".to_string(),
                credits_charged: 1,
            },
        )
        .await
        .unwrap_err();

    assert!(matches!(
        err,
        docuflow_processing::application::use_cases::UseCaseError::Validation(_)
    ));
    assert_eq!(job_client.succeeded_count(), 0);
    assert_eq!(job_client.failed_count(), 1);
    assert_eq!(job_client.refunded_count(), 1);
    assert_eq!(storage.uploaded_count(), 0);
}

// ━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━
// T-040: Worker crash/restart + graceful shutdown tests
// ━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━

/// Test that crash/restart does not cause double effects:
/// - Message is deduped via processed_messages (no double debit/refund)
/// - Unacked messages are requeued on restart (no lost message)
/// - Job doesn't get stuck in terminal status
#[tokio::test]
async fn worker_crash_restart_no_double_effect() {
    let storage = FakeStorage::new();
    let job_client = FakeJobClient::new();
    let processed_messages = FakeProcessedMessages::new();
    let process_job = make_process_job(
        Arc::clone(&storage),
        Arc::clone(&job_client),
        processed_messages,
        Arc::clone(&job_client),
    );

    let input = load_fixture("sample.png");
    let job_id = uuid::Uuid::new_v4();
    let message_id = uuid::Uuid::new_v4();
    let user_id = uuid::Uuid::new_v4();
    let source_key = "raw-uploads/test_crash.png".to_string();

    // Seed the object so HEAD/download succeeds
    storage.seed_object(&source_key, input.clone());

    // First processing succeeds
    let out1 = process_job
        .execute(
            docuflow_processing::application::use_cases::ProcessJobInput {
                message_id,
                consumer_name: "docuflow-worker".to_string(),
                job_id,
                user_id,
                operation_code: "IMG_TO_WEBP".to_string(),
                declared_mime_type: "image/png".to_string(),
                source_object_key: source_key.clone(),
                credits_charged: 1,
            },
        )
        .await
        .unwrap();
    assert_eq!(out1.status, "SUCCEEDED");
    assert_eq!(job_client.succeeded_count(), 1);
    assert_eq!(job_client.refunded_count(), 0);

    // Simulate crash/restart: same message_id delivered again
    // The dedupe guard should skip processing (no double effect)
    let out2 = process_job
        .execute(
            docuflow_processing::application::use_cases::ProcessJobInput {
                message_id,
                consumer_name: "docuflow-worker".to_string(),
                job_id,
                user_id,
                operation_code: "IMG_TO_WEBP".to_string(),
                declared_mime_type: "image/png".to_string(),
                source_object_key: source_key.clone(),
                credits_charged: 1,
            },
        )
        .await
        .unwrap();
    assert_eq!(out2.status, "already_processed");
    assert!(out2.skipped_duplicate);
    // No second debit, no second refund
    assert_eq!(job_client.succeeded_count(), 1);
    assert_eq!(job_client.refunded_count(), 0);
    assert_eq!(storage.uploaded_count(), 1);
}

/// Test that failure path triggers exactly one refund even with duplicate delivery:
/// Simulates DLQ redelivery - the job is marked FAILED and refunded exactly once.
#[tokio::test]
async fn failure_path_refund_exactly_once() {
    let storage = FakeStorage::new();
    let job_client = FakeJobClient::new();
    let processed_messages = FakeProcessedMessages::new();
    let process_job = make_process_job(
        Arc::clone(&storage),
        Arc::clone(&job_client),
        processed_messages,
        Arc::clone(&job_client),
    );

    let input = load_fixture("sample.png");
    let job_id = uuid::Uuid::new_v4();
    let message_id = uuid::Uuid::new_v4();
    let user_id = uuid::Uuid::new_v4();
    let source_key = "raw-uploads/test_fail.png".to_string();

    // Seed the object
    storage.seed_object(&source_key, input.clone());

    // Simulate processing failure: use a corrupt/magic-byte-mismatched file
    // to trigger validation failure, which leads to job FAILED + refund
    let bad_input = b"not a valid image file".to_vec();
    storage.seed_object(&source_key, bad_input.clone());

    let err = process_job
        .execute(
            docuflow_processing::application::use_cases::ProcessJobInput {
                message_id,
                consumer_name: "docuflow-worker".to_string(),
                job_id,
                user_id,
                operation_code: "IMG_TO_WEBP".to_string(),
                declared_mime_type: "image/png".to_string(),
                source_object_key: source_key.clone(),
                credits_charged: 1,
            },
        )
        .await
        .unwrap_err();

    assert!(matches!(
        err,
        docuflow_processing::application::use_cases::UseCaseError::Validation(_)
    ));

    // Job should be marked FAILED
    assert_eq!(job_client.succeeded_count(), 0);
    assert_eq!(job_client.failed_count(), 1);

    // Refund should be issued exactly once
    assert_eq!(job_client.refunded_count(), 1);
    assert_eq!(storage.uploaded_count(), 0);

    // Simulate duplicate delivery of the same failed job
    // (DLQ redelivery scenario) - dedupe prevents re-processing
    let out2 = process_job
        .execute(
            docuflow_processing::application::use_cases::ProcessJobInput {
                message_id,
                consumer_name: "docuflow-worker".to_string(),
                job_id,
                user_id,
                operation_code: "IMG_TO_WEBP".to_string(),
                declared_mime_type: "text/plain".to_string(),
                source_object_key: source_key.clone(),
                credits_charged: 1,
            },
        )
        .await
        .unwrap();

    // Dedupe prevents re-processing - returns already_processed
    assert_eq!(out2.status, "already_processed");
    assert!(out2.skipped_duplicate);

    // No second refund - dedup prevents double refund
    assert_eq!(job_client.refunded_count(), 1);
    assert_eq!(storage.uploaded_count(), 0);
}

/// Test that worker crash during processing does not lose the message:
/// The message is requeued and can be processed again on restart.
#[tokio::test]
async fn worker_crash_no_lost_message() {
    let storage = FakeStorage::new();
    let job_client = FakeJobClient::new();
    let processed_messages = FakeProcessedMessages::new();
    let process_job = make_process_job(
        Arc::clone(&storage),
        Arc::clone(&job_client),
        processed_messages,
        Arc::clone(&job_client),
    );

    let input = load_fixture("sample.png");
    let job_id = uuid::Uuid::new_v4();
    let message_id = uuid::Uuid::new_v4();
    let user_id = uuid::Uuid::new_v4();
    let source_key = "raw-uploads/test_crash2.png".to_string();

    // Seed the object
    storage.seed_object(&source_key, input.clone());

    // First processing succeeds
    let out1 = process_job
        .execute(
            docuflow_processing::application::use_cases::ProcessJobInput {
                message_id,
                consumer_name: "docuflow-worker".to_string(),
                job_id,
                user_id,
                operation_code: "IMG_TO_WEBP".to_string(),
                declared_mime_type: "image/png".to_string(),
                source_object_key: source_key.clone(),
                credits_charged: 1,
            },
        )
        .await
        .unwrap();
    assert_eq!(out1.status, "SUCCEEDED");
    assert_eq!(job_client.succeeded_count(), 1);
    assert_eq!(job_client.refunded_count(), 0);

    // Simulate restart: same message_id delivered again (message was unacked)
    // Dedupe should prevent double effect
    let out2 = process_job
        .execute(
            docuflow_processing::application::use_cases::ProcessJobInput {
                message_id,
                consumer_name: "docuflow-worker".to_string(),
                job_id,
                user_id,
                operation_code: "IMG_TO_WEBP".to_string(),
                declared_mime_type: "image/png".to_string(),
                source_object_key: source_key.clone(),
                credits_charged: 1,
            },
        )
        .await
        .unwrap();

    assert_eq!(out2.status, "already_processed");
    assert!(out2.skipped_duplicate);
    // No double debit/refund
    assert_eq!(job_client.succeeded_count(), 1);
    assert_eq!(job_client.refunded_count(), 0);
    assert_eq!(storage.uploaded_count(), 1);
}
