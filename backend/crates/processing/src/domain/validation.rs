//! File validation domain rules: magic bytes, MIME allowlist, size/dimension caps.
//! Pure domain rules, zero I/O, zero framework imports (CODE_STYLE.md §2).
//!
//! Validation failure codes map to ERROR_STATES.md:
//! - UNSUPPORTED_CONTENT: magic bytes ≠ declared MIME, or format not in allowlist
//! - FILE_TOO_LARGE: size beyond per-job caps
//! - RESOURCE_LIMIT_EXCEEDED: dimensions/pages beyond per-job caps
//! - MIME_MISMATCH: declared MIME not in allowlist for operation

use serde::{Deserialize, Serialize};

// ━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━
// Configuration defaults (T-003 TBD → safe defaults, configurable)
// ━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━

/// Default max upload file size: 100 MB (PRD §9 TBD → config)
pub const DEFAULT_MAX_UPLOAD_BYTES: u64 = 100_000_000;

/// Default max image dimensions: 4096 × 4096 pixels
pub const DEFAULT_MAX_IMAGE_WIDTH: u32 = 4096;
pub const DEFAULT_MAX_IMAGE_HEIGHT: u32 = 4096;

/// Default max PDF pages: 100
pub const DEFAULT_MAX_PDF_PAGES: u32 = 100;

// ━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━
// Allowed MIME types per operation (PRD §4.1)
// ━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━

/// Allowed input MIME types for image operations (PNG/JPG).
pub const IMAGE_ALLOWLIST: &[&str] = &["image/png", "image/jpeg", "image/jpg"];

/// Allowed input MIME types for PDF operations.
pub const PDF_ALLOWLIST: &[&str] = &["application/pdf"];

// ━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━
// Validation result
// ━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━

/// Validation failure codes mapped to ERROR_STATES.md.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum ValidationFailure {
    /// Magic bytes ≠ declared MIME, or format not in allowlist.
    UnsupportedContent,
    /// File size beyond per-job cap.
    FileTooLarge,
    /// Dimensions/pages beyond per-job cap.
    ResourceLimitExceeded,
    /// Declared MIME not in allowlist for operation.
    MimeMismatch,
}

impl std::fmt::Display for ValidationFailure {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            ValidationFailure::UnsupportedContent => write!(f, "UNSUPPORTED_CONTENT"),
            ValidationFailure::FileTooLarge => write!(f, "FILE_TOO_LARGE"),
            ValidationFailure::ResourceLimitExceeded => write!(f, "RESOURCE_LIMIT_EXCEEDED"),
            ValidationFailure::MimeMismatch => write!(f, "MIME_MISMATCH"),
        }
    }
}

/// Configuration for file validation.
#[derive(Debug, Clone)]
pub struct ValidationConfig {
    pub max_upload_bytes: u64,
    pub max_image_width: u32,
    pub max_image_height: u32,
    pub max_pdf_pages: u32,
}

impl Default for ValidationConfig {
    fn default() -> Self {
        Self {
            max_upload_bytes: DEFAULT_MAX_UPLOAD_BYTES,
            max_image_width: DEFAULT_MAX_IMAGE_WIDTH,
            max_image_height: DEFAULT_MAX_IMAGE_HEIGHT,
            max_pdf_pages: DEFAULT_MAX_PDF_PAGES,
        }
    }
}

// ━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━
// Magic byte signatures
// ━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━

const PNG_SIGNATURE: &[u8] = &[0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a];
const JPEG_SIGNATURE: &[u8] = &[0xff, 0xd8, 0xff];
const PDF_SIGNATURE: &[u8] = b"%PDF-";

/// Detect MIME type from magic bytes.
fn detect_mime_from_magic_bytes(data: &[u8]) -> Option<&'static str> {
    if data.starts_with(PNG_SIGNATURE) {
        return Some("image/png");
    }
    if data.starts_with(JPEG_SIGNATURE) {
        return Some("image/jpeg");
    }
    if data.starts_with(PDF_SIGNATURE) {
        return Some("application/pdf");
    }
    None
}

