// Rust guideline compliant 2026-12-18
//! The webhook runtime plugin (dsh
//! `packages/experimental/webhook` 1:1, PRD 19.2 entry 139).
//!
//! [`runtime`] owns the rule registry, fire-and-forget dispatch, and the
//! Workspace-backed Session creation transaction; [`plugin_shell`] is the
//! thin dougong C-ABI shell over the `webhookRuntime` service face.

pub mod plugin_shell;
pub mod runtime;

#[cfg(test)]
mod tests;

// The dylib export table lives in its own module (the 18b CGU
// co-location finding): the version script promotes the export symbol to
// a GC root in every cdylib link, so its codegen unit must never share
// an object with generic monomorphizations a dependent crate's rlib link
// could pull.
mod export;
