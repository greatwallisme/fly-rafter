// Rust guideline compliant 2026-12-30
//! The model-facing Office tools (dsh `@deepseek-ai/dsh-tool-document` 1:1):
//! `document_render`, `document_convert`, and `document_recalculate`,
//! declared for an Agent after a configured Office skill loads and kept
//! while its previous request header declares an Office tool.

mod activation;
mod config;
mod content;
mod error;
mod execute;
mod export;
mod formats;
mod plugin_shell;
mod schema;
mod seams;

pub use config::{Config, resolve_config};
pub use error::OFFICE_TOOL_ERROR_CODES;
pub use formats::{
    OfficeConvertArgs, OfficeFamily, OfficeOperationName, OfficeRecalculateArgs, OfficeRenderArgs,
    OfficeToolName, check_conversion_arguments, check_parameter_names, check_render_arguments,
    extension_of, input_family,
};

#[cfg(test)]
mod tests;
