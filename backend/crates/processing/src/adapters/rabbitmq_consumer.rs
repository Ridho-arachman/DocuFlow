//! RabbitMQ consumer for the processing worker.
//! Consumes `docuflow.job.main`, applies ProcessJob use case with retry/DLQ.

use crate::application::use_cases::{ProcessJobInput, ProcessJobUseCase};
use docuflow_common::adapters::rabbitmq::JobConsumer;
use futures::future::BoxFuture;
use lapin::Channel;
use std::sync::Arc;
use tracing::{error, info};
use uuid::Uuid;

/// Processing consumer: consume → dedupe → download → process → upload → status.
type JobMessageHandler =
    Box<dyn FnMut(serde_json::Value) -> BoxFuture<'static, Result<(), String>> + Send>;

pub struct ProcessingConsumer {
    consumer: JobConsumer<JobMessageHandler>,
}

impl ProcessingConsumer {
    pub fn new(channel: Channel, process_job: Arc<dyn ProcessJobUseCase>, prefetch: u16) -> Self {
        let handler = move |payload: serde_json::Value| {
            let process_job = Arc::clone(&process_job);
            Box::pin(async move {
                // Parse the job message payload.
                let job_id = payload
                    .get("job_id")
                    .and_then(|v| v.as_str())
                    .and_then(|s| Uuid::parse_str(s).ok())
                    .ok_or("missing job_id")?;
                let message_id = payload
                    .get("message_id")
                    .and_then(|v| v.as_str())
                    .and_then(|s| Uuid::parse_str(s).ok())
                    .ok_or("missing message_id")?;
                let consumer_name = payload
                    .get("consumer_name")
                    .and_then(|v| v.as_str())
                    .unwrap_or("docuflow-worker")
                    .to_string();
                let user_id = payload
                    .get("user_id")
                    .and_then(|v| v.as_str())
                    .and_then(|s| Uuid::parse_str(s).ok())
                    .ok_or("missing user_id")?;
                let operation_code = payload
                    .get("operation_code")
                    .and_then(|v| v.as_str())
                    .ok_or("missing operation_code")?
                    .to_string();
                let source_object_key = payload
                    .get("source_object_key")
                    .and_then(|v| v.as_str())
                    .ok_or("missing source_object_key")?
                    .to_string();
                let declared_mime_type = payload
                    .get("mime_type")
                    .and_then(|v| v.as_str())
                    .ok_or("missing mime_type")?
                    .to_string();
                let credits_charged: i64 = payload
                    .get("credits_charged")
                    .and_then(|v| v.as_i64())
                    .unwrap_or(0);

                let input = ProcessJobInput {
                    message_id,
                    consumer_name,
                    job_id,
                    user_id,
                    operation_code,
                    declared_mime_type,
                    credits_charged,
                    source_object_key,
                };

                // Run the process job use case.
                let result = process_job.execute(input).await;
                match result {
                    Ok(output) => {
                        if output.skipped_duplicate {
                            info!(target: "processing_consumer", job_id = %job_id, "duplicate message skipped");
                        } else {
                            info!(target: "processing_consumer", job_id = %job_id, status = %output.status, "job processed");
                        }
                        Ok(())
                    }
                    Err(e) => {
                        error!(target: "processing_consumer", job_id = %job_id, error = ?e, "job processing failed");
                        Err(format!("{e:?}"))
                    }
                }
            }) as BoxFuture<'static, Result<(), String>>
        };

        Self {
            consumer: JobConsumer::new(channel, Box::new(handler), prefetch),
        }
    }

    /// Start consuming. Blocks until the consumer stream ends.
    pub async fn run(&mut self) -> lapin::Result<()> {
        self.consumer.run().await
    }
}
