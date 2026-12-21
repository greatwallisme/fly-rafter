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
/// The provided service name.
pub const SERVICE_NAME: &str = "session-projection-cache";
/// The zero-I/O listing read (`{header, keys?}` → `{snapshot}`).
pub const METHOD_CACHED_SNAPSHOT: u32 = 0;
/// The predecessor title hint (`{header}` → `{snapshot}`).
pub const METHOD_CACHED_PREDECESSOR_TITLE: u32 = 1;
/// Hydration (`{id, header, inheritedEventCount, events}` → snapshot).
pub const METHOD_HYDRATE_PREPARED: u32 = 2;
/// The immediate durable checkpoint (`{id}` → `{ok}`).
pub const METHOD_WRITE: u32 = 3;
/// The cold-read seeding path (`{header, inheritedEventCount, events}`).
pub const METHOD_COLD_SNAPSHOT: u32 = 4;
/// The push-registrant seed rows (`{id, header, inheritedEventCount}`).
pub const METHOD_SEED: u32 = 5;
/// The shutdown flush (`{}` → `{written, failed}`): checkpoint every
/// session the activation has observed, before the plugin tree retires.
pub const METHOD_FLUSH_ALL: u32 = 6;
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
