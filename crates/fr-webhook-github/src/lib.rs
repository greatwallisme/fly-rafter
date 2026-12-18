// Rust guideline compliant 2026-12-18
//! The GitHub webhook adapter plugin (dsh
//! `packages/experimental/webhook-github` 1:1, PRD 19.2 entry 139).
//!
//! [`config`] validates the required plugin config; [`handler`] owns the
//! signed bounded HTTP contract; [`plugin_shell`] is the dougong C-ABI shell
//! that registers the exact route on `webServer` and serves its endpoint.

pub mod config;
pub mod handler;
pub mod plugin_shell;

#[cfg(test)]
mod tests;

// The dylib export table lives in its own module (the 18b CGU
// co-location finding).
mod export;
