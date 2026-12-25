//! The session event envelope and its data variants (dsh `core/session`
//! types.ts verbatim wire shapes).
//!
//! The `type` key and the `data` object share one source: the envelope is
//! (de)serialized by hand so a known type and its data can never drift and
//! an unknown type is retained verbatim (`SessionEventData::Unknown`) —
//! matching the merge-extensible dsh log where plugin events and `plugin:`
//! records ride the same envelope.

use crate::call_config::{AdapterDefaults, CallConfig, Failure, SystemPromptUpdate, ToolSchema};
use crate::content::RawObject;
use crate::content::TrueOnly;
use crate::ids::{SessionId, SessionSeq, ToolCallId};
use crate::message::Message;
use crate::stream::AssistantStreamRecord;
use serde::de::Error as _;
use serde::ser::SerializeMap;
use serde::{Deserialize, Serialize};

/// Why a turn ended: a known reason, or a plugin-added reason retained
/// verbatim (merge-extensible).
///
/// The `kind` tag decides the branch: a reason whose kind names a known
/// variant but whose payload is malformed is an error, since demoting it to
/// `Other` would hide a corrupted log line behind an unknown-variant shape.
#[expect(
    clippy::derive_partial_eq_without_eq,
    reason = "the Other fallback embeds serde_json::Map (f64-containing Value), so Eq is not derivable"
)]
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(untagged)]
pub enum TurnEndReason {
    /// A known reason.
    Known(TurnEndReasonKind),
    /// An unknown reason, retained verbatim.
    Other(RawObject),
}

/// The `kind` tags [`TurnEndReasonKind`] recognizes.
const KNOWN_TURN_END_REASON_KINDS: &[&str] = &[
    "completed",
    "aborted",
    "blocked",
    "error",
    "max-tokens",
    "interrupted",
    "forked",
];

impl<'de> Deserialize<'de> for TurnEndReason {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let value = serde_json::Value::deserialize(deserializer)?;
        let kind = value.get("kind").and_then(serde_json::Value::as_str);
        if kind.is_some_and(|kind| KNOWN_TURN_END_REASON_KINDS.contains(&kind)) {
            let known = TurnEndReasonKind::deserialize(value).map_err(serde::de::Error::custom)?;
            return Ok(Self::Known(known));
        }
        match value {
            serde_json::Value::Object(map) => Ok(Self::Other(map)),
            other => Err(serde::de::Error::custom(format!(
                "a turn-end reason must be a JSON object, got {other}"
            ))),
        }
    }
}

/// Known turn-end reasons, tagged by the wire key `kind` (seven variants).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum TurnEndReasonKind {
    /// The turn completed.
    #[serde(rename = "completed")]
    Completed,
    /// A cancellation request interrupted the live turn.
    #[serde(rename = "aborted")]
    Aborted {
        /// Why the active driver was cancelled.
        reason: CancelCause,
    },
    /// The turn was blocked.
    #[serde(rename = "blocked")]
    Blocked,
    /// The turn failed with a structured failure.
    #[serde(rename = "error")]
    Error {
        /// The failure facts.
        error: Failure,
    },
    /// At least one step reached its output-token ceiling.
    #[serde(rename = "max-tokens")]
    MaxTokens,
    /// A crash-orphaned turn was closed after the fact by resume; the loop
    /// never emits this reason live.
    #[serde(rename = "interrupted")]
    Interrupted,
    /// Fork-seed construction closed a turn still open at the fork boundary;
    /// only fork seeds carry this reason.
    #[serde(rename = "forked")]
    Forked,
}

/// Why an active agent driver was cancelled, tagged by the wire key `kind`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum CancelCause {
    /// Cancelled by the user.
    #[serde(rename = "user")]
    User,
    /// Cancelled by the parent agent.
    #[serde(rename = "parent")]
    Parent,
    /// Cancelled by a hook.
    #[serde(rename = "hook")]
    Hook {
        /// The hook's cancellation reason.
        reason: String,
    },
    /// Cancelled because the owning context was disposed.
    #[serde(rename = "disposed")]
    Disposed,
}

/// Why a `request/header` snapshot was appended.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum RequestHeaderReason {
    /// The log's first header (a new conversation).
    #[serde(rename = "initial")]
    Initial,
    /// A loop instance's first request over a log that already has headers.
    #[serde(rename = "resume")]
    Resume,
    /// A later request used a different header.
    #[serde(rename = "change")]
    Change,
    /// An unchanged header began an explicitly distinct message series or
    /// followed a surface replacement.
    #[serde(rename = "series")]
    Series,
}

/// Canonical session-owner metadata header (logical `SessionHeader`); kept
/// outside the event log. The physical header line (delegationDepth always
/// present) is a persistence-layer shape.
///
/// Deserialization admits version 4 only: the field is always 4 today, and
/// a header carrying any other version is a foreign format the reader must
/// refuse rather than construct (the persistence layer's
/// `refuse_foreign_format_version` covers the physical path, this covers
/// every non-persisted entry face — foundation.md item 14, same admission
/// shape as the seq newtypes).
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SessionHeader {
    /// Logical format version (`SESSION_FORMAT_VERSION`, always 4 today).
    pub version: u64,
    /// The session's id, mirroring the session's single durable copy.
    pub id: SessionId,
    /// Non-negative safe-integer Unix epoch milliseconds at creation.
    pub created_at: i64,
    /// Absolute working directory the session was created in, if any.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cwd: Option<String>,
    /// The session this one was forked from (seed lineage), if any.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub parent_session: Option<SessionId>,
    /// Whether this session contains a fork-inherited event prefix.
    pub is_seeded: bool,
    /// Coarse product classification for a subagent child.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub origin: Option<Origin>,
    /// Delegation depth: absent (zero) at top level, parent depth + 1 for a
    /// subagent child; persisted so a recursion budget survives restart.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub delegation_depth: Option<u64>,
    /// Id of the agent preset this session's agent was composed from.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub agent_preset: Option<String>,
}

impl<'de> Deserialize<'de> for SessionHeader {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        #[derive(Deserialize)]
        #[serde(rename_all = "camelCase")]
        struct RawHeader {
            version: u64,
            id: SessionId,
            created_at: i64,
            #[serde(default)]
            cwd: Option<String>,
            #[serde(default)]
            parent_session: Option<SessionId>,
            is_seeded: bool,
            #[serde(default)]
            origin: Option<Origin>,
            #[serde(default)]
            delegation_depth: Option<u64>,
            #[serde(default)]
            agent_preset: Option<String>,
        }
        const CURRENT_FORMAT_VERSION: u64 = 4;
        let raw = RawHeader::deserialize(deserializer)?;
        if raw.version != CURRENT_FORMAT_VERSION {
            return Err(serde::de::Error::custom(format!(
                "unsupported session format version {} (this build reads version {CURRENT_FORMAT_VERSION})",
                raw.version
            )));
        }
        Ok(Self {
            version: raw.version,
            id: raw.id,
            created_at: raw.created_at,
            cwd: raw.cwd,
            parent_session: raw.parent_session,
            is_seeded: raw.is_seeded,
            origin: raw.origin,
            delegation_depth: raw.delegation_depth,
            agent_preset: raw.agent_preset,
        })
    }
}

/// Coarse product classification of a session's creation origin.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Origin {
    /// Created as a subagent child.
    #[serde(rename = "subagent")]
    Subagent,
}

