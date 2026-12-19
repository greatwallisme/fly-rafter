// Rust guideline compliant 2026-12-19
//! The SSH connection plugin and shared wire runtime (dsh
//! `packages/ssh/ssh` 1:1; PRD 19.2 entry 141).
//!
//! The rlib face carries the deployment config validation, the versioned
//! helper RPC protocol, strict helper schemas, capability-authenticated
//! stream transport, the OpenSSH session core, and the synchronous service
//! bridge provider plugins use. The `plugin` feature (default) adds the
//! dylib export table providing the `'ssh'` service.

pub mod client;
pub mod config;
pub mod connection;
pub mod protocol;
pub mod schemas;
pub mod security;

#[cfg(feature = "plugin")]
pub mod plugin_shell;

#[cfg(feature = "plugin")]
mod export;

pub use config::{Config, HelperLaunch};
pub use connection::{Connection, StreamAddress};
pub use protocol::{CancelToken, RpcError, RpcPeer, SSH_PROTOCOL_VERSION};
