// Rust guideline compliant 2026-12-30
//! The `auxiliaryModel` service plugin (dsh `@deepseek-ai/dsh-auxiliary-model`
//! 1:1): one shared auxiliary model, per-task preference rows, and the slot
//! resolution that selects each auxiliary task's route and reasoning effort.

pub mod config;
pub mod core;
pub mod export;
pub mod plugin_shell;
