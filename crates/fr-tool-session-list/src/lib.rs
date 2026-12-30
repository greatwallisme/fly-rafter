// Rust guideline compliant 2026-12-30
//! The `list_workspace` / `list_session` tool plugin (dsh
//! `packages/session-query/tool-session-list` 1:1): opt-in read-only
//! Workspace and Session metadata tools.
//!
//! The bodies compose the existing fr services (`workspace` baseline,
//! `session-persistence` header listing, `agent` liveness, the projection
//! registry for live metadata, and the projection cache for cold
//! metadata); the plugin shell serves the execute/render/presentCall
//! endpoints on its own face and registers the two rows with the tools
//! fabric.

pub mod execute;
pub mod export;
pub mod instant;
pub mod plugin_shell;
pub mod schema;
