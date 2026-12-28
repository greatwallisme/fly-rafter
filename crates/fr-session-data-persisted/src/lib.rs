//! Persisted `SessionData` provider: in-memory Session logs stored through the
//! mounted JSONL persistence backend (dsh `session-data-persisted` parity).
//!
//! The crate owns the v4 JSONL+zstd physical layer (`persist`) and the
//! `PersistedSessionDataService` that implements the `session-data` service
//! contract over it. The store plugin composes this provider in-process and
//! exposes the wire services.

pub use fr_session::persist;
pub mod provider;

pub use persist::{
    JsonlBackend, JsonlCompression, JsonlSessionHandle, PersistError, SESSION_FORMAT_VERSION,
    SessionAccess, SessionSnapshot,
};
pub use provider::{
    PersistedSessionData, PersistedSessionDataService, ReadonlyPersistedSessionData, ServiceHandle,
    SharedVocabulary,
};

#[cfg(test)]
mod tests;

// Rust guideline compliant 2026-12-28
