// Rust guideline compliant 2026-11-10
//! The MCP connection core (dsh `mcp-client` protocol, transport,
//! configuration, and connection driver), shared by the per-server
//! connection plugin (`fr-mcp`) and the runtime mount manager
//! (`fr-mcp-mount`).
//!
//! 2026-11-10 Q11A user ruling: the ACP runtime mount face needs the same
//! connection machinery as the loader-row connection plugin, so the core
//! lives in one plain rlib and both plugin artifacts depend on it. The
//! crate carries no kernel types; the plugin shells implement the
//! [`connection::ConnSeams`] glue over their own outbound vtable.

pub mod admission;
pub mod bridge_text;
pub mod config;
pub mod connection;
pub mod diagnostics;
pub mod naming;
pub mod protocol;
pub mod wire;
pub mod wire_seams;
