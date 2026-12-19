// Rust guideline compliant 2026-12-19
//! Remote filesystem provider plugin over the shared SSH helper (dsh
//! `packages/ssh/fs-ssh` 1:1 behavioral port; PRD 19.2 entry 141).
//!
//! The `'fs-ssh'` service face is the fr structural carrier: the bundled
//! `fr-tools-builtin` fs domain delegates to it when its row selects the
//! SSH backend, because fr fuses local `ctx.fs` into the tools artifact.

pub mod service;

#[cfg(feature = "plugin")]
pub mod plugin_shell;

#[cfg(feature = "plugin")]
mod export;

pub use service::{FsSshService, SshRequester};