/// Check if MIME type is in the allowlist.
fn is_mime_allowed(mime_type: &str, allowlist: &[&str]) -> bool {
    allowlist.contains(&mime_type)
}

// ━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━
// Validation
// ━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━

/// Validate an uploaded file: magic bytes, MIME allowlist, size, dimensions.
///
/// Returns `Ok(())` if the file passes all validation checks, or
/// `Err(ValidationFailure)` if any check fails.
pub fn validate_file(
    data: &[u8],
    declared_mime: &str,
    operation_code: &str,
    config: &ValidationConfig,
) -> Result<(), ValidationFailure> {
    // 1. Size check
    if data.len() as u64 > config.max_upload_bytes {
        return Err(ValidationFailure::FileTooLarge);
    }

    // 2. Detect MIME from magic bytes
    let detected_mime = detect_mime_from_magic_bytes(data);

    // 3. Magic bytes ≠ declared MIME → UNSUPPORTED_CONTENT
    let detected_mime_str = detected_mime.ok_or(ValidationFailure::UnsupportedContent)?;
    if detected_mime_str != declared_mime {
        return Err(ValidationFailure::UnsupportedContent);
    }

    // 4. Declared MIME not in allowlist for operation → MIME_MISMATCH or UNSUPPORTED_CONTENT
    let allowlist = match operation_code {
        "IMG_TO_WEBP" | "IMG_RESIZE" => IMAGE_ALLOWLIST,
        "PDF_COMPRESS" | "PDF_MERGE" => PDF_ALLOWLIST,
        _ => return Err(ValidationFailure::UnsupportedContent),
    };

    if !is_mime_allowed(declared_mime, allowlist) {
        return Err(ValidationFailure::MimeMismatch);
    }

    // 5. Dimension checks for images
    if matches!(operation_code, "IMG_TO_WEBP" | "IMG_RESIZE") {
        if let Some((width, height)) = detect_image_dimensions(data) {
            if width > config.max_image_width || height > config.max_image_height {
                return Err(ValidationFailure::ResourceLimitExceeded);
            }
        }
    }

    // 6. PDF page count check
    if matches!(operation_code, "PDF_COMPRESS" | "PDF_MERGE") {
        if let Some(page_count) = detect_pdf_page_count(data) {
            if page_count > config.max_pdf_pages {
                return Err(ValidationFailure::ResourceLimitExceeded);
            }
        }
    }

    Ok(())
}

/// Detect image dimensions from PNG or JPEG data.
fn detect_image_dimensions(data: &[u8]) -> Option<(u32, u32)> {
    if data.starts_with(PNG_SIGNATURE) && data.len() >= 26 {
        // PNG: width at bytes 16-19, height at bytes 20-23 (big-endian)
        let width = u32::from_be_bytes([data[16], data[17], data[18], data[19]]);
        let height = u32::from_be_bytes([data[20], data[21], data[22], data[23]]);
        return Some((width, height));
    }
    if data.starts_with(JPEG_SIGNATURE) {
        // JPEG: SOF0 marker 0xFFC0, then length, then precision, height, width.
        // Guard `i + 8 < data.len()` so `data[i + 5..=i + 8]` can never index
        // out of bounds — a crafted 4-byte JPEG must not panic the worker.
        let mut i = 2;
        while i + 8 < data.len() {
            if data[i] == 0xff && data[i + 1] == 0xc0 {
                // SOF0 found — i + 5..=i + 8 are in bounds by the loop guard above
                let height = u16::from_be_bytes([data[i + 5], data[i + 6]]) as u32;
                let width = u16::from_be_bytes([data[i + 7], data[i + 8]]) as u32;
                return Some((width, height));
            }
            i += 1;
        }
    }
    None
}

