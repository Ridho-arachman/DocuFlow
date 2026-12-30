//! Shared transport adapters used by multiple services (e.g. object storage).
//! No business logic — infra clients only (ARCHITECTURE.md §2, CODE_STYLE §2).

pub mod s3;

pub use s3::{ObjectHead, ObjectStoragePort, S3Client, S3Config};
