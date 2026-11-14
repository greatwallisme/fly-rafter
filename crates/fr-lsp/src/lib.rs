//! The `'lsp'` service (dsh `packages/lsp/lsp` 1:1): a provider registry
//! with all-or-nothing reservations, per-query selection by the file's
//! final extension, and dispatch to the selected provider's own face.
//!
//! Registrations are owned by the registering activation (ABI v8
//! `caller_activation`): the plugin shell releases an owner's reservations
//! when the kernel delivers the teardown `watch` record, and prunes dead
//! owners lazily through `activation_alive` for orphaned teardowns.

pub mod plugin_shell;
pub mod registry;

pub use registry::{LspFailure, LspRegistry, Route, final_extension};
