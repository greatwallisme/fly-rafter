// Rust guideline compliant 2026-12-30
//! Bounded, regular output-file reads (dsh `office-kit/src/output.ts`).

use std::io::Read as _;
use std::path::Path;

use crate::error::{OfficeKitError, OfficeKitErrorCode};

const PNG_SIGNATURE: [u8; 8] = [0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a];

/// Refuses missing, link-shaped, oversized, and truncated output files.
///
/// # Errors
///
/// `invalid-output` for a non-regular or changing file and
/// `output-too-large` above `limit`.
pub fn read_output(path: &Path, limit: u64) -> Result<Vec<u8>, OfficeKitError> {
    let link = std::fs::symlink_metadata(path).map_err(|error| {
        OfficeKitError::new(
            OfficeKitErrorCode::InvalidOutput,
            format!("The converter output could not be read: {error}"),
        )
    })?;
    if !link.is_file() {
        return Err(OfficeKitError::new(
            OfficeKitErrorCode::InvalidOutput,
            "The converter output is not a regular file.",
        ));
    }
    let mut options = std::fs::OpenOptions::new();
    options.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt as _;
        options.custom_flags(libc::O_NOFOLLOW);
    }
    let file = options.open(path).map_err(|error| {
        OfficeKitError::new(
            OfficeKitErrorCode::InvalidOutput,
            format!("The converter output could not be read: {error}"),
        )
    })?;
    let metadata = file.metadata().map_err(|error| {
        OfficeKitError::new(
            OfficeKitErrorCode::InvalidOutput,
            format!("The converter output could not be read: {error}"),
        )
    })?;
    if !metadata.is_file() {
        return Err(OfficeKitError::new(
            OfficeKitErrorCode::InvalidOutput,
            "The converter output is not a regular file.",
        ));
    }
    if metadata.len() > limit {
        return Err(OfficeKitError::new(
            OfficeKitErrorCode::OutputTooLarge,
            "The converter output exceeds its byte limit.",
        ));
    }
    let capacity = usize::try_from(metadata.len()).unwrap_or(usize::MAX);
    let mut bytes = Vec::with_capacity(capacity);
    let mut reader = file.take(limit.saturating_add(1));
    reader.read_to_end(&mut bytes).map_err(|error| {
        OfficeKitError::new(
            OfficeKitErrorCode::InvalidOutput,
            format!("The converter output could not be read: {error}"),
        )
    })?;
    if u64::try_from(bytes.len()).unwrap_or(u64::MAX) > limit {
        return Err(OfficeKitError::new(
            OfficeKitErrorCode::OutputTooLarge,
            "The converter output exceeds its byte limit.",
        ));
    }
    if bytes.len() != capacity {
        return Err(OfficeKitError::new(
            OfficeKitErrorCode::InvalidOutput,
            "The converter output changed while it was read.",
        ));
    }
    Ok(bytes)
}

/// Refuses missing, link-shaped, oversized, truncated, and non-PDF output.
///
/// # Errors
///
/// The same classification as [`read_output`] plus `invalid-output` for a
/// non-PDF or incomplete PDF.
pub fn read_pdf(path: &Path, limit: u64) -> Result<Vec<u8>, OfficeKitError> {
    let pdf = read_output(path, limit)?;
    let header_ok = pdf.len() >= 8
        && pdf.starts_with(b"%PDF-")
        && pdf.get(5).is_some_and(u8::is_ascii_digit)
        && pdf.get(6) == Some(&b'.')
        && pdf.get(7).is_some_and(u8::is_ascii_digit);
    let tail_start = pdf.len().saturating_sub(1024);
    let tail = String::from_utf8_lossy(&pdf[tail_start..]);
    if !header_ok || !tail.trim_end().ends_with("%%EOF") {
        return Err(OfficeKitError::new(
            OfficeKitErrorCode::InvalidOutput,
            "The converter did not produce a complete PDF.",
        ));
    }
    Ok(pdf)
}

/// Refuses missing, link-shaped, oversized, and non-PNG image output.
///
/// # Errors
///
/// The same classification as [`read_output`] plus `invalid-output` for a
/// non-PNG file.
pub fn read_png(path: &Path, limit: u64) -> Result<Vec<u8>, OfficeKitError> {
    let png = read_output(path, limit)?;
    if !png.starts_with(&PNG_SIGNATURE) {
        return Err(OfficeKitError::new(
            OfficeKitErrorCode::InvalidOutput,
            "The converter did not produce a PNG image.",
        ));
    }
    Ok(png)
}
