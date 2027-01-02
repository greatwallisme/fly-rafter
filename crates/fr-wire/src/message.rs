//! Conversation messages and producer sources, verbatim to dsh `dsh-llm`
//! message.ts wire shapes.
//!
//! Both layers are merge-extensible: unknown producer kinds round-trip
//! through the `MessageSource::Other` fallback, unknown roles through
//! `Message::Other`, and known kinds and roles retain producer-added
//! fields via `#[serde(flatten)]` — a newer writer's log is never
//! silently reshaped.

use crate::content::{ContentBlock, RawObject, TrueOnly};
use crate::ids::{MessageId, ToolCallId};
use serde::{Deserialize, Serialize};

/// One named contribution to a `snapshot`-form context, in assembly order.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ContextSnapshotSection {
    /// The contributing subsystem's name.
    pub name: String,
    /// That contribution's model-facing text, exactly as assembled.
    pub text: String,
}

/// A known message source, tagged by the wire key `kind`. Producer-added
/// fields ride along through `extra` so known kinds stay verbatim too.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum KnownMessageSource {
    /// A direct human prompt or a producer-supplied context message.
    #[serde(rename = "user")]
    #[serde(rename_all = "camelCase")]
    User {
        /// Producer-added source fields, retained verbatim.
        #[serde(flatten)]
        extra: RawObject,
    },
    /// A model-produced assistant source with adapter-private replay state.
    #[serde(rename = "model")]
    #[serde(rename_all = "camelCase")]
    Model {
        /// Provider route that produced the message.
        provider: String,
        /// Provider model id that produced the message.
        model: String,
        /// Lossless-JSON adapter state needed to replay the response.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        replay_state: Option<serde_json::Value>,
        /// Producer-added source fields, retained verbatim.
        #[serde(flatten)]
        extra: RawObject,
    },
    /// A tool-role source carrying the answered call id.
    #[serde(rename = "tool")]
    #[serde(rename_all = "camelCase")]
    Tool {
        /// Provider-issued id of the tool call this source answers.
        call_id: ToolCallId,
        /// Producer-added source fields, retained verbatim.
        #[serde(flatten)]
        extra: RawObject,
    },
    /// A rendered system prompt attributed to the system-prompt producer.
    ///
    /// Section admissions (dsh `SystemPromptMessageSource`,
    /// `packages/llm/llm/src/message.ts:34-62`): `sections` attributes
    /// canonical text and optional notices to source ids and is absent on
    /// legacy whole-prompt messages; `reset` supersedes every earlier
    /// admitted source (omission means a delta); `complete` marks the
    /// exclusive guidance from this message on.
    #[serde(rename = "system-prompt")]
    #[serde(rename_all = "camelCase")]
    SystemPrompt {
        /// `complete`: exclusive guidance from this message on.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        complete: Option<TrueOnly>,
        /// `reset`: supersedes all earlier admitted sources.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        reset: Option<TrueOnly>,
        /// Per-source section attribution.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        sections: Option<Vec<SystemPromptSectionState>>,
        /// Producer-added source extra fields, retained verbatim.
        #[serde(flatten)]
        extra: RawObject,
    },
}

/// One admitted system-prompt section's state.
///
/// dsh `SystemPromptSectionState` (`packages/llm/llm/src/message.ts:34-45`):
/// an active record carries `order` and `contentIndex` (the content block
/// holding the section text, present even for empty text); a retirement
/// record omits both.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SystemPromptSectionState {
    /// The contributing source's name (non-empty, unique within a message).
    pub name: String,
    /// Content block indexes holding this section's notices.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub notice_index: Option<Vec<u64>>,
    /// Active or retired.
    #[serde(flatten)]
    pub status: SystemPromptSectionStatus,
}

/// Whether an admitted system-prompt section is active or retired (the dsh
/// `SystemPromptSectionState` union, tagged by `state`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "state", rename_all = "camelCase")]
pub enum SystemPromptSectionStatus {
    /// Active: attributed text sits at `contentIndex`.
    #[serde(rename_all = "camelCase")]
    Active {
        /// The section's order among the message's sources (signed: the
        /// harness identity sits at -1000).
        order: i64,
        /// Index of the content block holding the section text.
        content_index: u64,
    },
    /// Retired: the named source no longer applies; readers ignore an
    /// `order` that older retirement records carry, and admission refuses a
    /// retired record that carries `contentIndex`.
    #[serde(rename_all = "camelCase")]
    Retired {
        /// Present only on older retirement records.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        order: Option<i64>,
        /// Must be absent on a retired record.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        content_index: Option<u64>,
    },
}

