// Rust guideline compliant 2026-12-23
//! The saved workflow script library plugin.
//!
//! Owns validation, project/user storage, dynamic command registration and
//! background run start; the engine plugin stays domain-only.

pub mod library;
pub mod plugin_shell;

#[cfg(test)]
mod tests;

pub use library::{PLUGIN_NAME, SERVICE_NAME};
