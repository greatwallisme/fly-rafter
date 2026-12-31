//! The ACP server entry (the dsh `packages/acp/acp` port): ACP v1 over
//! newline-delimited JSON-RPC on stdio, one connection serving many
//! persistent sessions in parallel.
//!
//! The crate owns the protocol engine (first-packet initialize gate,
//! frame classification, the error-code family, `$/cancel_request`), the
//! session lifecycle (new/list/resume/close/prompt/cancel), model
//! control over the live provider catalog, session-scoped MCP mounting,
//! prompt/assistant image admission through the attachment store, and
//! the approval bridge that answers tool permission asks through
//! `session/request_permission`.
//!
//! The wire vocabulary is the shared `fr_wire::acp` module; every other
//! cross-plugin need rides the service faces (`agent`, `llm`,
//! `session-persistence`, `session-projections`, `subagents`,
//! `attachments`, `approval`, `token-meter`, `mcp`, `fs`).

pub mod codec;
pub mod config;
pub mod content;
pub mod engine;
pub mod error;
pub mod link;
pub mod mcp;
pub mod model_control;
pub mod plugin_shell;
pub mod server;
pub mod session;
pub mod updates;
pub mod wire;

/// Poison-tolerant lock helpers (one definition in `fr-wire`; the two
/// entry crates used to carry byte-identical private copies).
pub use fr_wire::sync;

mod export;