/// One message source: a known kind, or an unknown producer kind retained
/// verbatim (dsh merge-extensible; consumers fall through unknown kinds).
#[expect(
    clippy::derive_partial_eq_without_eq,
    reason = "the Other fallback embeds serde_json::Map (f64-containing Value), so Eq is not derivable"
)]
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(untagged)]
pub enum MessageSource {
    /// A known producer kind.
    Known(KnownMessageSource),
    /// An unknown producer kind, retained verbatim.
    Other(RawObject),
}

/// Source aliases used by the role-specific message envelopes.
pub type Source = MessageSource;
/// The model source envelope of an assistant message.
pub type ModelSource = KnownMessageSource;
/// A system-prompt source; admission enforces the kind.
pub type SystemPromptSource = MessageSource;
/// A user-source envelope; admission enforces the kind.
pub type UserSource = MessageSource;
/// A tool-source envelope; admission enforces the kind.
pub type ToolSource = MessageSource;

/// A conversation message, tagged by the wire key `role`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "role", rename_all = "camelCase")]
pub enum KnownMessage {
    /// A rendered system prompt; empty content sends no prompt.
    #[serde(rename = "system")]
    #[serde(rename_all = "camelCase")]
    System {
        /// Stable identity preserved across every representation boundary.
        id: MessageId,
        /// Exact model-facing blocks; empty content records "no system prompt".
        content: Vec<ContentBlock>,
        /// Producer source; always the system-prompt kind for this role.
        source: MessageSource,
        /// Producer-added message fields, retained verbatim.
        #[serde(flatten)]
        extra: RawObject,
    },
    /// A user-role message.
    #[serde(rename = "user")]
    #[serde(rename_all = "camelCase")]
    User {
        /// Stable identity.
        id: MessageId,
        /// Exact model-facing blocks.
        content: Vec<ContentBlock>,
        /// Producer source supplied by the producer.
        source: MessageSource,
        /// Producer-added message fields, retained verbatim.
        #[serde(flatten)]
        extra: RawObject,
    },
    /// A model-produced assistant message.
    #[serde(rename = "assistant")]
    #[serde(rename_all = "camelCase")]
    Assistant {
        /// Stable identity.
        id: MessageId,
        /// Exact model-facing blocks.
        content: Vec<ContentBlock>,
        /// Producer source; always the model kind for this role.
        source: MessageSource,
        /// Producer-added message fields, retained verbatim.
        #[serde(flatten)]
        extra: RawObject,
    },
    /// Incremental agent session changes in conversation order.
    #[serde(rename = "developer")]
    #[serde(rename_all = "camelCase")]
    Developer {
        /// Stable identity.
        id: MessageId,
        /// Exact model-facing blocks (tool additions and removals today).
        content: Vec<ContentBlock>,
        /// Producer source supplied by the producer.
        source: MessageSource,
        /// Producer-added message fields, retained verbatim.
        #[serde(flatten)]
        extra: RawObject,
    },
    /// A first-class tool-role message carrying one tool result.
    #[serde(rename = "tool")]
    #[serde(rename_all = "camelCase")]
    Tool {
        /// Stable identity.
        id: MessageId,
        /// Exact model-facing blocks.
        content: Vec<ContentBlock>,
        /// Producer source; always the tool kind for this role.
        source: MessageSource,
        /// Provider-issued id of the tool call this message answers.
        tool_call_id: ToolCallId,
        /// Whether the tool invocation failed (dsh `ToolResultMessage.isError`:
        /// optional on read, always written by the producer).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        is_error: Option<bool>,
        /// Producer-added message fields, retained verbatim.
        #[serde(flatten)]
        extra: RawObject,
    },
}

impl<'de> Deserialize<'de> for MessageSource {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        crate::stream_de::deserialize_message_source(deserializer)
    }
}

/// A durable conversation message: known role, or unknown role retained
/// verbatim (dsh message map is closed over persisted roles; the fallback
/// exists so a newer writer's log is never silently reshaped).
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(untagged)]
pub enum Message {
    /// A known role, boxed: the message payload dwarfs the verbatim fallback
    /// and `SessionEvent` embeds this enum on every log line.
    Known(Box<KnownMessage>),
    /// An unknown role or shape, retained verbatim.
    Other(RawObject),
}

impl<'de> Deserialize<'de> for Message {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        crate::stream_de::deserialize_message(deserializer)
    }
}