/// Logged request state outside derived history: call config and tools.
///
/// The latest full `request/header` snapshot reconstructs the header;
/// canonical empty optional fields are absent, and a `system` key is
/// persistence-reserved (rejected at admission) because prompts are
/// `system/message` surface nodes.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct EpochHeader {
    /// The conversation's call configuration.
    pub config: CallConfig,
    /// Effective config fields materialized from the exact adapter.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub adapter_defaults: Option<AdapterDefaults>,
    /// Assembled tool schemas; absent for a tool-less request.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tools: Option<Vec<ToolSchema>>,
}

/// Route metadata for the next request, logged only when the route,
/// capacity, or system prompt update mode changes.
///
/// The canonical stored shape is flat (`{provider, model, contextWindow?,
/// systemPromptUpdate?}`; dsh `RequestContext`, `packages/core/session/src/
/// types.ts`). A retired fr writer nested the same document under a `context`
/// key; the hand-written `Deserialize` unwraps that legacy form for read-back
/// compatibility (new writes stay flat).
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RequestContextData {
    /// Registered provider route the metadata belongs to.
    pub provider: String,
    /// Provider-owned model id the metadata belongs to.
    pub model: String,
    /// Maximum combined request and response context in tokens, when advertised.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub context_window: Option<u64>,
    /// The route's mid-conversation system prompt handling, when declared.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub system_prompt_update: Option<SystemPromptUpdate>,
    /// Producer-added fields, retained verbatim.
    #[serde(flatten)]
    pub extra: RawObject,
}

impl<'de> Deserialize<'de> for RequestContextData {
    /// Decodes the flat canonical document, or the retired form that nested it
    /// under a `context` key (the pre-flat fr writer). A foreign document with
    /// neither `provider` nor `context.provider` refuses through the inner
    /// decoder's missing-field error.
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: serde::Deserializer<'de>,
    {
        /// The canonical field set (the derive target the manual impl
        /// delegates to; `from_value` must not re-enter this type's own impl).
        #[derive(Deserialize)]
        #[serde(rename_all = "camelCase")]
        struct RequestContextFields {
            provider: String,
            model: String,
            #[serde(default)]
            context_window: Option<u64>,
            #[serde(default)]
            system_prompt_update: Option<SystemPromptUpdate>,
            #[serde(flatten)]
            extra: RawObject,
        }

        let value = serde_json::Value::deserialize(deserializer)?;
        let flat = value
            .as_object()
            .and_then(|object| object.get("context"))
            .filter(|context| context.is_object())
            .cloned()
            .unwrap_or(value);
        let fields: RequestContextFields =
            serde_json::from_value(flat).map_err(serde::de::Error::custom)?;
        Ok(Self {
            provider: fields.provider,
            model: fields.model,
            context_window: fields.context_window,
            system_prompt_update: fields.system_prompt_update,
            extra: fields.extra,
        })
    }
}

/// Optional failure identity on a tool result; allowed only when the message
/// has `isError: true` (admission-enforced).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ToolResultError {
    /// Failure identity name (for example `ToolOutcomeUnknownError`).
    pub name: String,
    /// Stable machine-routing code (for example `TOOL_OUTCOME_UNKNOWN`).
    pub code: String,
    /// Raw user-facing reason, kept outside the model content.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
}

/// How a session event entered the ordered surface: appended to the tail, or
/// a positional replacement over an inclusive surface-node range.
///
/// Deserialization is manual rather than `#[serde(untagged)]`: an untagged
/// aggregate swallows the inner refusal (`"data did not match any variant"`)
/// and erases the failing value, so a beyond-cap `startSeq` inside a
/// `replace` payload would surface as an opaque shape error. The manual
/// impl tries the `"append"` marker first and otherwise decodes `ReplaceOp`
/// verbatim, letting its own error — the one carrying the offending
/// seq value — reach the caller.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(untagged)]
pub enum SurfaceOp {
    /// Added to the surface tail (the normal append path).
    Append(AppendOp),
    /// Replaced surface nodes from `startSeq` through `endSeq` (inclusive).
    Replace(ReplaceOp),
}

impl<'de> Deserialize<'de> for SurfaceOp {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let value = serde_json::Value::deserialize(deserializer)?;
        if let Ok(append) = AppendOp::deserialize(value.clone()) {
            return Ok(Self::Append(append));
        }
        match ReplaceOp::deserialize(value) {
            Ok(replace) => Ok(Self::Replace(replace)),
            Err(replace_error) => {
                let detail = replace_error.to_string();
                if detail.contains("safe integer") {
                    // A range violation inside the replace payload:
                    // surface the value-carrying refusal instead of an
                    // opaque shape error.
                    Err(D::Error::custom(detail))
                } else {
                    Err(D::Error::custom(format!(
                        "surfaceOp must be \"append\" or a replace object: {replace_error}"
                    )))
                }
            }
        }
    }
}

/// The append marker; serializes as the bare string `"append"`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct AppendOp;

impl Serialize for AppendOp {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str("append")
    }
}

impl<'de> Deserialize<'de> for AppendOp {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let value = String::deserialize(deserializer)?;
        if value == "append" {
            Ok(Self)
        } else {
            Err(serde::de::Error::custom("expected \"append\""))
        }
    }
}

/// The positional replacement operation; the wire object carries exactly the
/// keys `op`, `startSeq`, and `endSeq` (admission rejects extras).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ReplaceOp {
    /// The operation tag; always `"replace"`.
    pub op: ReplaceTag,
    /// Inclusive start surface-node seq; must reference an earlier event.
    pub start_seq: SessionSeq,
    /// Inclusive end surface-node seq; must reference an earlier event.
    pub end_seq: SessionSeq,
}

/// The replacement operation tag; serializes as the bare string `"replace"`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct ReplaceTag;

impl Serialize for ReplaceTag {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str("replace")
    }
}

impl<'de> Deserialize<'de> for ReplaceTag {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let value = String::deserialize(deserializer)?;
        if value == "replace" {
            Ok(Self)
        } else {
            Err(serde::de::Error::custom("expected \"replace\""))
        }
    }
}

/// The `turn/start` payload.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TurnStartData {
    /// The turn ordinal being opened.
    pub turn: u64,
    /// Producer-added fields, retained verbatim.
    #[serde(flatten)]
    pub extra: RawObject,
}

/// The `turn/end` payload.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TurnEndData {
    /// The turn ordinal being closed.
    pub turn: u64,
    /// Why the turn ended.
    pub reason: TurnEndReason,
    /// Producer-added fields, retained verbatim.
    #[serde(flatten)]
    pub extra: RawObject,
}

/// The `step/start` and `step/end` payload.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct StepBoundsData {
    /// The owning turn ordinal.
    pub turn: u64,
    /// The step ordinal within the turn.
    pub step: u64,
    /// Producer-added fields, retained verbatim.
    #[serde(flatten)]
    pub extra: RawObject,
}

/// The `developer/message` payload.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DeveloperMessageData {
    /// The owning turn ordinal.
    pub turn: u64,
    /// The owning step ordinal.
    pub step: u64,
    /// The developer message.
    pub message: Message,
    /// Earlier request/header defining every tool addition; required exactly
    /// when additions are present.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub header_seq: Option<SessionSeq>,
    /// Producer-added fields, retained verbatim.
    #[serde(flatten)]
    pub extra: RawObject,
}

/// The `system/message` payload.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SystemMessageData {
    /// The owning turn ordinal.
    pub turn: u64,
    /// The owning step ordinal.
    pub step: u64,
    /// The rendered system-prompt message.
    pub message: Message,
    /// Producer-added fields, retained verbatim.
    #[serde(flatten)]
    pub extra: RawObject,
}

