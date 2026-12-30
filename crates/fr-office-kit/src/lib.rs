// Rust guideline compliant 2026-12-30
//! The shared Office conversion provider (dsh `@deepseek-ai/dsh-office-kit`
//! 1:1): bounded admission, content-addressed output reuse, a private
//! per-Session output store, and Poppler PDF rasterization.
//!
//! The `LibreOffice` engine is not distributed with Fly Rafter, so every
//! `LibreOffice` operation answers the dsh `unavailable` classification (the
//! same behavior dsh has when its Kit is absent); Poppler PDF rendering is
//! implemented over short-lived `pdfinfo`/`pdftoppm` processes.

mod config;
mod error;
mod export;
mod fs_seam;
mod kit;
mod output;
mod outputs;
mod plugin_shell;
mod poppler;
mod queue;
mod types;

pub use config::{Config, Renderers, output_path};
pub use error::{OfficeKitError, OfficeKitErrorCode, WireError};
pub use kit::{LIBREOFFICE_EDITOR_UNAVAILABLE, LIBREOFFICE_UNAVAILABLE, OfficeKit};
pub use output::{read_output, read_pdf, read_png};
pub use plugin_shell::ShellState;
pub use types::{
    DocumentRenderer, OfficeExtension, OfficeImage, OfficeImageResult, OfficeKitPriority,
    OfficeOperation, OfficeSource,
};

#[cfg(test)]
mod tests;
