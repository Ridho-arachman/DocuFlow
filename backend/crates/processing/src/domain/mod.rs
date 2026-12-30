//! Pure domain rules for processing: operation codes, result types, file validation.
//! Zero I/O, zero framework imports (CODE_STYLE.md §2).

pub mod validation;

use serde::{Deserialize, Serialize};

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

    /// Default credit cost (MVP tariff, PRD §4.1).
    pub fn default_cost(&self) -> i64 {
        match self {
            OperationCode::ImgToWebp => 1,
            OperationCode::ImgResize => 1,
            OperationCode::PdfCompress => 3,
            OperationCode::PdfMerge => 5,
        }
    }
}

/// Result of processing a job.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ProcessResult {
    pub operation_code: String,
    pub result_object_key: String,
    pub result_bytes: Vec<u8>,
    pub result_size_bytes: i64,
    pub result_mime_type: String,
}

#[cfg(test)]
mod tests {
    use super::*;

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
}
