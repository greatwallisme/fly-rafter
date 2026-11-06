// Rust guideline compliant 2026-11-07
//! The MCP resource hub plugin (dsh `mcp-resources` 1:1; PRD Phase 20
//! decision D1-1A: the singleton hub half of the two-crate MCP split).
//!
//! Connection plugins ([`fr-mcp`](../fr_mcp/index.html) per-server
//! instances) announce their servers over the `mcp-resources` service;
//! the hub owns the three shared resource tools
//! (`list_mcp_resources` / `read_mcp_resource` /
//! `list_mcp_resource_templates`), the verbatim
//! `mcp-resource-servers` prompt section, and the active-server-name
//! reservation that rejects duplicate live namespaces. Resource
//! requests route to the owning connection over the
//! `mcp-resources/request` waterfall bus event (the multi-instance
//! routing judgment: same-artifact connection slots cannot offer
//! per-instance services in one realm, so ownership routing rides the
//! documented waterfall continuation instead of a callback service).
//!
//! Kernel-family edge: the dylib export table lives in its own module
//! (the 18b CGU co-location finding); `plugin_shell` is the only
//! `dougong-abi` consumer; the rest of the crate stays a plain rlib.

pub mod core;
mod export;
pub mod outbound;
pub mod plugin_shell;
pub mod wire;

// Re-export the service face for consumers of this crate's rlib (the
// tools_client judgment: the vocabulary stays single-sourced in fr-wire,
// this crate owns the service).
pub use fr_wire::services::mcp_resources as face;
