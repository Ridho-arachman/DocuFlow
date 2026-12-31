//! Job domain entity and operation codes. Pure domain rules, zero I/O, zero
//! framework imports (CODE_STYLE.md §2).

use serde::{Deserialize, Serialize};
use uuid::Uuid;

use super::job_status::JobStatus;

/// Supported processing operations (PRD §4.1).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum OperationCode {
    ImgToWebp,
    ImgResize,
    PdfCompress,
    PdfMerge,
}

impl OperationCode {
    pub fn as_str(&self) -> &'static str {
        match self {
            OperationCode::ImgToWebp => "IMG_TO_WEBP",
            OperationCode::ImgResize => "IMG_RESIZE",
            OperationCode::PdfCompress => "PDF_COMPRESS",
            OperationCode::PdfMerge => "PDF_MERGE",
        }
    }

    pub fn from_code(s: &str) -> Option<Self> {
        match s {
            "IMG_TO_WEBP" => Some(OperationCode::ImgToWebp),
            "IMG_RESIZE" => Some(OperationCode::ImgResize),
            "PDF_COMPRESS" => Some(OperationCode::PdfCompress),
            "PDF_MERGE" => Some(OperationCode::PdfMerge),
            _ => None,
        }
    }

    /// Default credit cost (MVP tariff, PRD §4.1). Authoritative tariffs are
    /// read from the wallet service at init time; this is a fallback/domain
    /// reference only.
    pub fn default_cost(&self) -> i64 {
        match self {
            OperationCode::ImgToWebp => 1,
            OperationCode::ImgResize => 1,
            OperationCode::PdfCompress => 3,
            OperationCode::PdfMerge => 5,
        }
    }
}

/// Job aggregate root. Encapsulates lifecycle fields; status transitions are
/// validated by `JobStatusMachine` (DATABASE.md §4).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Job {
    pub id: Uuid,
    pub user_id: Uuid,
    pub operation_code: String,
    pub status: JobStatus,
    pub source_object_key: String,
    pub result_object_key: Option<String>,
    pub input_size_bytes: i64,
    pub credits_charged: i64,
    pub failure_code: Option<String>,
    pub created_at: chrono::DateTime<chrono::Utc>,
    pub updated_at: chrono::DateTime<chrono::Utc>,
    pub completed_at: Option<chrono::DateTime<chrono::Utc>>,
}

impl Job {
    pub fn new(
        id: Uuid,
        user_id: Uuid,
        operation_code: &str,
        source_object_key: String,
        input_size_bytes: i64,
        credits_charged: i64,
        now: chrono::DateTime<chrono::Utc>,
    ) -> Self {
        Self {
            id,
            user_id,
            operation_code: operation_code.to_string(),
            status: JobStatus::UploadPending,
            source_object_key,
            result_object_key: None,
            input_size_bytes,
            credits_charged,
            failure_code: None,
            created_at: now,
            updated_at: now,
            completed_at: None,
        }
    }

    /// Whether the job is in a terminal state.
    pub fn is_terminal(&self) -> bool {
        self.status.is_terminal()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::Utc;

    #[test]
    fn operation_code_as_str_roundtrip() {
        for (code, expected) in [
            (OperationCode::ImgToWebp, "IMG_TO_WEBP"),
            (OperationCode::ImgResize, "IMG_RESIZE"),
            (OperationCode::PdfCompress, "PDF_COMPRESS"),
            (OperationCode::PdfMerge, "PDF_MERGE"),
        ] {
            assert_eq!(code.as_str(), expected);
            assert_eq!(OperationCode::from_code(expected).unwrap(), code);
        }
        assert_eq!(OperationCode::from_code("BOGUS"), None);
    }

    #[test]
    fn default_costs_match_prd() {
        assert_eq!(OperationCode::ImgToWebp.default_cost(), 1);
        assert_eq!(OperationCode::ImgResize.default_cost(), 1);
        assert_eq!(OperationCode::PdfCompress.default_cost(), 3);
        assert_eq!(OperationCode::PdfMerge.default_cost(), 5);
    }

    #[test]
    fn job_new_is_upload_pending() {
        let now = Utc::now();
        let job = Job::new(
            Uuid::new_v4(),
            Uuid::new_v4(),
            "PDF_COMPRESS",
            "raw-uploads/key".to_string(),
            10_000,
            3,
            now,
        );
        assert_eq!(job.status, JobStatus::UploadPending);
        assert!(!job.is_terminal());
    }

    #[test]
    fn job_terminal_states() {
        let mut job = Job::new(
            Uuid::new_v4(),
            Uuid::new_v4(),
            "IMG_TO_WEBP",
            "k".to_string(),
            0,
            1,
            Utc::now(),
        );
        job.status = JobStatus::Succeeded;
        assert!(job.is_terminal());
        job.status = JobStatus::Failed;
        assert!(job.is_terminal());
        job.status = JobStatus::Processing;
        assert!(!job.is_terminal());
    }
}
