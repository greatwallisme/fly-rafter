// Rust guideline compliant 2026-12-30
//! The `latest-reminder` plugin (dsh
//! `@deepseek-ai/dsh-latest-reminder` 1:1): each step that admits a
//! person's message appends one durable, source-attributed
//! `<system-reminder>` line with the date, weekday, platform and language.

pub mod domain;
pub mod export;
pub mod plugin_shell;
