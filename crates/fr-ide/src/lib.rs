//! `fr-ide` — IDE integration plugin (`VSCode` selection sensing).
//!
//! The `VSCode` extension hosts a loopback WebSocket server on `127.0.0.1:0`
//! and writes `~/.fly-rafter/ide/<port>.lock` (or `<FR_HOME>/ide/...`).
//! This plugin scans the lock directory, connects with the per-activation
//! auth token, caches the most recent `selection_changed` notification per
//! connection, and exposes the owned selection through the `ide` service.
//!
//! Ownership is evaluated per read against the session's live working
//! directory (queried through the `working-directory` service), so a
//! selection from another `VSCode` workspace never reaches this session's
//! pill, summary or prompt context.

pub mod client;
pub mod lock;
pub mod plugin_shell;
pub mod scope;
pub mod selection;

mod export;

#[cfg(test)]
mod tests;
