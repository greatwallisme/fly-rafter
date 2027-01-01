//! Shared wire shapes for the Fly Rafter plugin boundary (PRD 4.4/4.5).
//!
//! `fr-wire` is a host-independent shape library: every plugin artifact links
//! its own copy, payloads cross the dylib boundary as JSON bytes, and no
//! pointer or state crosses with them. Wire field names and values are
//! protocol-wire-verbatim to dsh and therefore exempt from the project naming
//! rule (`snake_case` identifiers, verbatim camelCase keys). Merge-extensible
//! dsh unions carry an `Other` fallback that retains unknown variants verbatim
//! so a log written by a newer writer round-trips.
//!
//! The crate is stateless by construction: shape definitions, the
//! service/event vocabulary, pure helpers (naming, decoding, the growable
//! reply-buffer constants and loop in [`outbound`]), and the inert vtable
//! used by tests. State belongs to a plugin — every artifact links its own
//! copy, so a "shared" static here would be one copy per artifact and would
//! silently disagree with its siblings.

#![forbid(unsafe_code)]

pub mod access;
pub mod acp;
pub mod base64;
pub mod call_config;
pub mod content;
pub mod context;
pub mod event;
pub mod header;
pub mod ids;
pub mod inbox;
pub mod mcp;
pub mod message;
pub mod outbound;
pub mod sdk;
pub mod services;
pub mod session_read;
pub mod session_search;
pub mod stream;
mod stream_de;
pub mod sync;
pub mod vtable;
pub mod web;
pub mod web_rpc;

pub use call_config::{
    AdapterDefaults, CallConfig, CallControls, Failure, FinishReason, ReplayEnvelope, ToolHistory,
    ToolHistoryUpdate, ToolSchema,
};
pub use content::{
    ContentBlock, FileAttachmentRef, ImageAttachmentRef, ImageMediaType, KnownContentBlock,
    OriginalDimensions, RawObject, TrueOnly,
};
pub use event::{
    AppendOp, CancelCause, EndSeedData, EnvironmentChangeData, EpochHeader, ReplaceOp, ReplaceTag,
    RequestContextData, RequestHeaderData, RequestHeaderReason, SessionEvent, SessionEventData,
    StepBoundsData, SurfaceOp, ToolCallData, ToolResultData, ToolResultError, TurnEndReason,
    TurnEndReasonKind, TurnStartData, UnknownEventData, event_type,
};
pub use header::{Origin, SessionHeader};
pub use ids::{
    AttachmentId, LlmAttemptId, MessageId, ProviderRequestId, ProviderTraceId, ReasoningEffortId,
    SAFE_INTEGER_MAX, SessionId, SessionLogOffset, SessionLogOffsetRangeError, SessionSeq,
    SessionSeqRangeError, ToolCallId,
};
pub use message::{
    ContextSnapshotSection, KnownMessage, KnownMessageSource, Message, MessageSource, ModelSource,
    Source, SystemPromptSectionState, SystemPromptSectionStatus, SystemPromptSource, ToolSource,
    UserSource,
};
pub use stream::{AssistantStreamRecord, KnownStreamChunk, PackedRun, StreamChunk};

#[cfg(test)]
mod tests_finish;

// Rust guideline compliant 2026-10-23
