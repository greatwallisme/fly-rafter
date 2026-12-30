// Rust guideline compliant 2026-12-30
//! The `session_send_message` tool plugin (dsh
//! `packages/session/tool-session-control` 1:1): model-authored messages
//! to ordinary Sessions with runtime-owned sender attribution.
//!
//! The body resolves the target Agent (resuming a cold Session the way the
//! Web Session controller does), refuses self, archived and subagent-owned
//! targets, and steers the target's next-step inbox with the
//! `agent-message` relay source naming the calling Session.

pub mod execute;
pub mod export;
pub mod plugin_shell;
pub mod schema;
