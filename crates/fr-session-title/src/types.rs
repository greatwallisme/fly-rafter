//! Pure types of the title domain (the dsh `session-title/src/types.ts`
//! 1:1; the wire shapes are camelCase verbatim).

use serde::{Deserialize, Serialize};

/// Exact auxiliary model route that produced a title (the dsh
/// `SessionTitleModelIdentity`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ModelIdentity {
    /// Registered LLM provider route.
    pub provider: String,
    /// Provider model id.
    pub model: String,
}

/// Durable ownership record for an accepted session title (the dsh
/// `SessionTitleSource` tagged union, wire kinds verbatim).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum TitleSource {
    /// The built-in deterministic fallback.
    #[serde(rename = "fallback")]
    Fallback,
    /// A registered provider produced the title.
    #[serde(rename = "provider")]
    Provider {
        /// Registered title-provider identity.
        provider: String,
        /// Auxiliary LLM route, when generation used a model.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        model: Option<ModelIdentity>,
    },
    /// Explicit user rename: pins the title — automatic generation stops
    /// scheduling.
    #[serde(rename = "user")]
    User,
}

/// Payload of the log-only `session/title` event (the dsh
/// `SessionTitleEventData`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TitleEventData {
    /// Normalized non-empty title text.
    pub title: String,
    /// Exact human `user/message` seqs used to derive this title; empty
    /// for an explicit user rename.
    pub message_seqs: Vec<u64>,
    /// Whether the built-in fallback, a registered provider, or the user
    /// supplied the title.
    pub source: TitleSource,
}

/// Latest folded title plus the title event's durable envelope facts (the
/// dsh `SessionTitleSnapshot`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TitleSnapshot {
    /// Normalized non-empty title text.
    pub title: String,
    /// Exact human `user/message` seqs used to derive this title.
    pub message_seqs: Vec<u64>,
    /// Whether the built-in fallback, a registered provider, or the user
    /// supplied the title.
    pub source: TitleSource,
    /// Seq of the latest `session/title` event.
    pub event_seq: u64,
    /// Timestamp of the latest `session/title` event.
    pub updated_at: u64,
}

/// One eligible human text message exposed to title providers (the dsh
/// `SessionTitleUserMessage`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct UserMessage {
    /// Source `user/message` event seq.
    pub seq: u64,
    /// Exact concatenated text-block content.
    pub text: String,
}

/// Eligible title input stored as a bounded aggregate (the dsh
/// `TitleInputState`, projection stateVersion 3).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct TitleInputState {
    /// The oldest eligible message, or null before any.
    pub first: Option<UserMessage>,
    /// Total eligible messages folded so far.
    pub count: u64,
    /// Seq of the newest eligible message, or null before any.
    pub last_seq: Option<u64>,
}

/// Payload of the log-only `session/title-llm-request` event (the dsh
/// `SessionTitleLlmRequestEventData`; the record body is assembled by the
/// execution library).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TitleLlmRequestEventData {
    /// Registered title-provider identity responsible for the request.
    pub title_provider: String,
    /// Exact human `user/message` seqs represented in `messages`.
    pub message_seqs: Vec<u64>,
    /// Exact auxiliary LLM route.
    pub route: ModelIdentity,
}
