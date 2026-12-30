// Rust guideline compliant 2026-12-30
//! The bundled `office` skill provider (dsh `@deepseek-ai/dsh-skill-office`
//! 1:1): one progressively loaded skill whose instructions cover Word,
//! `PowerPoint`, and `Excel` authoring plus the `document_*` tool workflow, with
//! the configured Python environment section appended.

mod export;
pub mod plugin_shell;

#[cfg(test)]
mod tests;
