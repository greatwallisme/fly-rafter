//! Persisted `SessionData` provider: in-memory Session logs stored through
//! the mounted persistence backend (dsh `session-data-persisted` parity).
//!
//! The crate owns the v4 JSONL+zstd physical layer (`persist`), the SQLite
//! event-row backend (`sqlite`), and the `PersistedSessionDataService` that
//! implements the `session-data` service contract over the selected backend.
//! The store plugin composes this provider in-process and exposes the wire
//! services.

pub use fr_session::persist;
pub mod backend;
pub mod provider;
pub mod sqlite;

pub use backend::{
    BackendConfig, BackendKind, PersistedBackend, PersistedHandle, RecoveryMode, Reservation,
    SqliteSettings, build_backend,
};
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

// Rust guideline compliant 2026-12-29
