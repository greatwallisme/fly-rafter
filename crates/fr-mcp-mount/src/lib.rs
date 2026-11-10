// Rust guideline compliant 2026-11-10
//! The MCP runtime mount manager (2026-11-10 Q11A user ruling): one
//! single-instance plugin provides the `mcp` face the ACP entry calls at
//! `session/new` and `session/close`, owning every session's dynamic
//! connections through the shared `fr-mcp-core` connection machinery.
//!
//! The per-server loader-row connection plugin (`fr-mcp`) keeps its
//! static configuration form; this manager is the runtime arm so both can
//! coexist without a descriptor-level provide conflict.

pub mod plugin_shell;
pub mod wire;

mod export;
