// Rust guideline compliant 2026-11-23
//! M5 plugin inventory/manager: read-only assembly snapshot + patch/profile rows (appendix v3 §11.5/§9.1).
//!
//! The engine (`engine.rs`) composes the patch view and serves the
//! list/set faces plus the structured refusals; the plugin shell
//! (`plugin_shell.rs`) declares the two services and routes the wire
//! selectors onto it.

pub mod engine;
pub mod plugin_shell;