/// The `assistant/message` payload.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AssistantMessageData {
    /// The owning turn ordinal.
    pub turn: u64,
    /// The owning step ordinal.
    pub step: u64,
    /// The assembled assistant message.
    pub message: Message,
    /// Exact timed model stream, compacted without joining delta boundaries.
    /// Decoding tolerates an absent stream so fold projections that declare
    /// data-field filters can omit it when the settlement usage is present.
    #[serde(default)]
    pub stream: Vec<AssistantStreamRecord>,
    /// The step's token accounting, present when the adapter reported one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub usage: Option<crate::call_config::TokenUsage>,
    /// Marks a cancelled-mid-stream settlement that carries the delivered
    /// prefix; undispatched tool calls are absent.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub interrupted: Option<TrueOnly>,
    /// Producer-added fields, retained verbatim.
    #[serde(flatten)]
    pub extra: RawObject,
}

/// The `assistant/attempt` payload (no surface message was committed).
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AssistantAttemptData {
    /// The owning turn ordinal.
    pub turn: u64,
    /// The owning step ordinal.
    pub step: u64,
    /// The attempt's compact stream.
    #[serde(default)]
    pub stream: Vec<AssistantStreamRecord>,
    /// Producer-added fields, retained verbatim.
    #[serde(flatten)]
    pub extra: RawObject,
}

/// The `tool/call` payload.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ToolCallData {
    /// The owning turn ordinal.
    pub turn: u64,
    /// The owning step ordinal.
    pub step: u64,
    /// Provider-issued call id pairing this call with its result.
    pub call_id: ToolCallId,
    /// The requested tool name.
    pub name: String,
    /// Raw unparsed arguments JSON string exactly as the model produced it.
    pub arguments: String,
    /// Producer-added fields, retained verbatim.
    #[serde(flatten)]
    pub extra: RawObject,
}

/// The `tool/result` payload.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ToolResultData {
    /// The owning turn ordinal.
    pub turn: u64,
    /// The owning step ordinal.
    pub step: u64,
    /// The tool-role result message.
    pub message: Message,
    /// Optional failure identity and reason, outside the model content.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<ToolResultError>,
    /// Tool-private presentation payload; JSON-serializable, absent unless
    /// the producing tool attaches one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub meta: Option<serde_json::Value>,
    /// Producer-added fields, retained verbatim.
    #[serde(flatten)]
    pub extra: RawObject,
}

/// The `request/header` payload.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RequestHeaderData {
    /// The full header snapshot for the next request.
    pub header: EpochHeader,
    /// Why this snapshot was appended.
    pub reason: RequestHeaderReason,
    /// Marks that this request begins a distinct model-message series,
    /// independently of the header reason.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub starts_series: Option<TrueOnly>,
    /// Producer-added fields, retained verbatim.
    #[serde(flatten)]
    pub extra: RawObject,
}

/// The `session/end-seed` payload.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct EndSeedData {
    /// Marks the fork-inherited cut; only the session constructor and fork
    /// seed construction may create a tagged marker.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub inherited: Option<TrueOnly>,
    /// Producer-added fields, retained verbatim.
    #[serde(flatten)]
    pub extra: RawObject,
}

/// One session event's `data` object: a known core payload, or an unknown
/// type's object retained verbatim (`plugin:` records and newer-writer
/// events ride this fallback and never enter derived history).
#[derive(Debug, Clone, PartialEq)]
pub enum SessionEventData {
    /// `turn/start`.
    TurnStart(TurnStartData),
    /// `turn/end`.
    TurnEnd(TurnEndData),
    /// `step/start`.
    StepStart(StepBoundsData),
    /// `step/end`.
    StepEnd(StepBoundsData),
    /// `user/message`; the data IS the user message object (no turn/step
    /// wrapper), verbatim to dsh.
    UserMessage(Message),
    /// `developer/message`.
    DeveloperMessage(DeveloperMessageData),
    /// `system/message`.
    SystemMessage(SystemMessageData),
    /// `assistant/message`.
    AssistantMessage(AssistantMessageData),
    /// `assistant/attempt`.
    AssistantAttempt(AssistantAttemptData),
    /// `tool/call`.
    ToolCall(ToolCallData),
    /// `tool/result`.
    ToolResult(ToolResultData),
    /// `request/header`.
    RequestHeader(RequestHeaderData),
    /// `request/context`; the data IS the route metadata snapshot (dsh
    /// `SessionEventMap['request/context']: RequestContext`).
    RequestContext(RequestContextData),
    /// `session/end-seed`.
    SessionEndSeed(EndSeedData),
    /// An unknown event type, retained verbatim.
    Unknown(UnknownEventData),
}

/// An unknown event type's retained payload.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct UnknownEventData {
    /// The unrecognized type name.
    pub type_name: String,
    /// The data object exactly as stored.
    pub data: RawObject,
}

/// Wire type names of the known event data variants, in `type`-key form.
pub mod event_type {
    /// `turn/start`.
    pub const TURN_START: &str = "turn/start";
    /// `turn/end`.
    pub const TURN_END: &str = "turn/end";
    /// `step/start`.
    pub const STEP_START: &str = "step/start";
    /// `step/end`.
    pub const STEP_END: &str = "step/end";
    /// `user/message`.
    pub const USER_MESSAGE: &str = "user/message";
    /// `developer/message`.
    pub const DEVELOPER_MESSAGE: &str = "developer/message";
    /// `system/message`.
    pub const SYSTEM_MESSAGE: &str = "system/message";
    /// `assistant/message`.
    pub const ASSISTANT_MESSAGE: &str = "assistant/message";
    /// `assistant/attempt`.
    pub const ASSISTANT_ATTEMPT: &str = "assistant/attempt";
    /// `tool/call`.
    pub const TOOL_CALL: &str = "tool/call";
    /// `tool/result`.
    pub const TOOL_RESULT: &str = "tool/result";
    /// `request/header`.
    pub const REQUEST_HEADER: &str = "request/header";
    /// `request/context`.
    pub const REQUEST_CONTEXT: &str = "request/context";
    /// `session/end-seed`.
    pub const SESSION_END_SEED: &str = "session/end-seed";
    /// `todo/write`, the todo list snapshot (the `fr-tools-builtin` todo
    /// group; dsh `known-event-types.ts:70`).
    pub const TODO_WRITE: &str = "todo/write";
    /// `goal/change`, the goal-state transition record (the goal group;
    /// dsh `known-event-types.ts:41`).
    pub const GOAL_CHANGE: &str = "goal/change";
    /// `schedule/change`, the reminder create/delete/dispatch record (the
    /// schedule group; dsh `known-event-types.ts:55`).
    pub const SCHEDULE_CHANGE: &str = "schedule/change";
    /// `plan/mode`, the log-only plan-mode state record (the plan-mode
    /// group; dsh `SessionEventMap` merge extension, plan-mode/src/index.ts:46-54).
    pub const PLAN_MODE: &str = "plan/mode";
    /// `deliverables/presented`, the declared-file delivery record (the
    /// `fr-tools-builtin` present tool; dsh `known-event-types.ts:36`).
    pub const DELIVERABLES_PRESENTED: &str = "deliverables/presented";
    /// `model/selection`, the durable model-selection intent record (the
    /// `fr-agent-loop` model-selection group; dsh
    /// `packages/core/session/src/known-event-types.ts:49`).
    pub const MODEL_SELECTION: &str = "model/selection";
}

