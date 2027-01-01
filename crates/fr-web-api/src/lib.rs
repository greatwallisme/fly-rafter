// Rust guideline compliant 2026-11-23
//! M5 Web RPC adapter exact routes (appendix v3 §8.2/§8.3/§9.1 B-case row 4).
//!
//! W1-d lands the exact HTTP routes: `/api/file` (inline file/image reads with
//! the 400/403/404/413/499 status family), `/api/session.export` (the session
//! ZIP), and the five deliverables routes (fr's true "no native opener"
//! defaults). The RPC method registry (session/commands/goals/...) and the two
//! upload paths land with W2. The carrier (`fr-web`) owns every socket; this
//! crate maps one admitted request to one reply and never holds a connection.
//!
//! Layout: [`services`] is the cross-plugin seam the handlers read through,
//! [`bodies`] is the large-response cursor table, [`export`] builds the ZIP,
//! [`routes`] carries the pure byte semantics, [`session`] is the RPC namespace,
//! [`descriptors`] is the endpoint table the gateway validates against, and
//! [`plugin_shell`] is the C-ABI shell that registers the routes and dispatches
//! the faces.

pub mod aux_rpc;
pub mod bodies;
pub mod config_batch;
pub mod descriptors;
pub mod export;
pub mod interaction;
pub mod mcp_manager;
pub mod models;
pub mod plugin_shell;
pub mod roster;
pub mod routes;
pub mod services;
pub mod session;
mod session_auto_resume;
pub mod session_status;
pub mod settings;
mod sidechat;
pub mod upload;
pub mod wire_link;
