//! The SDK server entry (the dsh `packages/sdk` server port): the
//! protocol-as-contract runtime face over newline-delimited JSON-RPC 2.0
//! on stdio — one connection serving many persistent sessions in
//! parallel.
//!
//! The crate owns the protocol engine (the dsh transport frame rules:
//! malformed lines ignored, handler failures `-32603`, bidirectional
//! server-to-client request correlation), the session lifecycle
//! (initialize route validation, lazy session creation with
//! concurrent-creation dedup, overlapping prompts queueing, the
//! descendant-covering wait), the approval/question answerer bridge,
//! the notification bridge (verbatim session events, status flips,
//! subagent started/finished edges with the dsh status mapping), and
//! the process-level single-flight shutdown.
//!
//! The wire vocabulary is the dsh SDK protocol verbatim (PRD 18.4);
//! every cross-plugin need rides the service faces (`agent`,
//! `working-directory`, `attachments`, `llm`, `subagents`).

pub mod answerer;
pub mod codec;
pub mod config;
pub mod content;
pub mod engine;
pub mod instant;
pub mod link;
pub mod notify;
pub mod outbound;
pub mod plugin_shell;
pub mod presets;
pub mod query;
pub mod server;
pub mod session;
pub mod wire;

/// Poison-tolerant lock helpers (one definition in `fr-wire`; the two
/// entry crates used to carry byte-identical private copies).
pub use fr_wire::sync;

mod export;
