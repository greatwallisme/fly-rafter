// Rust guideline compliant 2026-11-07
//! The MCP client plugin (dsh `mcp-client` 1:1; PRD Phase 20 decision
//! D1-1A: the per-server connection half of the two-crate MCP split).
//!
//! Each loader slot connects one configured MCP server (stdio or
//! Streamable HTTP), bridges its tools into the `tools` registry under
//! server-qualified public names, publishes the attributed server
//! instructions, and answers the resource requests its ownership of the
//! `mcp-resources/request` waterfall event routes here.
//!
//! The plugin injects five faces (`tools`, `system-prompt`,
//! `mcp-resources`, `attachments`, `llm`) and provides none; the
//! descriptor in [`plugin_shell`] is the authoritative list.

pub mod plugin_shell;

/// The shared MCP connection core (2026-11-10 Q11A: fr-mcp-core).
pub use fr_mcp_core::wire;

mod export;
