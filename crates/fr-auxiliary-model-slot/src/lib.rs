// Rust guideline compliant 2026-12-30
//! The `auxiliary-model-<task>` preference row plugin (dsh
//! `@deepseek-ai/dsh-auxiliary-model/slot`): one task's live model and
//! reasoning-effort preference registered with the `auxiliaryModel` service
//! for the lifetime of the row.

pub mod config;
pub mod export;
pub mod plugin_shell;
