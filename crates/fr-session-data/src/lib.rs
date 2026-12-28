//! Session data layer: the read-only and writable views of one Session's
//! header, inherited cut, and event log; the State Map of registered states;
//! the array-backed implementations; and the abstract `session-data` service
//! that creates and opens data (dsh `session-data` parity).
//!
//! This crate is a library, not a plugin: a persistence provider such as
//! `fr-session-data-persisted` implements [`SessionDataService`] and the
//! store plugin composes it.

pub mod array;
pub mod data;
pub mod error;
pub mod service;
pub mod state;

#[cfg(test)]
mod tests;

pub use array::{
    ArraySessionData, DataView, ReadonlyArraySessionData, append_inherited_seed_marker,
    needs_inherited_seed_marker,
};
pub use data::{
    BuildForkCreationResult, FnStateDefinition, ParentSource, ReadonlySessionData, SessionData,
    SessionDataCreateOptions, SessionDataId, SessionDataService, SessionForkMeta,
    SessionForkOptions, build_fork_creation, build_fork_creation_from_log,
};
pub use error::{
    SESSION_DATA_CORRUPT, SESSION_DATA_READONLY, SESSION_DATA_SERVICE_UNAVAILABLE,
    SESSION_FORK_INHERITED_COUNT_MISMATCH, SESSION_FORK_PREFIX_NOT_PERSISTED,
    SESSION_PERSISTENCE_NOT_FOUND, SESSION_STATE_INVALID_PERSISTED_FORM, SESSION_STATE_LOG_GAP,
    SESSION_STATE_UNREGISTERED, SESSION_STATE_VERSION_CONFLICT, SessionDataError,
};
pub use service::{ServiceLifetime, SessionDataServiceCore};
pub use state::{
    SessionStateDefinition, SessionStateEntry, SessionStateFailure, SessionStateHandle,
    SessionStateMeta, SessionStateRegistration, SessionStateRegistry, SessionStateSnapshot,
    SessionStoredStateRows, StoredStateRow,
};

// Rust guideline compliant 2026-12-28
