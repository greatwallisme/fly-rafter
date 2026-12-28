//! The session store plugin: provides the `session-persistence` wire face
//! (the live `SessionStore` + persisted operations) and the `session-data`
//! State Map service over the `fr-session` library and the
//! `fr-session-data-persisted` provider.

pub mod plugin_shell;
pub mod service;

pub use service::{
    DATA_SERVICE_NAME, METHOD_DATA_CHECKPOINT, METHOD_DATA_DECODE_CHECKPOINT, METHOD_DATA_DESCRIBE,
    METHOD_DATA_EXPIRE, METHOD_DATA_GET_STATE, METHOD_DATA_GET_STATES, METHOD_DATA_HYDRATE,
    METHOD_DATA_INVALIDATE, METHOD_DATA_RESTORE_CHECKPOINT, METHOD_DATA_UPDATE_STATE,
    METHOD_SESSION_APPEND, METHOD_SESSION_CREATE, METHOD_SESSION_DRAIN, METHOD_SESSION_FLUSH,
    METHOD_SESSION_FORK, METHOD_SESSION_FORK_SEED, METHOD_SESSION_RESTORE, METHOD_SESSION_RESUME,
    SERVICE_NAME, SessionService,
};

// Rust guideline compliant 2026-12-28
