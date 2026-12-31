//! Processing use cases and ports (traits). Owns the service-local transaction
//! boundary; no HTTP/queue types in signatures (CODE_STYLE.md §2).

pub mod ports;
pub mod use_cases;

pub use ports::{
    DomainError, JobFailed, JobStatusPort, JobSucceeded, ObjectStoragePort, ProcessedMessagesPort,
};
pub use use_cases::{ProcessJob, ProcessJobInput, ProcessJobOutput, ProcessJobUseCase};
