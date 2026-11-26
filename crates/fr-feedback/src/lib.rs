// Rust guideline compliant 2026-11-23
//! M5 feedback: message list/put/delete + session record (appendix v3 §8.5/§9.1).
//!
//! The engine (`engine.rs`) folds the current feedback from the session
//! log and lands every mutation through the persistence faces; the
//! plugin shell (`plugin_shell.rs`) declares the two services and routes
//! the wire selectors onto it.

pub mod engine;
pub mod plugin_shell;