/// The append-only source of truth for one agent interaction: an immutable
/// envelope over a `type` key and its single-sourced `data` object.
///
/// Serialized key order matches the dsh writer (`type`, `seq`, `time`,
/// `data`, then optional `sourceEventSeqs`, `surfaceOp`, `ignorable`) so a
/// byte-reproduction anchor stays stable under `preserve_order`.
#[derive(Debug, Clone, PartialEq)]
pub struct SessionEvent {
    /// Monotonic sequence number within the session.
    pub seq: SessionSeq,
    /// Unix epoch milliseconds.
    pub time: i64,
    /// The typed payload; its variant determines the wire `type` key.
    pub data: SessionEventData,
    /// Marks an event a reader may safely skip when it does not recognize
    /// the type; absent means required.
    pub ignorable: Option<TrueOnly>,
    /// How the event joined the ordered surface; present exactly on
    /// message-producing events.
    pub surface_op: Option<SurfaceOp>,
    /// Complete set of earlier source-event seqs this event cites.
    pub source_event_seqs: Option<Vec<SessionSeq>>,
}

impl SessionEvent {
    /// The wire `type` key for this event's data.
    #[must_use]
    pub fn event_type(&self) -> &str {
        self.data.type_name()
    }
}

impl SessionEventData {
    /// The wire `type` key for this variant; `Unknown` carries its own name.
    #[must_use]
    pub fn type_name(&self) -> &str {
        match self {
            Self::TurnStart(_) => event_type::TURN_START,
            Self::TurnEnd(_) => event_type::TURN_END,
            Self::StepStart(_) => event_type::STEP_START,
            Self::StepEnd(_) => event_type::STEP_END,
            Self::UserMessage(_) => event_type::USER_MESSAGE,
            Self::DeveloperMessage(_) => event_type::DEVELOPER_MESSAGE,
            Self::SystemMessage(_) => event_type::SYSTEM_MESSAGE,
            Self::AssistantMessage(_) => event_type::ASSISTANT_MESSAGE,
            Self::AssistantAttempt(_) => event_type::ASSISTANT_ATTEMPT,
            Self::ToolCall(_) => event_type::TOOL_CALL,
            Self::ToolResult(_) => event_type::TOOL_RESULT,
            Self::RequestHeader(_) => event_type::REQUEST_HEADER,
            Self::RequestContext(_) => event_type::REQUEST_CONTEXT,
            Self::SessionEndSeed(_) => event_type::SESSION_END_SEED,
            Self::Unknown(unknown) => &unknown.type_name,
        }
    }

    /// Builds one typed payload from its wire `type` key and `data` object
    /// (the envelope decoder's data dispatch, exposed for service faces that
    /// receive `(type, data)` pairs rather than whole envelopes).
    ///
    /// # Errors
    ///
    /// Returns the envelope decoder's refusal when `data` does not match
    /// `type_name`'s payload shape.
    pub fn from_parts(type_name: &str, data: serde_json::Value) -> Result<Self, String> {
        deserialize_data(type_name, data)
    }

    /// Typed twin of [`Self::from_parts`] that decodes the raw `data` JSON
    /// slice directly, skipping the intermediate `Value` tree.
    ///
    /// # Errors
    ///
    /// Returns the envelope decoder's refusal when `data` does not match
    /// `type_name`'s payload shape.
    pub fn from_raw_json(
        type_name: &str,
        data: &serde_json::value::RawValue,
    ) -> Result<Self, String> {
        deserialize_data_raw(type_name, data.get())
    }
}

impl Serialize for SessionEvent {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let field_count = 4
            + usize::from(self.source_event_seqs.is_some())
            + usize::from(self.surface_op.is_some())
            + usize::from(self.ignorable.is_some());
        let mut map = serializer.serialize_map(Some(field_count))?;
        map.serialize_entry("type", self.event_type())?;
        map.serialize_entry("seq", &self.seq)?;
        map.serialize_entry("time", &self.time)?;
        map.serialize_entry("data", &self.data)?;
        if let Some(seqs) = &self.source_event_seqs {
            map.serialize_entry("sourceEventSeqs", seqs)?;
        }
        if let Some(op) = &self.surface_op {
            map.serialize_entry("surfaceOp", op)?;
        }
        if let Some(ignorable) = &self.ignorable {
            map.serialize_entry("ignorable", ignorable)?;
        }
        map.end()
    }
}

impl Serialize for SessionEventData {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        match self {
            Self::TurnStart(data) => data.serialize(serializer),
            Self::TurnEnd(data) => data.serialize(serializer),
            Self::StepStart(data) | Self::StepEnd(data) => data.serialize(serializer),
            Self::UserMessage(message) => message.serialize(serializer),
            Self::DeveloperMessage(data) => data.serialize(serializer),
            Self::SystemMessage(data) => data.serialize(serializer),
            Self::AssistantMessage(data) => data.serialize(serializer),
            Self::AssistantAttempt(data) => data.serialize(serializer),
            Self::ToolCall(data) => data.serialize(serializer),
            Self::ToolResult(data) => data.serialize(serializer),
            Self::RequestHeader(data) => data.serialize(serializer),
            Self::RequestContext(data) => data.serialize(serializer),
            Self::SessionEndSeed(data) => data.serialize(serializer),
            Self::Unknown(unknown) => unknown.data.serialize(serializer),
        }
    }
}

/// Streaming envelope decoder: known event types decode their `data` object
/// directly into the typed payload (wire order puts `type` before `data`), so
/// hot readers such as token-meter and subagent do not build a full `Value`
/// tree for every session event first. Out-of-order input falls back to the
/// value decoder after the map is read.
struct EventDataSeed<'a>(&'a str);

impl<'de> serde::de::DeserializeSeed<'de> for EventDataSeed<'_> {
    type Value = SessionEventData;

    fn deserialize<D: serde::Deserializer<'de>>(
        self,
        deserializer: D,
    ) -> Result<Self::Value, D::Error> {
        fn parse<'de, T: serde::Deserialize<'de>, D: serde::Deserializer<'de>>(
            deserializer: D,
        ) -> Result<T, D::Error> {
            T::deserialize(deserializer)
        }
        Ok(match self.0 {
            event_type::TURN_START => SessionEventData::TurnStart(parse(deserializer)?),
            event_type::TURN_END => SessionEventData::TurnEnd(parse(deserializer)?),
            event_type::STEP_START => SessionEventData::StepStart(parse(deserializer)?),
            event_type::STEP_END => SessionEventData::StepEnd(parse(deserializer)?),
            event_type::USER_MESSAGE => SessionEventData::UserMessage(parse(deserializer)?),
            event_type::DEVELOPER_MESSAGE => {
                SessionEventData::DeveloperMessage(parse(deserializer)?)
            }
            event_type::SYSTEM_MESSAGE => SessionEventData::SystemMessage(parse(deserializer)?),
            event_type::ASSISTANT_MESSAGE => {
                SessionEventData::AssistantMessage(parse(deserializer)?)
            }
            event_type::ASSISTANT_ATTEMPT => {
                SessionEventData::AssistantAttempt(parse(deserializer)?)
            }
            event_type::TOOL_CALL => SessionEventData::ToolCall(parse(deserializer)?),
            event_type::TOOL_RESULT => SessionEventData::ToolResult(parse(deserializer)?),
            event_type::REQUEST_HEADER => SessionEventData::RequestHeader(parse(deserializer)?),
            event_type::REQUEST_CONTEXT => SessionEventData::RequestContext(parse(deserializer)?),
            event_type::SESSION_END_SEED => SessionEventData::SessionEndSeed(parse(deserializer)?),
            other => SessionEventData::Unknown(UnknownEventData {
                type_name: other.to_owned(),
                data: RawObject::deserialize(deserializer)?,
            }),
        })
    }
}

