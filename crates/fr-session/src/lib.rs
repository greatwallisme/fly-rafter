//! The session log subsystem: append-side admission, the ordered surface
//! fold with its dual generation counters, derived LLM history, tool
//! history projection, and the event vocabulary aggregation (PRD 7).
//!
//! Wire shapes live in `fr-wire`; this crate owns every behavioral
//! invariant the dsh session package enforces on typed events.

pub mod admission;
pub mod closer_text;
pub mod diagnostics;
pub mod error;
pub mod fork;
pub mod message_projection;
pub mod persist;
pub mod plugin_shell;
pub mod repair;
pub mod service;
pub mod session;
pub mod store;
pub mod surface;
pub mod tool_history;
pub mod vocabulary;

#[cfg(test)]
pub(crate) mod tests_support;

pub use admission::{is_plugin_record_type, validate_event_data};
pub use error::{AdmissionError, SessionError};
pub use message_projection::{
    IMAGE_OFFLOAD, MESSAGE_PROJECTION_EVENT_TYPES, MessageProjection, offload_message_images,
};
pub use service::{
    METHOD_SESSION_APPEND, METHOD_SESSION_CREATE, METHOD_SESSION_DRAIN, METHOD_SESSION_FLUSH,
    METHOD_SESSION_FORK, METHOD_SESSION_FORK_SEED, METHOD_SESSION_RESTORE, METHOD_SESSION_RESUME,
    SessionService,
};
pub use session::derive_event_message_with;
pub use session::{Session, SurfaceIntent, canonical_header, derive_event_message};
pub use store::{DetachHandle, SessionMeta, SessionStore, SubscriberId};
pub use surface::{SurfaceFoldResult, SurfaceReplacement, fold_surface, fold_surface_with};
pub use tool_history::ToolHistoryProjection;
pub use vocabulary::{EventVocabulary, refuse_unknown_required};

// Rust guideline compliant 2026-10-23
