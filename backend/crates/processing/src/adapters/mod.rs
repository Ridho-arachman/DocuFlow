//! Processing adapters: SQLx, S3, HTTP, RabbitMQ consumer.
//! Translation only — no business rules (CODE_STYLE.md §2).

pub mod job_client;
pub mod rabbitmq_consumer;
pub mod s3_client;
pub mod sqlx_processed_messages;

pub use job_client::JobClient;
pub use rabbitmq_consumer::ProcessingConsumer;
pub use s3_client::S3ObjectStorage;
pub use sqlx_processed_messages::SqlxProcessedMessages;