impl KnownMessage {
    /// The wire `role` tag of this message.
    #[must_use]
    pub const fn role_name(&self) -> &'static str {
        match self {
            Self::System { .. } => "system",
            Self::User { .. } => "user",
            Self::Assistant { .. } => "assistant",
            Self::Developer { .. } => "developer",
            Self::Tool { .. } => "tool",
        }
    }

    /// The message's stable identity.
    #[must_use]
    pub const fn id(&self) -> &MessageId {
        match self {
            Self::System { id, .. }
            | Self::User { id, .. }
            | Self::Assistant { id, .. }
            | Self::Developer { id, .. }
            | Self::Tool { id, .. } => id,
        }
    }

    /// The exact model-facing blocks.
    #[must_use]
    pub fn content(&self) -> &[ContentBlock] {
        match self {
            Self::System { content, .. }
            | Self::User { content, .. }
            | Self::Assistant { content, .. }
            | Self::Developer { content, .. }
            | Self::Tool { content, .. } => content,
        }
    }

    /// The producer source.
    #[must_use]
    pub const fn source(&self) -> &MessageSource {
        match self {
            Self::System { source, .. }
            | Self::User { source, .. }
            | Self::Assistant { source, .. }
            | Self::Developer { source, .. }
            | Self::Tool { source, .. } => source,
        }
    }

    /// The tool-call identity of a tool-role message, if this is one.
    #[must_use]
    pub const fn tool_call_id(&self) -> Option<&ToolCallId> {
        match self {
            Self::Tool { tool_call_id, .. } => Some(tool_call_id),
            _ => None,
        }
    }

    /// Whether the tool invocation failed; `None` off the tool role.
    #[must_use]
    pub const fn is_error(&self) -> Option<bool> {
        match self {
            Self::Tool { is_error, .. } => *is_error,
            _ => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::content::KnownContentBlock;

    fn user_message() -> KnownMessage {
        KnownMessage::User {
            id: MessageId::new("m-1"),
            content: vec![ContentBlock::Known(KnownContentBlock::Text {
                text: "hello".to_owned(),
            })],
            source: MessageSource::Known(KnownMessageSource::User {
                extra: RawObject::new(),
            }),
            extra: RawObject::new(),
        }
    }

    #[test]
    fn user_message_round_trips_with_verbatim_role_and_source() {
        let json = serde_json::to_value(user_message()).unwrap_or_else(|_| serde_json::Value::Null);
        assert_eq!(
            json.get("role").and_then(serde_json::Value::as_str),
            Some("user")
        );
        let source = json
            .get("source")
            .unwrap_or_else(|| panic!("source present"));
        assert_eq!(
            source.get("kind").and_then(serde_json::Value::as_str),
            Some("user")
        );
        let back: Message = serde_json::from_value(json).unwrap_or_else(|_| panic!("round trip"));
        assert_eq!(back, Message::Known(Box::new(user_message())));
    }

    #[test]
    fn tool_message_wires_tool_call_id_camel_case() {
        let message = KnownMessage::Tool {
            id: MessageId::new("m-2"),
            content: vec![],
            source: MessageSource::Known(KnownMessageSource::Tool {
                call_id: ToolCallId::new("c-1"),
                extra: RawObject::new(),
            }),
            tool_call_id: ToolCallId::new("c-1"),
            is_error: Some(true),
            extra: RawObject::new(),
        };
        let json = serde_json::to_value(&message).unwrap_or_else(|_| serde_json::Value::Null);
        assert_eq!(
            json.get("toolCallId").and_then(serde_json::Value::as_str),
            Some("c-1")
        );
        assert_eq!(json.get("isError"), Some(&serde_json::Value::Bool(true)));
        let clean = KnownMessage::Tool {
            id: MessageId::new("m-3"),
            content: vec![],
            source: MessageSource::Known(KnownMessageSource::Tool {
                call_id: ToolCallId::new("c-2"),
                extra: RawObject::new(),
            }),
            tool_call_id: ToolCallId::new("c-2"),
            is_error: Some(false),
            extra: RawObject::new(),
        };
        let json = serde_json::to_value(&clean).unwrap_or_else(|_| serde_json::Value::Null);
        assert_eq!(json.get("isError"), Some(&serde_json::Value::Bool(false)));
        let back: Message =
            serde_json::from_value(json).unwrap_or_else(|_| panic!("false isError round-trips"));
        assert_eq!(back, Message::Known(Box::new(clean)));
    }

    #[test]
    fn known_role_retains_producer_added_fields() {
        let mut extra = RawObject::new();
        extra.insert(
            "producer".to_owned(),
            serde_json::json!({"seq": 7, "kind": "plugin/recorder"}),
        );
        let message = KnownMessage::User {
            id: MessageId::new("m-4"),
            content: vec![ContentBlock::Known(KnownContentBlock::Text {
                text: "hi".to_owned(),
            })],
            source: MessageSource::Known(KnownMessageSource::User {
                extra: RawObject::new(),
            }),
            extra,
        };
        let json = serde_json::to_value(&message).unwrap_or_else(|_| serde_json::Value::Null);
        assert_eq!(
            json.get("producer").and_then(serde_json::Value::as_object),
            Some(
                &serde_json::json!({"seq": 7, "kind": "plugin/recorder"})
                    .as_object()
                    .expect("object")
                    .clone()
            )
        );
        let back: Message =
            serde_json::from_value(json.clone()).unwrap_or_else(|_| panic!("round trip"));
        assert_eq!(back, Message::Known(Box::new(message)));
        assert_eq!(
            serde_json::to_value(&back).unwrap_or_else(|_| serde_json::Value::Null),
            json
        );
    }

    #[test]
    fn unknown_role_is_retained_verbatim() {
        let raw = serde_json::json!({
            "role": "plugin/ledger",
            "id": "m-3",
            "content": [],
            "source": {"kind": "plugin/recorder"}
        });
        let message: Message =
            serde_json::from_value(raw.clone()).unwrap_or_else(|_| panic!("retained"));
        match &message {
            Message::Other(obj) => assert_eq!(
                obj.get("role").and_then(serde_json::Value::as_str),
                Some("plugin/ledger")
            ),
            Message::Known(_) => panic!("unknown role must not parse as known"),
        }
        assert_eq!(
            serde_json::to_value(&message).unwrap_or_else(|_| serde_json::Value::Null),
            raw
        );
    }

    #[test]
    fn system_prompt_sections_decode_camel_case_active_and_retired_rows() {
        let source: MessageSource = serde_json::from_value(serde_json::json!({
            "kind": "system-prompt",
            "sections": [
                { "name": "harness:identity", "order": -1000, "state": "active", "contentIndex": 0 },
                { "name": "retired", "state": "retired" }
            ]
        }))
        .expect("sections decode");
        let MessageSource::Known(KnownMessageSource::SystemPrompt {
            sections: Some(sections),
            ..
        }) = source
        else {
            panic!("sections source must decode as known");
        };
        assert!(matches!(
            sections[0].status,
            SystemPromptSectionStatus::Active {
                order: -1000,
                content_index: 0
            }
        ));
        assert!(matches!(
            sections[1].status,
            SystemPromptSectionStatus::Retired { .. }
        ));
    }
}

#[cfg(test)]
mod key_order_tests {
    use super::*;

    fn user_message(extra: RawObject) -> Message {
        Message::Known(Box::new(KnownMessage::User {
            id: crate::ids::MessageId::new("m-1"),
            content: vec![crate::content::ContentBlock::Known(
                crate::content::KnownContentBlock::Text {
                    text: "hi".to_owned(),
                },
            )],
            source: MessageSource::Known(KnownMessageSource::User { extra }),
            extra: RawObject::new(),
        }))
    }

    /// The key-order fact (foundation.md item 11): a message carrying
    /// producer-added fields re-encodes with those fields appended after
    /// the fixed fields, so the encoding differs from an original write
    /// that put them elsewhere. This is a documented `serde(flatten)`
    /// property, not a defect: the byte-reproducibility anchor
    /// (`golden_session`) compares field-path sets and message semantics,
    /// not key order, so nothing misreports. This pin keeps the property
    /// observable so a serde upgrade that silently changes it is caught.
    #[test]
    fn extra_fields_re_encode_after_the_fixed_fields() {
        let mut extra = RawObject::new();
        extra.insert("zFirst".to_owned(), serde_json::json!(1));
        extra.insert("aSecond".to_owned(), serde_json::json!(2));
        let json = serde_json::to_value(user_message(extra)).unwrap_or_default();
        let keys = json
            .as_object()
            .expect("message encodes to an object")
            .keys();
        // The envelope's fixed fields lead; producer extras live inside
        // `source` (the message-envelope fields are a closed set; extras
        // ride the source object, where flatten appends them after the
        // fixed `kind` in insertion order — a documented serde-flatten
        // property, not a key-order hazard: the byte-reproducibility
        // anchor (golden_session) compares field-path sets and message
        // semantics, not key order, so nothing misreports. This pin keeps
        // the property observable so a serde upgrade that silently changes
        // it is caught.)
        let source = json.get("source").expect("source object");
        let source_keys: Vec<&String> = source
            .as_object()
            .expect("source encodes to an object")
            .keys()
            .collect();
        assert_eq!(
            source_keys,
            ["kind", "zFirst", "aSecond"],
            "flatten appends producer extras after the fixed fields"
        );
        let envelope_keys: Vec<&String> = keys.into_iter().filter(|key| *key != "source").collect();
        assert_eq!(
            envelope_keys,
            ["role", "id", "content"],
            "the message envelope carries exactly its fixed fields"
        );
    }
}
