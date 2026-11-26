// Rust guideline compliant 2026-11-26
//! M5 workspace + workspaceFiles: CRUD/follow and scoped file reads (appendix v3 §8.5/§9.1).
//!
//! The domain (W4-a): the durable workspace registry over the
//! fr-storage `workspace` domain (global state + one `workspaces`
//! table), the canonical-path uniqueness canon, the header-validated
//! session membership, the cold-start bootstrap, and the follow feed
//! (watermark-ordered increment frames drained by the adapter-poll
//! tail). The wire shell lives in [`plugin_shell`].

pub mod domain;
pub mod instant;
pub mod plugin_shell;
pub mod registry;
pub mod seams;

#[cfg(test)]
mod support;
#[cfg(test)]
mod tests;
