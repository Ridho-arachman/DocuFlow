//! Job status state machine — pure domain rules, zero I/O, zero framework imports.
//!
//! Implements the saga-aware state machine from [DATABASE.md §4]:
//!
//! ```text
//! CREATED → UPLOAD_PENDING → UPLOADED → DEBITING → QUEUED → PROCESSING → SUCCEEDED
//!                 │              │          │  │       │          │
//!                 │              │          │  └───────┴──────────┴→ FAILED (+REFUND if debited)
//!                 │              │          └→ EXPIRED (upload window lapsed; no debit yet)
//!                 └──────────────┴→ CANCELLED (before debit; refund policy TBD — APP_FLOW §5)
//! ```
//!
//! Terminal states: `SUCCEEDED`, `FAILED`, `CANCELLED`, `EXPIRED`.
//! `DEBITING` is non-terminal and must be reconciled (ARCHITECTURE.md §5).

use serde::{Deserialize, Serialize};
use std::fmt;
use thiserror::Error;

/// Job lifecycle status (DATABASE.md §4).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum JobStatus {
    Created,
    UploadPending,
    Uploaded,
    Debiting,
    Queued,
    Processing,
    Succeeded,
    Failed,
    Cancelled,
    Expired,
}

impl JobStatus {
    /// Database string representation.
    pub fn as_str(&self) -> &'static str {
        match self {
            JobStatus::Created => "CREATED",
            JobStatus::UploadPending => "UPLOAD_PENDING",
            JobStatus::Uploaded => "UPLOADED",
            JobStatus::Debiting => "DEBITING",
            JobStatus::Queued => "QUEUED",
            JobStatus::Processing => "PROCESSING",
            JobStatus::Succeeded => "SUCCEEDED",
            JobStatus::Failed => "FAILED",
            JobStatus::Cancelled => "CANCELLED",
            JobStatus::Expired => "EXPIRED",
        }
    }

    /// Parse from database string representation.
    pub fn from_code(s: &str) -> Option<Self> {
        match s {
            "CREATED" => Some(JobStatus::Created),
            "UPLOAD_PENDING" => Some(JobStatus::UploadPending),
            "UPLOADED" => Some(JobStatus::Uploaded),
            "DEBITING" => Some(JobStatus::Debiting),
            "QUEUED" => Some(JobStatus::Queued),
            "PROCESSING" => Some(JobStatus::Processing),
            "SUCCEEDED" => Some(JobStatus::Succeeded),
            "FAILED" => Some(JobStatus::Failed),
            "CANCELLED" => Some(JobStatus::Cancelled),
            "EXPIRED" => Some(JobStatus::Expired),
            _ => None,
        }
    }

    /// Whether this status is terminal (never returns to an active status
    /// without an explicit compensating operation — PRD §6.4).
    pub fn is_terminal(&self) -> bool {
        matches!(
            self,
            JobStatus::Succeeded | JobStatus::Failed | JobStatus::Cancelled | JobStatus::Expired
        )
    }
}

impl fmt::Display for JobStatus {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// Errors raised by the state machine.
#[derive(Debug, Error, PartialEq, Eq)]
pub enum StateMachineError {
    #[error("invalid transition from {from} to {to}")]
    InvalidTransition { from: JobStatus, to: JobStatus },
    #[error("cannot transition out of terminal state {0}")]
    FromTerminal(JobStatus),
}

/// The state machine: validates whether a transition `from` → `to` is allowed.
#[derive(Debug, Clone, Copy, Default)]
pub struct JobStatusMachine;

impl JobStatusMachine {
    /// Validate a status transition. Returns `Ok(to)` when allowed,
    /// `Err(StateMachineError)` otherwise.
    pub fn transition(
        &self,
        from: JobStatus,
        to: JobStatus,
    ) -> Result<JobStatus, StateMachineError> {
        if from.is_terminal() {
            return Err(StateMachineError::FromTerminal(from));
        }
        if !Self::allowed(from, to) {
            return Err(StateMachineError::InvalidTransition { from, to });
        }
        Ok(to)
    }

