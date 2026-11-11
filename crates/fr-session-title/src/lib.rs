//! Log-backed session title service (dsh
//! `@deepseek-ai/dsh-session-title` parity, REQ-FR-SESSION-24).
//!
//! The service owns the deterministic fallback, the normalization caps,
//! the single-slot provider registration, rename pinning and refresh
//! unpinning, and the `title`/`titleInput` projections. The two durable
//! kinds (`session/title`, `session/title-llm-request`) activate through
//! the vocabulary declare; the v4 validator's reserved slots were already
//! in place (fr-session needs no change).

#[cfg(feature = "plugin-export")]
pub mod export;
pub mod normalize;
#[cfg(feature = "plugin-export")]
pub mod plugin_shell;
pub mod service;
pub mod types;

pub use normalize::{fallback_session_title, normalize_session_title, truncate_title_utf8};
pub use service::{
    Automatic, EventJob, ProviderEndpoint, Registration, ServiceConfig, TitleOpError, TitleSeams,
    TitleService, collect_session_title_messages, fold_session_title, fold_title_input,
    resolve_service_config, session_title_user_message_of,
};
pub use types::{
    ModelIdentity, TitleEventData, TitleInputState, TitleLlmRequestEventData, TitleSnapshot,
    TitleSource, UserMessage,
};
