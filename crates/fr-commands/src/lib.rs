// Rust guideline compliant 2026-11-09
//! The slash-command framework and its built-in commands (the dsh
//! `@deepseek-ai/dsh-commands` family port).
//!
//! The crate carries the parse/registration/execute domain, the five
//! built-in commands (`/goal`, `/compact`, `/feedback`, `/permission`,
//! `/plan`), the `commands` service face, and the C-ABI dylib shell.
//! Commands never reach the model; their lifecycle rides the log-only
//! `command/run`/`command/done` pair, and every domain effect is a
//! service call over the dynamic channel.

pub mod builtins;
pub mod execute;
pub mod parse;
pub mod plugin_shell;
pub mod registry;
pub mod service;
pub mod types;