    /// Whether `from` → `to` is a valid edge in the state machine.
    pub fn allowed(from: JobStatus, to: JobStatus) -> bool {
        match from {
            JobStatus::Created => matches!(to, JobStatus::UploadPending),
            JobStatus::UploadPending => {
                matches!(
                    to,
                    JobStatus::Uploaded | JobStatus::Cancelled | JobStatus::Expired
                )
            }
            JobStatus::Uploaded => matches!(to, JobStatus::Debiting | JobStatus::Cancelled),
            JobStatus::Debiting => matches!(to, JobStatus::Queued | JobStatus::Failed),
            JobStatus::Queued => matches!(to, JobStatus::Processing),
            JobStatus::Processing => matches!(to, JobStatus::Succeeded | JobStatus::Failed),
            JobStatus::Succeeded
            | JobStatus::Failed
            | JobStatus::Cancelled
            | JobStatus::Expired => false,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn machine() -> JobStatusMachine {
        JobStatusMachine
    }

    #[test]
    fn created_to_upload_pending_is_valid() {
        let m = machine();
        assert!(m
            .transition(JobStatus::Created, JobStatus::UploadPending)
            .is_ok());
    }

    #[test]
    fn upload_pending_to_uploaded_is_valid() {
        let m = machine();
        assert!(m
            .transition(JobStatus::UploadPending, JobStatus::Uploaded)
            .is_ok());
    }

    #[test]
    fn upload_pending_to_cancelled_is_valid() {
        let m = machine();
        assert!(m
            .transition(JobStatus::UploadPending, JobStatus::Cancelled)
            .is_ok());
    }

    #[test]
    fn upload_pending_to_expired_is_valid() {
        let m = machine();
        assert!(m
            .transition(JobStatus::UploadPending, JobStatus::Expired)
            .is_ok());
    }

    #[test]
    fn uploaded_to_debiting_is_valid() {
        let m = machine();
        assert!(m
            .transition(JobStatus::Uploaded, JobStatus::Debiting)
            .is_ok());
    }

    #[test]
    fn uploaded_to_cancelled_is_valid() {
        let m = machine();
        assert!(m
            .transition(JobStatus::Uploaded, JobStatus::Cancelled)
            .is_ok());
    }

    #[test]
    fn debiting_to_queued_is_valid() {
        let m = machine();
        assert!(m.transition(JobStatus::Debiting, JobStatus::Queued).is_ok());
    }

    #[test]
    fn debiting_to_failed_is_valid() {
        let m = machine();
        assert!(m.transition(JobStatus::Debiting, JobStatus::Failed).is_ok());
    }

    #[test]
    fn queued_to_processing_is_valid() {
        let m = machine();
        assert!(m
            .transition(JobStatus::Queued, JobStatus::Processing)
            .is_ok());
    }

    #[test]
    fn processing_to_succeeded_is_valid() {
        let m = machine();
        assert!(m
            .transition(JobStatus::Processing, JobStatus::Succeeded)
            .is_ok());
    }

    #[test]
    fn processing_to_failed_is_valid() {
        let m = machine();
        assert!(m
            .transition(JobStatus::Processing, JobStatus::Failed)
            .is_ok());
    }

    // ━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━
    // Invalid transitions must be rejected
    // ━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━

    #[test]
    fn created_to_queued_is_rejected() {
        let m = machine();
        assert!(m.transition(JobStatus::Created, JobStatus::Queued).is_err());
    }

    #[test]
    fn upload_pending_to_debiting_is_rejected() {
        let m = machine();
        assert!(m
            .transition(JobStatus::UploadPending, JobStatus::Debiting)
            .is_err());
    }

    #[test]
    fn uploaded_to_processing_is_rejected() {
        let m = machine();
        assert!(m
            .transition(JobStatus::Uploaded, JobStatus::Processing)
            .is_err());
    }

    #[test]
    fn debiting_to_succeeded_is_rejected() {
        let m = machine();
        assert!(m
            .transition(JobStatus::Debiting, JobStatus::Succeeded)
            .is_err());
    }

    #[test]
    fn queued_to_succeeded_is_rejected() {
        let m = machine();
        assert!(m
            .transition(JobStatus::Queued, JobStatus::Succeeded)
            .is_err());
    }

    #[test]
    fn processing_to_queued_is_rejected() {
        let m = machine();
        assert!(m
            .transition(JobStatus::Processing, JobStatus::Queued)
            .is_err());
    }

    #[test]
    fn terminal_states_have_no_outgoing_transitions() {
        let m = machine();
        for terminal in [
            JobStatus::Succeeded,
            JobStatus::Failed,
            JobStatus::Cancelled,
            JobStatus::Expired,
        ] {
            for active in [
                JobStatus::Created,
                JobStatus::UploadPending,
                JobStatus::Uploaded,
                JobStatus::Debiting,
                JobStatus::Queued,
                JobStatus::Processing,
            ] {
                assert!(
                    m.transition(terminal, active).is_err(),
                    "{terminal:?} → {active:?} should be rejected"
                );
            }
        }
    }

    #[test]
    fn self_transition_is_rejected() {
        let m = machine();
        for status in [
            JobStatus::Created,
            JobStatus::UploadPending,
            JobStatus::Uploaded,
            JobStatus::Debiting,
            JobStatus::Queued,
            JobStatus::Processing,
            JobStatus::Succeeded,
            JobStatus::Failed,
            JobStatus::Cancelled,
            JobStatus::Expired,
        ] {
            assert!(
                m.transition(status, status).is_err(),
                "{status:?} → {status:?} should be rejected"
            );
        }
    }

    #[test]
    fn from_terminal_is_rejected_even_to_self() {
        let m = machine();
        assert!(m
            .transition(JobStatus::Succeeded, JobStatus::Succeeded)
            .is_err());
    }

    #[test]
    fn is_terminal_classification() {
        assert!(JobStatus::Succeeded.is_terminal());
        assert!(JobStatus::Failed.is_terminal());
        assert!(JobStatus::Cancelled.is_terminal());
        assert!(JobStatus::Expired.is_terminal());
        assert!(!JobStatus::Created.is_terminal());
        assert!(!JobStatus::UploadPending.is_terminal());
        assert!(!JobStatus::Uploaded.is_terminal());
        assert!(!JobStatus::Debiting.is_terminal());
        assert!(!JobStatus::Queued.is_terminal());
        assert!(!JobStatus::Processing.is_terminal());
    }

    #[test]
    fn as_str_and_from_code_roundtrip() {
        for status in [
            JobStatus::Created,
            JobStatus::UploadPending,
            JobStatus::Uploaded,
            JobStatus::Debiting,
            JobStatus::Queued,
            JobStatus::Processing,
            JobStatus::Succeeded,
            JobStatus::Failed,
            JobStatus::Cancelled,
            JobStatus::Expired,
        ] {
            assert_eq!(
                JobStatus::from_code(status.as_str()).unwrap(),
                status,
                "roundtrip failed for {status:?}"
            );
        }
        assert_eq!(JobStatus::from_code("BOGUS"), None);
    }
}
