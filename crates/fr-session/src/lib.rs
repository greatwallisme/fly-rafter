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
pub mod log;
pub mod message_projection;
pub mod persist;
pub mod repair;
pub mod session;
pub mod store;
pub mod surface;
pub mod tool_history;
pub mod vocabulary;

#[cfg(test)]
mod tests_sources;
#[cfg(test)]
pub(crate) mod tests_support;

pub use admission::{is_plugin_record_type, validate_event_data};
pub use error::{AdmissionError, SessionError};
pub use log::SessionLog;
pub use message_projection::{
    IMAGE_OFFLOAD, MESSAGE_PROJECTION_EVENT_TYPES, MessageProjection, offload_message_images,
};
pub use session::derive_event_message_with;
pub use session::{
    CheckSessionLogResult, Session, SurfaceIntent, canonical_header, check_session_log,
    derive_event_message,
};
pub use store::{DetachHandle, SessionMeta, SessionStore, SubscriberId};
pub use surface::{SurfaceFoldResult, SurfaceReplacement, fold_surface, fold_surface_with};
pub use tool_history::ToolHistoryProjection;
pub use vocabulary::{EventVocabulary, refuse_unknown_required};

/// The shared read-path vocabulary aggregate (the persistence backend's
/// decode gate and the wire declare channel share one handle).
pub type SharedVocabulary = std::sync::Arc<std::sync::Mutex<EventVocabulary>>;

// Rust guideline compliant 2026-10-23