struct SessionEventVisitor;

impl<'de> serde::de::Visitor<'de> for SessionEventVisitor {
    type Value = SessionEvent;

    fn expecting(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str("a session event envelope object")
    }

    fn visit_map<A: serde::de::MapAccess<'de>>(self, mut map: A) -> Result<Self::Value, A::Error> {
        let mut type_name: Option<String> = None;
        let mut seq: Option<SessionSeq> = None;
        let mut time: Option<i64> = None;
        let mut data: Option<SessionEventData> = None;
        let mut pending_data: Option<serde_json::Value> = None;
        let mut source_event_seqs: Option<Vec<SessionSeq>> = None;
        let mut surface_op: Option<SurfaceOp> = None;
        let mut ignorable: Option<TrueOnly> = None;
        let mut unknown: Vec<String> = Vec::new();
        while let Some(key) = map.next_key::<String>()? {
            match key.as_str() {
                "type" => type_name = Some(map.next_value()?),
                "seq" => seq = Some(map.next_value()?),
                "time" => time = Some(map.next_value()?),
                "data" => {
                    if let Some(kind) = type_name.as_deref() {
                        data = Some(map.next_value_seed(EventDataSeed(kind))?);
                    } else {
                        pending_data = Some(map.next_value()?);
                    }
                }
                "sourceEventSeqs" => source_event_seqs = Some(map.next_value()?),
                "surfaceOp" => surface_op = Some(map.next_value()?),
                "ignorable" => ignorable = Some(map.next_value()?),
                _ => unknown.push(key),
            }
        }
        if !unknown.is_empty() {
            return Err(serde::de::Error::custom(format!(
                "session event carries unknown envelope keys: {unknown:?}"
            )));
        }
        let type_name =
            type_name.ok_or_else(|| serde::de::Error::custom("missing field `type`"))?;
        let seq = seq.ok_or_else(|| serde::de::Error::custom("missing field `seq`"))?;
        let time = time.ok_or_else(|| serde::de::Error::custom("missing field `time`"))?;
        let data = if let Some(data) = data {
            data
        } else {
            let value =
                pending_data.ok_or_else(|| serde::de::Error::custom("missing field `data`"))?;
            deserialize_data(&type_name, value).map_err(serde::de::Error::custom)?
        };
        Ok(SessionEvent {
            seq,
            time,
            data,
            ignorable,
            surface_op,
            source_event_seqs,
        })
    }
}

impl<'de> Deserialize<'de> for SessionEvent {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        deserializer.deserialize_map(SessionEventVisitor)
    }
}

/// Dispatches one `data` object to its typed payload by the event `type`.
///
/// Each arm is selected by the `type` key itself, so the payload decoder is
/// exact by construction: a known type's data either parses as that type's
/// payload or the envelope is refused.
fn deserialize_data(type_name: &str, data: serde_json::Value) -> Result<SessionEventData, String> {
    Ok(match type_name {
        event_type::TURN_START => {
            SessionEventData::TurnStart(serde_json::from_value(data).map_err(|e| e.to_string())?)
        }
        event_type::TURN_END => {
            SessionEventData::TurnEnd(serde_json::from_value(data).map_err(|e| e.to_string())?)
        }
        event_type::STEP_START => {
            SessionEventData::StepStart(serde_json::from_value(data).map_err(|e| e.to_string())?)
        }
        event_type::STEP_END => {
            SessionEventData::StepEnd(serde_json::from_value(data).map_err(|e| e.to_string())?)
        }
        event_type::USER_MESSAGE => {
            SessionEventData::UserMessage(serde_json::from_value(data).map_err(|e| e.to_string())?)
        }
        event_type::DEVELOPER_MESSAGE => SessionEventData::DeveloperMessage(
            serde_json::from_value(data).map_err(|e| e.to_string())?,
        ),
        event_type::SYSTEM_MESSAGE => SessionEventData::SystemMessage(
            serde_json::from_value(data).map_err(|e| e.to_string())?,
        ),
        event_type::ASSISTANT_MESSAGE => SessionEventData::AssistantMessage(
            serde_json::from_value(data).map_err(|e| e.to_string())?,
        ),
        event_type::ASSISTANT_ATTEMPT => SessionEventData::AssistantAttempt(
            serde_json::from_value(data).map_err(|e| e.to_string())?,
        ),
        event_type::TOOL_CALL => {
            SessionEventData::ToolCall(serde_json::from_value(data).map_err(|e| e.to_string())?)
        }
        event_type::TOOL_RESULT => {
            SessionEventData::ToolResult(serde_json::from_value(data).map_err(|e| e.to_string())?)
        }
        event_type::REQUEST_HEADER => SessionEventData::RequestHeader(
            serde_json::from_value(data).map_err(|e| e.to_string())?,
        ),
        event_type::REQUEST_CONTEXT => SessionEventData::RequestContext(
            serde_json::from_value(data).map_err(|e| e.to_string())?,
        ),
        event_type::SESSION_END_SEED => SessionEventData::SessionEndSeed(
            serde_json::from_value(data).map_err(|e| e.to_string())?,
        ),
        other => SessionEventData::Unknown(UnknownEventData {
            type_name: other.to_owned(),
            data: match data {
                serde_json::Value::Object(map) => map,
                _ => return Err(format!("event type {other} data must be an object")),
            },
        }),
    })
}

