// Rust guideline compliant 2026-12-19
//! Remote sandbox provider plugin over the shared SSH helper (dsh
//! `packages/ssh/sandbox-ssh` 1:1 behavioral port; PRD 19.2 entry 141).

pub mod service;

#[cfg(feature = "plugin")]
pub mod plugin_shell;

#[cfg(feature = "plugin")]
mod export;

pub use service::{SshRequester, SshSandboxService};
