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
//! The crate lands in slices within Phase 20; this root documents the
//! final module layout.

pub mod admission;
pub mod bridge_text;
pub mod config;
pub mod connection;
pub mod diagnostics;
pub mod naming;
pub mod plugin_shell;
pub mod protocol;
pub mod wire;

mod export;
