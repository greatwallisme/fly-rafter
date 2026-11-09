//! Durable projection checkpoint cache (dsh
//! `@deepseek-ai/dsh-session-projection-cache` parity).
//!
//! One record per session on the `session_projcache` storage domain holds
//! every registered projection unit's state at a logged watermark. The
//! cache is a fold shortcut, never an authority: a failed write only costs
//! a longer tail replay on the next cold read, and an identity or version
//! mismatch discards the record instead of migrating it.
//!
//! fr's projection registry is distributed (push registrants self-hold
//! state; fold registrants expose a pure endpoint), so the cache provides
//! the checkpoint rows and the push registrants own their tail replay
//! (REQ-FR-SESSION-23). `hydrate` advances fold units through their
//! endpoint; push units stay at the stored watermark.

pub mod config;
pub mod core;
mod identity;
#[cfg(feature = "plugin-export")]
pub mod plugin_shell;
#[cfg(feature = "plugin-export")]
pub mod worker;

pub use config::CacheConfig;
pub use core::{
    Cache, CheckpointRecord, DOMAIN, ProjectionsSeam, SessionSeam, SessionView, StorageSeam, TABLE,
};
pub use identity::CheckpointIdentity;
