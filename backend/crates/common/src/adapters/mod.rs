//! Shared transport adapters used by multiple services (e.g. object storage,
//! RabbitMQ topology).
//! No business logic — infra clients only (ARCHITECTURE.md §2, CODE_STYLE §2).

pub mod rabbitmq;
pub mod s3;

pub use rabbitmq::{declare_topology, publish_event, set_prefetch, RetryDecision};
pub use s3::{ObjectHead, ObjectStoragePort, S3Client, S3Config};
