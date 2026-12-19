// Rust guideline compliant 2026-12-19
//! Remote subprocess and terminal provider plugin over the shared SSH
//! helper (dsh `packages/ssh/subprocess-ssh` 1:1 behavioral port; PRD 19.2
//! entry 141).

pub mod service;

#[cfg(feature = "plugin")]
pub mod plugin_shell;

#[cfg(feature = "plugin")]
mod export;

pub use service::{SshProcessService, SshRequester, StreamPreparer, StreamReleaser};
