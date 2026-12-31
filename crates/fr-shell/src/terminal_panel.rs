// Rust guideline compliant 2026-12-31
//! The `terminal-panel` backend implementation (dsh
//! `@deepseek-ai/dsh-terminal-panel` backend and configuration).
//!
//! The dsh plugin registers this backend through `ctx.terminals`; the fr
//! artifact crosses the same seam through the `terminals` service and
//! keeps the backend next to the registry/browser that own the PTY
//! sessions.

pub mod backend;
pub mod config;
pub mod session;

pub(crate) use backend::PanelTerminalBackend;
pub use config::PanelConfig;

#[cfg(test)]
mod tests;
