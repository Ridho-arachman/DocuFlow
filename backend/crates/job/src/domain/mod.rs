//! Pure domain rules for job: entities, invariants, domain events.
//! Zero I/O, zero framework imports (CODE_STYLE.md §2).

pub mod job;
pub mod job_status;

pub use job::{Job, OperationCode};
pub use job_status::{JobStatus, JobStatusMachine, StateMachineError};