/// Raw-slice twin of [`deserialize_data`]: parses each known payload directly
/// from the JSON text without materializing an intermediate `Value` tree.
fn deserialize_data_raw(type_name: &str, raw: &str) -> Result<SessionEventData, String> {
    fn parse<T: serde::de::DeserializeOwned>(raw: &str) -> Result<T, String> {
        serde_json::from_str(raw).map_err(|error| error.to_string())
    }
    Ok(match type_name {
        event_type::TURN_START => SessionEventData::TurnStart(parse(raw)?),
        event_type::TURN_END => SessionEventData::TurnEnd(parse(raw)?),
        event_type::STEP_START => SessionEventData::StepStart(parse(raw)?),
        event_type::STEP_END => SessionEventData::StepEnd(parse(raw)?),
        event_type::USER_MESSAGE => SessionEventData::UserMessage(parse(raw)?),
        event_type::DEVELOPER_MESSAGE => SessionEventData::DeveloperMessage(parse(raw)?),
        event_type::SYSTEM_MESSAGE => SessionEventData::SystemMessage(parse(raw)?),
        event_type::ASSISTANT_MESSAGE => SessionEventData::AssistantMessage(parse(raw)?),
        event_type::ASSISTANT_ATTEMPT => SessionEventData::AssistantAttempt(parse(raw)?),
        event_type::TOOL_CALL => SessionEventData::ToolCall(parse(raw)?),
        event_type::TOOL_RESULT => SessionEventData::ToolResult(parse(raw)?),
        event_type::REQUEST_HEADER => SessionEventData::RequestHeader(parse(raw)?),
        event_type::REQUEST_CONTEXT => SessionEventData::RequestContext(parse(raw)?),
        event_type::SESSION_END_SEED => SessionEventData::SessionEndSeed(parse(raw)?),
        other => SessionEventData::Unknown(UnknownEventData {
            type_name: other.to_owned(),
            data: match parse::<serde_json::Value>(raw)? {
                serde_json::Value::Object(map) => map,
                _ => return Err(format!("event type {other} data must be an object")),
            },
        }),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::content::{ContentBlock, KnownContentBlock};
    use crate::message::{KnownMessage, KnownMessageSource, MessageSource};

    fn seq(n: u64) -> SessionSeq {
        SessionSeq::new(n).unwrap_or_else(|e| panic!("seq {n} rejected: {e}"))
    }

    fn user_message() -> Message {
        Message::Known(Box::new(KnownMessage::User {
            id: crate::ids::MessageId::new("m-1"),
            content: vec![ContentBlock::Known(KnownContentBlock::Text {
                text: "hi".to_owned(),
            })],
            source: MessageSource::Known(KnownMessageSource::User {
                extra: RawObject::new(),
            }),
            extra: RawObject::new(),
        }))
    }

    fn envelope(data: SessionEventData) -> SessionEvent {
        SessionEvent {
            seq: seq(3),
            time: 1_700_000_000_000,
            data,
            ignorable: None,
            surface_op: None,
            source_event_seqs: None,
        }
    }

    #[test]
    fn turn_start_wires_exact_key_order_and_shape() {
        let json = serde_json::to_string(&envelope(SessionEventData::TurnStart(TurnStartData {
            turn: 1,
            extra: RawObject::new(),
        })))
        .unwrap_or_default();
        assert_eq!(
            json,
            r#"{"type":"turn/start","seq":3,"time":1700000000000,"data":{"turn":1}}"#
        );
    }

    #[test]
    fn developer_message_data_wraps_turn_step_and_optional_header_seq() {
        // E2 (PRD 7.1): developer/message data carries the {turn, step, message,
        // headerSeq?} wrapper the user/message payload deliberately lacks.
        let wrapped = serde_json::json!({
            "type": "developer/message",
            "seq": 3,
            "time": 10,
            "data": {
                "turn": 1,
                "step": 2,
                "headerSeq": 1,
                "message": {
                    "id": "d1",
                    "role": "developer",
                    "content": [],
                    "source": {"kind": "agent"}
                }
            }
        });
        let event: SessionEvent = serde_json::from_value(wrapped.clone()).expect("developer event");
        let SessionEventData::DeveloperMessage(data) = &event.data else {
            panic!("developer payload");
        };
        assert_eq!((data.turn, data.step), (1, 2));
        assert_eq!(data.header_seq.map(crate::SessionSeq::get), Some(1));
        let text = serde_json::to_string(&event).expect("serialize");
        let parsed: serde_json::Value = serde_json::from_str(&text).expect("reparse");
        assert_eq!(parsed, wrapped);
    }

    #[test]
    fn user_message_data_is_the_message_itself() {
        let event = envelope(SessionEventData::UserMessage(user_message()));
        let json = serde_json::to_value(&event).unwrap_or_else(|_| serde_json::Value::Null);
        let data = json.get("data").unwrap_or_else(|| panic!("data present"));
        assert_eq!(data["role"], serde_json::json!("user"));
        // The erratum's contrast arm: the user payload has no turn wrapper,
        // while every other surface event keeps one.
        assert!(data.get("step").is_none());
        assert_eq!(json["type"], serde_json::json!("user/message"));
        let back: SessionEvent =
            serde_json::from_value(json).unwrap_or_else(|_| panic!("round trip"));
        assert_eq!(back, event);

        // The developer payload keeps the {turn, step, message} wrapper.
        let developer = envelope(SessionEventData::DeveloperMessage(DeveloperMessageData {
            turn: 1,
            step: 2,
            message: user_message(),
            header_seq: None,
            extra: RawObject::new(),
        }));
        let json = serde_json::to_value(&developer).unwrap_or_else(|_| serde_json::Value::Null);
        let data = json.get("data").unwrap_or_else(|| panic!("data present"));
        assert_eq!(data["turn"], serde_json::json!(1));
        assert_eq!(data["step"], serde_json::json!(2));
        assert_eq!(data["message"]["role"], serde_json::json!("user"));
    }

    #[test]
    fn assistant_message_carries_usage_and_interrupted_markers() {
        let event = envelope(SessionEventData::AssistantMessage(AssistantMessageData {
            turn: 1,
            step: 0,
            message: user_message(),
            stream: vec![],
            usage: Some(crate::call_config::TokenUsage {
                input_tokens: 10,
                output_tokens: 5,
                ..crate::call_config::TokenUsage::default()
            }),
            interrupted: Some(TrueOnly),
            extra: RawObject::new(),
        }));
        let json = serde_json::to_value(&event).unwrap_or_else(|_| serde_json::Value::Null);
        let data = json.get("data").unwrap_or_else(|| panic!("data present"));
        assert_eq!(data["usage"]["inputTokens"], serde_json::json!(10));
        assert_eq!(data["interrupted"], serde_json::Value::Bool(true));
        let back: SessionEvent =
            serde_json::from_value(json).unwrap_or_else(|_| panic!("round trip"));
        assert_eq!(back, event);
    }

    #[test]
    fn tool_result_wires_error_identity_outside_content() {
        let event = envelope(SessionEventData::ToolResult(ToolResultData {
            turn: 1,
            step: 0,
            message: user_message(),
            error: Some(ToolResultError {
                name: "ToolNotStartedError".to_owned(),
                code: "TOOL_NOT_STARTED".to_owned(),
                reason: None,
            }),
            meta: None,
            extra: RawObject::new(),
        }));
        let json = serde_json::to_value(&event).unwrap_or_else(|_| serde_json::Value::Null);
        let error = json["data"]["error"].clone();
        assert_eq!(error["code"], serde_json::json!("TOOL_NOT_STARTED"));
        assert!(error.get("reason").is_none());
        let back: SessionEvent =
            serde_json::from_value(json).unwrap_or_else(|_| panic!("round trip"));
        assert_eq!(back, event);
    }

    #[test]
    fn request_header_round_trips_canonical_snapshot() {
        let event = envelope(SessionEventData::RequestHeader(RequestHeaderData {
            header: EpochHeader {
                config: CallConfig {
                    provider: "deepseek-official".to_owned(),
                    model: "deepseek-flash".to_owned(),
                    controls: crate::call_config::CallControls::default(),
                },
                adapter_defaults: None,
                tools: None,
            },
            reason: RequestHeaderReason::Initial,
            starts_series: None,
            extra: RawObject::new(),
        }));
        let json = serde_json::to_value(&event).unwrap_or_else(|_| serde_json::Value::Null);
        assert_eq!(json["data"]["reason"], serde_json::json!("initial"));
        assert!(json["data"]["header"].get("tools").is_none());
        assert!(json["data"]["header"].get("system").is_none());
        let back: SessionEvent =
            serde_json::from_value(json).unwrap_or_else(|_| panic!("round trip"));
        assert_eq!(back, event);
    }

    #[test]
    fn request_context_reads_flat_and_legacy_nested_shapes() {
        // The canonical flat document (dsh `RequestContext`).
        let flat: RequestContextData = serde_json::from_value(serde_json::json!({
            "provider": "deepseek-official",
            "model": "deepseek-flash",
            "contextWindow": 1_000_000,
            "systemPromptUpdate": "inHistory",
        }))
        .unwrap_or_else(|e| panic!("flat decode: {e}"));
        assert_eq!(flat.provider, "deepseek-official");
        assert_eq!(flat.context_window, Some(1_000_000));
        // The retired writer nested the same document under `context`; the
        // compat decode unwraps it so pre-flat logs still read back (D21).
        let nested: RequestContextData = serde_json::from_value(serde_json::json!({
            "context": {
                "provider": "deepseek-official",
                "model": "deepseek-flash",
                "contextWindow": 1_000_000,
                "systemPromptUpdate": "inHistory",
            },
        }))
        .unwrap_or_else(|e| panic!("legacy decode: {e}"));
        assert_eq!(nested, flat);
        // A foreign document with neither shape still refuses.
        serde_json::from_value::<RequestContextData>(serde_json::json!({"x": 1}))
            .expect_err("a foreign document refuses");
    }

    #[test]
    fn end_seed_round_trips_both_marked_and_plain() {
        let plain = envelope(SessionEventData::SessionEndSeed(EndSeedData {
            inherited: None,
            extra: RawObject::new(),
        }));
        let json = serde_json::to_value(&plain).unwrap_or_else(|_| serde_json::Value::Null);
        assert_eq!(json["data"], serde_json::json!({}));
        let marked = envelope(SessionEventData::SessionEndSeed(EndSeedData {
            inherited: Some(TrueOnly),
            extra: RawObject::new(),
        }));
        let json = serde_json::to_value(&marked).unwrap_or_else(|_| serde_json::Value::Null);
        assert_eq!(json["data"], serde_json::json!({"inherited": true}));
    }

    #[test]
    fn surface_op_replace_wires_camel_case_bounds() {
        let event = envelope(SessionEventData::ToolResult(ToolResultData {
            turn: 1,
            step: 0,
            message: user_message(),
            error: None,
            meta: None,
            extra: RawObject::new(),
        }));
        let mut event = event;
        event.surface_op = Some(SurfaceOp::Replace(ReplaceOp {
            op: ReplaceTag,
            start_seq: seq(0),
            end_seq: seq(2),
        }));
        event.source_event_seqs = Some(vec![seq(0), seq(1), seq(2)]);
        let json = serde_json::to_value(&event).unwrap_or_else(|_| serde_json::Value::Null);
        assert_eq!(json["surfaceOp"]["startSeq"], serde_json::json!(0));
        assert_eq!(json["sourceEventSeqs"], serde_json::json!([0, 1, 2]));
        let back: SessionEvent =
            serde_json::from_value(json).unwrap_or_else(|_| panic!("round trip"));
        assert_eq!(back, event);
    }

    #[test]
    fn unknown_event_type_is_retained_verbatim_with_ignorable() {
        let raw = serde_json::json!({
            "type": "plugin:example/state",
            "seq": 9,
            "time": 42,
            "data": {"k": "v", "n": 1},
            "ignorable": true
        });
        let event: SessionEvent =
            serde_json::from_value(raw.clone()).unwrap_or_else(|_| panic!("retained"));
        match &event.data {
            SessionEventData::Unknown(unknown) => {
                assert_eq!(unknown.type_name, "plugin:example/state");
                assert_eq!(unknown.data.get("k"), Some(&serde_json::json!("v")));
            }
            _ => panic!("unknown must not parse as known"),
        }
        assert_eq!(event.event_type(), "plugin:example/state");
        assert_eq!(
            serde_json::to_value(&event).unwrap_or_else(|_| serde_json::Value::Null),
            raw
        );
    }

    #[test]
    fn turn_end_unknown_reason_is_retained() {
        let event = envelope(SessionEventData::TurnEnd(TurnEndData {
            turn: 2,
            reason: TurnEndReason::Other(
                serde_json::json!({"kind": "policy"})
                    .as_object()
                    .map_or_else(|| panic!("object"), std::clone::Clone::clone),
            ),
            extra: RawObject::new(),
        }));
        let back: SessionEvent = serde_json::to_value(&event).map_or_else(
            |_| unreachable!("serialize"),
            |json| serde_json::from_value(json).unwrap_or_else(|_| panic!("round trip")),
        );
        assert_eq!(back, event);
    }

    #[test]
    fn plugin_change_events_stay_unknown_and_retain_verbatim() {
        // The three plugin-owned durable types ride the vocabulary
        // declaration face (declared at activation, folded from the
        // retained data), so the decoder keeps them `Unknown` verbatim;
        // the constant values themselves pin the dsh spellings
        // (known-event-types.ts:41/55/70).
        for (constant, spelling) in [
            (event_type::TODO_WRITE, "todo/write"),
            (event_type::GOAL_CHANGE, "goal/change"),
            (event_type::SCHEDULE_CHANGE, "schedule/change"),
        ] {
            assert_eq!(constant, spelling);
            let raw = serde_json::json!({
                "type": spelling,
                "seq": 9,
                "time": 42,
                "data": {"k": "v"},
            });
            let event: SessionEvent =
                serde_json::from_value(raw.clone()).unwrap_or_else(|_| panic!("retained"));
            match &event.data {
                SessionEventData::Unknown(unknown) => {
                    assert_eq!(unknown.type_name, spelling);
                    assert_eq!(unknown.data.get("k"), Some(&serde_json::json!("v")));
                }
                _ => panic!("plugin change event must stay unknown"),
            }
            assert_eq!(
                serde_json::to_value(&event).unwrap_or_else(|_| serde_json::Value::Null),
                raw
            );
        }
    }

    #[test]
    fn unknown_envelope_key_is_rejected() {
        let raw = serde_json::json!({
            "type": "turn/start",
            "seq": 0,
            "time": 1,
            "data": {"turn": 1},
            "seedLength": 5
        });
        let err = serde_json::from_value::<SessionEvent>(raw).expect_err("unknown envelope key");
        assert!(err.to_string().contains("unknown envelope keys"));
    }

    #[test]
    fn every_known_data_struct_retains_a_newer_writers_fields() {
        // A newer writer may add fields to a known event's `data` object; the
        // merge-extensible log keeps them verbatim on the decode/encode
        // round trip (the same guarantee `message.rs` and `content.rs` give).
        // Before the `extra` passthrough these keys were silently dropped.
        for (type_name, minimal, with_extra) in newer_writer_cases() {
            assert_data_round_trip(type_name, &minimal, &with_extra);
        }
    }

    /// Asserts one `data` object carrying a newer writer's fields decodes and
    /// re-encodes unchanged, while the minimal shape stays untouched.
    fn assert_data_round_trip(
        type_name: &str,
        minimal: &serde_json::Value,
        with_extra: &serde_json::Value,
    ) {
        let with_extra_event = serde_json::json!({
            "type": type_name, "seq": 0, "time": 1, "data": with_extra.clone()
        });
        let decoded: SessionEvent = serde_json::from_value(with_extra_event)
            .unwrap_or_else(|error| panic!("{type_name} with extra decodes: {error}"));
        assert_eq!(
            serde_json::to_value(&decoded).unwrap_or_default()["data"],
            *with_extra,
            "{type_name} retains the newer writer's fields on re-encode"
        );
        let minimal_event = serde_json::json!({
            "type": type_name, "seq": 0, "time": 1, "data": minimal.clone()
        });
        let minimal_decoded: SessionEvent = serde_json::from_value(minimal_event)
            .unwrap_or_else(|error| panic!("{type_name} minimal decodes: {error}"));
        assert_eq!(
            serde_json::to_value(&minimal_decoded).unwrap_or_default()["data"],
            *minimal,
            "{type_name} minimal shape is unchanged"
        );
    }

    /// One `(type, minimal data, data with a newer writer's fields)` per known
    /// event so the passthrough is proven for every `*Data` struct.
    #[expect(
        clippy::too_many_lines,
        reason = "one table literal: the fixtures read best kept together"
    )]
    fn newer_writer_cases() -> [(&'static str, serde_json::Value, serde_json::Value); 13] {
        [
            (
                "turn/start",
                serde_json::json!({"turn": 1}),
                serde_json::json!({"turn": 1, "newWriterField": {"a": 1}}),
            ),
            (
                "turn/end",
                serde_json::json!({"turn": 1, "reason": {"kind": "completed"}}),
                serde_json::json!({"turn": 1, "reason": {"kind": "completed"}, "novel": [1, 2]}),
            ),
            (
                "step/start",
                serde_json::json!({"turn": 1, "step": 2}),
                serde_json::json!({"turn": 1, "step": 2, "novel": true}),
            ),
            (
                "step/end",
                serde_json::json!({"turn": 1, "step": 2}),
                serde_json::json!({"turn": 1, "step": 2, "novel": "x"}),
            ),
            (
                "developer/message",
                serde_json::json!({
                    "turn": 1,
                    "step": 1,
                    "message": {"id": "d1", "role": "developer", "content": [], "source": {"kind": "agent"}}
                }),
                serde_json::json!({
                    "turn": 1,
                    "step": 1,
                    "message": {"id": "d1", "role": "developer", "content": [], "source": {"kind": "agent"}},
                    "novel": 1
                }),
            ),
            (
                "system/message",
                serde_json::json!({
                    "turn": 1,
                    "step": 1,
                    "message": {"id": "s1", "role": "system", "content": [], "source": {"kind": "agent"}}
                }),
                serde_json::json!({
                    "turn": 1,
                    "step": 1,
                    "message": {"id": "s1", "role": "system", "content": [], "source": {"kind": "agent"}},
                    "novel": 1
                }),
            ),
            (
                "assistant/message",
                serde_json::json!({
                    "turn": 1,
                    "step": 1,
                    "message": {"id": "a1", "role": "assistant", "content": [], "source": {"kind": "model", "provider": "p", "model": "m"}},
                    "stream": []
                }),
                serde_json::json!({
                    "turn": 1,
                    "step": 1,
                    "message": {"id": "a1", "role": "assistant", "content": [], "source": {"kind": "model", "provider": "p", "model": "m"}},
                    "stream": [],
                    "novel": 1
                }),
            ),
            (
                "assistant/attempt",
                serde_json::json!({"turn": 1, "step": 1, "stream": []}),
                serde_json::json!({"turn": 1, "step": 1, "stream": [], "novel": 1}),
            ),
            (
                "tool/call",
                serde_json::json!({"turn": 1, "step": 1, "callId": "c1", "name": "bash", "arguments": "{}"}),
                serde_json::json!({"turn": 1, "step": 1, "callId": "c1", "name": "bash", "arguments": "{}", "novel": 1}),
            ),
            (
                "tool/result",
                serde_json::json!({
                    "turn": 1,
                    "step": 1,
                    "message": {"id": "t1", "role": "tool", "content": [], "source": {"kind": "tool", "callId": "c1"}, "toolCallId": "c1"}
                }),
                serde_json::json!({
                    "turn": 1,
                    "step": 1,
                    "message": {"id": "t1", "role": "tool", "content": [], "source": {"kind": "tool", "callId": "c1"}, "toolCallId": "c1"},
                    "novel": 1
                }),
            ),
            (
                "request/context",
                serde_json::json!({"provider": "p", "model": "m"}),
                serde_json::json!({"provider": "p", "model": "m", "novel": 1}),
            ),
            (
                "request/header",
                serde_json::json!({
                    "header": {
                        "config": {"provider": "p", "model": "m"}
                    },
                    "reason": "initial"
                }),
                serde_json::json!({
                    "header": {
                        "config": {"provider": "p", "model": "m"}
                    },
                    "reason": "initial",
                    "novel": 1
                }),
            ),
            (
                "session/end-seed",
                serde_json::json!({}),
                serde_json::json!({"novel": 1}),
            ),
        ]
    }

    #[test]
    fn surface_op_replace_beyond_cap_carries_the_value_in_the_refusal() {
        // Phase 7 gate finding: the untagged aggregate erased the failing
        // seq value; the manual impl must let the SessionSeq refusal (with
        // the value) reach the caller.
        let error = serde_json::from_value::<SurfaceOp>(serde_json::json!({
            "op": "replace",
            "startSeq": 9_007_199_254_740_992u64,
            "endSeq": 9_007_199_254_740_992u64
        }))
        .unwrap_err()
        .to_string();
        assert!(
            error.contains("SessionSeq must be a non-negative safe integer, got 9007199254740992"),
            "value-carrying refusal expected, got: {error}"
        );
        assert!(
            !error.contains("did not match any variant"),
            "aggregate erased the value: {error}"
        );
    }

    #[test]
    fn surface_op_malformed_marker_still_reads_as_a_shape_error() {
        // A malformed append marker (a string that is not "append") keeps
        // the shape wording naming the accepted replace object form.
        let error = serde_json::from_value::<SurfaceOp>(serde_json::json!("prepend"))
            .unwrap_err()
            .to_string();
        assert!(
            error.contains("surfaceOp must be \"append\" or a replace object"),
            "shape wording expected, got: {error}"
        );
        // And the append marker still decodes.
        let appended = serde_json::from_value::<SurfaceOp>(serde_json::json!("append"))
            .unwrap_or_else(|_| panic!("append marker must decode"));
        assert_eq!(appended, SurfaceOp::Append(AppendOp));
    }

    /// The header's format-version admission (foundation.md item 14):
    /// deserialization refuses any version but 4, keeping the typed face
    /// aligned with the persistence layer's foreign-format refusal.
    #[test]
    fn session_header_deserialize_admits_only_version_four() {
        let header = serde_json::json!({
            "version": 4, "id": "s-1", "createdAt": 1, "isSeeded": false
        });
        let parsed: SessionHeader = serde_json::from_value(header)
            .unwrap_or_else(|error| panic!("v4 header decodes: {error}"));
        assert_eq!(parsed.version, 4);

        for foreign in [3_u64, 5, 0] {
            let header = serde_json::json!({
                "version": foreign, "id": "s-1", "createdAt": 1, "isSeeded": false
            });
            let error = serde_json::from_value::<SessionHeader>(header)
                .unwrap_err()
                .to_string();
            assert!(
                error.contains("unsupported session format version"),
                "foreign version {foreign} refuses with the format text, got: {error}"
            );
        }
        // Round trip: the serialized shape still carries version 4 verbatim.
        let json = serde_json::to_value(&parsed).unwrap_or_default();
        assert_eq!(json["version"], serde_json::json!(4));
        // Fractionally-equal 4.0: the physical face admits it (bit-equality
        // compare, dsh `version === 4` semantics); the typed face refuses
        // (serde's u64 visitor rejects a floating-point number). No writer
        // produces 4.0 (both fr and dsh serialize the integer), so the
        // asymmetry is cross-face only and lands on the refusal side of the
        // same fail-closed posture — pinned here so a serde change that
        // quietly admits 4.0 is caught.
        let fractional = serde_json::json!({
            "version": 4.0, "id": "s-1", "createdAt": 1, "isSeeded": false
        });
        serde_json::from_value::<SessionHeader>(fractional).unwrap_err();
    }
}
