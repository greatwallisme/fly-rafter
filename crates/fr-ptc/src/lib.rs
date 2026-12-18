// Rust guideline compliant 2026-11-07
//! The PTC execution plugin (dsh `run_code` / `ptc-runtime-node` 1:1;
//! PRD 9.4, Phase 21 decisions D1=1A child-side strip and D2=2A PATH
//! executable resolution).
//!
//! One crate carries the whole transport: the host-side wire protocol
//! over a private node child process, the embedded child runtime assets
//! (a 1:1 hand port runnable under Node's native strip-only mode), the
//! reserved `run_code` tool definition and its sub-dispatch driver lane,
//! the `tools:sdk` / `tools:ptc-only` system-prompt sections, and the
//! deployment default table.
//!
//! The crate lands in slices within Phase 21; this root documents the
//! final module layout.

pub mod bindings;
pub mod bridge;
pub mod calls;
pub mod channel;
pub mod child;
pub mod config;
pub mod declarations;
pub mod diagnostics;
pub mod escalation;
pub mod json_text;
pub mod kernels;
pub mod lane;
pub mod ledger;
pub mod local;
pub mod outbound;
pub mod plugin_shell;
pub mod ptc_runtime;
pub mod runtime;
pub mod wire;

#[cfg(test)]
pub(crate) mod testutil;

mod export;