/// Detect PDF page count from PDF data.
fn detect_pdf_page_count(data: &[u8]) -> Option<u32> {
    // Simple heuristic: count occurrences of "/Type /Page" or "/Type /Pages"
    let text = std::str::from_utf8(data).ok()?;
    let count = text.matches("/Type /Page").count() as u32;
    if count > 0 {
        Some(count)
    } else {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn detect_mime_from_magic_bytes_png() {
        let data = [0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a];
        assert_eq!(detect_mime_from_magic_bytes(&data), Some("image/png"));
    }

    #[test]
    fn detect_mime_from_magic_bytes_jpeg() {
        let data = [0xff, 0xd8, 0xff, 0xe0];
        assert_eq!(detect_mime_from_magic_bytes(&data[..]), Some("image/jpeg"));
    }

    #[test]
    fn detect_mime_from_magic_bytes_pdf() {
        let data = b"%PDF-1.4";
        assert_eq!(
            detect_mime_from_magic_bytes(&data[..]),
            Some("application/pdf")
        );
    }

    #[test]
    fn detect_mime_from_magic_bytes_unknown() {
        let data = [0x00, 0x00, 0x00, 0x00];
        assert_eq!(detect_mime_from_magic_bytes(&data[..]), None);
    }

    #[test]
    fn detect_image_dimensions_4byte_jpeg_does_not_panic() {
        // Crafted 4-byte JPEG: magic bytes + SOF0 marker, truncated before
        // height/width bytes. Must return None, not panic (MEDIUM finding).
        let data = [0xff, 0xd8, 0xff, 0xc0];
        assert_eq!(detect_image_dimensions(&data), None);
    }

    #[test]
    fn detect_image_dimensions_truncated_sof0_returns_none() {
        // SOF0 marker present but cut before height/width bytes → None.
        let data = [0xff, 0xd8, 0xff, 0xc0, 0x00, 0x0b, 0x08];
        assert_eq!(detect_image_dimensions(&data), None);
    }

    #[test]
    fn detect_image_dimensions_valid_sof0_returns_dimensions() {
        // SOF0 at i=2: height from bytes[7,8]=16, width from bytes[9,10]=32.
        let data = [
            0xff, 0xd8, 0xff, 0xc0, 0x00, 0x0b, 0x08, 0x00, 0x10, 0x00, 0x20,
        ];
        assert_eq!(detect_image_dimensions(&data), Some((32, 16)));
    }

    #[test]
    fn validate_valid_png_passes() {
        let config = ValidationConfig::default();
        let data = [0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a];
        assert!(validate_file(&data[..], "image/png", "IMG_TO_WEBP", &config).is_ok());
    }

    #[test]
    fn validate_magic_bytes_mismatch_rejected() {
        let config = ValidationConfig::default();
        // PNG magic bytes but declared as JPEG
        let data = [0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a];
        assert_eq!(
            validate_file(&data, "image/jpeg", "IMG_TO_WEBP", &config),
            Err(ValidationFailure::UnsupportedContent)
        );
    }

    #[test]
    fn validate_mime_mismatch_rejected() {
        let config = ValidationConfig::default();
        // PNG data, declared as PNG but not in allowlist for PDF operation
        let data = [0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a];
        assert_eq!(
            validate_file(&data, "image/png", "PDF_COMPRESS", &config),
            Err(ValidationFailure::MimeMismatch)
        );
    }

    #[test]
    fn validate_oversize_rejected() {
        let config = ValidationConfig {
            max_upload_bytes: 100,
            ..Default::default()
        };
        let data = vec![0u8; 200];
        assert_eq!(
            validate_file(&data, "image/png", "IMG_TO_WEBP", &config),
            Err(ValidationFailure::FileTooLarge)
        );
    }

    #[test]
    fn validate_valid_pdf_passes() {
        let config = ValidationConfig::default();
        let data = b"%PDF-1.4\n1 0 obj\n<< /Type /Catalog >>\nendobj\n";
        assert!(validate_file(data, "application/pdf", "PDF_COMPRESS", &config).is_ok());
    }

    #[test]
    fn validate_unknown_operation_rejected() {
        let config = ValidationConfig::default();
        let data = [0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a];
        assert_eq!(
            validate_file(&data[..], "image/png", "UNKNOWN_OP", &config),
            Err(ValidationFailure::UnsupportedContent)
        );
    }
}
