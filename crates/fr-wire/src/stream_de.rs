//! Streaming deserializers for the wire envelopes that used to buffer a full
//! `serde_json::Value` tree (and serde flatten's `Content` tree) before
//! decoding the typed payload. Session events carry messages, content blocks,
//! and flat data structs through every plugin boundary; building two value
//! trees per event dominated the per-step allocation profile.
//!
//! Fast path relies on the wire order our serializers emit (tag first:
//! `role`, `kind`, `type`) and falls back to the value decoder for arbitrary
//! key order.

use crate::content::{
    ContentBlock, FileAttachmentRef, ImageAttachmentRef, KnownContentBlock, TrueOnly,
};
use crate::event::{
    AssistantAttemptData, AssistantMessageData, DeveloperMessageData, EndSeedData,
    RequestHeaderData, StepBoundsData, SystemMessageData, ToolCallData, ToolResultData,
    TurnEndData, TurnStartData,
};
use crate::ids::MessageId;
use crate::message::{
    KnownMessage, KnownMessageSource, Message, MessageSource, SystemPromptSectionState,
};
use serde::de::{self, IgnoredAny, MapAccess, Visitor};
use serde::{Deserialize, Deserializer};
use serde_json::{Map, Value};

fn value_from_remaining<'de, A: MapAccess<'de>>(
    map: &mut A,
    first_key: Option<String>,
) -> Result<Map<String, Value>, A::Error> {
    let mut object = Map::new();
    if let Some(key) = first_key {
        object.insert(key, map.next_value()?);
    }
    while let Some(key) = map.next_key::<String>()? {
        object.insert(key, map.next_value()?);
    }
    Ok(object)
}

fn content_block_from_value(value: Value) -> Result<ContentBlock, String> {
    let tag = value.get("type").and_then(Value::as_str);
    if tag.is_some_and(|tag| {
        matches!(
            tag,
            "text"
                | "reasoning"
                | "image"
                | "file"
                | "tool-call"
                | "tool-addition"
                | "tool-removal"
        )
    }) {
        let known = KnownContentBlock::deserialize(value).map_err(|error| error.to_string())?;
        return Ok(ContentBlock::Known(known));
    }
    match value {
        Value::Object(object) => Ok(ContentBlock::Other(object)),
        other => Err(format!(
            "a content block must be a JSON object, got {other}"
        )),
    }
}

struct ContentBlockVisitor;

impl<'de> Visitor<'de> for ContentBlockVisitor {
    type Value = ContentBlock;

    fn expecting(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str("a content block object")
    }

    fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Self::Value, A::Error> {
        let Some(first_key) = map.next_key::<String>()? else {
            return Ok(ContentBlock::Other(Map::new()));
        };
        if first_key != "type" {
            let object = value_from_remaining(&mut map, Some(first_key))?;
            return content_block_from_value(Value::Object(object)).map_err(de::Error::custom);
        }
        let tag: String = map.next_value()?;
        if !matches!(
            tag.as_str(),
            "text"
                | "reasoning"
                | "image"
                | "file"
                | "tool-call"
                | "tool-addition"
                | "tool-removal"
        ) {
            let mut object = Map::new();
            object.insert("type".to_owned(), Value::String(tag));
            while let Some(key) = map.next_key::<String>()? {
                object.insert(key, map.next_value()?);
            }
            return Ok(ContentBlock::Other(object));
        }
        let mut text: Option<String> = None;
        let mut image_attachment: Option<ImageAttachmentRef> = None;
        let mut file_attachment: Option<FileAttachmentRef> = None;
        let mut offloaded: Option<Option<TrueOnly>> = None;
        let mut id: Option<crate::ids::ToolCallId> = None;
        let mut name: Option<String> = None;
        let mut arguments: Option<String> = None;
        let mut tool_name: Option<String> = None;
        while let Some(key) = map.next_key::<String>()? {
            match key.as_str() {
                "text" => text = Some(map.next_value()?),
                "attachment" if tag == "image" => image_attachment = Some(map.next_value()?),
                "attachment" if tag == "file" => file_attachment = Some(map.next_value()?),
                "offloaded" => offloaded = Some(map.next_value()?),
                "id" => id = Some(map.next_value()?),
                "name" => name = Some(map.next_value()?),
                "arguments" => arguments = Some(map.next_value()?),
                "toolName" => tool_name = Some(map.next_value()?),
                _ => {
                    let _ignored: IgnoredAny = map.next_value()?;
                }
            }
        }
        let known = match tag.as_str() {
            "text" => KnownContentBlock::Text {
                text: text.ok_or_else(|| de::Error::missing_field("text"))?,
            },
            "reasoning" => KnownContentBlock::Reasoning {
                text: text.ok_or_else(|| de::Error::missing_field("text"))?,
            },
            "image" => KnownContentBlock::Image {
                attachment: image_attachment
                    .ok_or_else(|| de::Error::missing_field("attachment"))?,
                offloaded: offloaded.unwrap_or(None),
            },
            "file" => KnownContentBlock::File {
                attachment: file_attachment
                    .ok_or_else(|| de::Error::missing_field("attachment"))?,
            },
            "tool-call" => KnownContentBlock::ToolCall {
                id: id.ok_or_else(|| de::Error::missing_field("id"))?,
                name: name.ok_or_else(|| de::Error::missing_field("name"))?,
                arguments: arguments.ok_or_else(|| de::Error::missing_field("arguments"))?,
            },
            "tool-addition" => KnownContentBlock::ToolAddition {
                tool_name: tool_name.ok_or_else(|| de::Error::missing_field("toolName"))?,
            },
            "tool-removal" => KnownContentBlock::ToolRemoval {
                tool_name: tool_name.ok_or_else(|| de::Error::missing_field("toolName"))?,
            },
            other => {
                return Err(de::Error::custom(format!(
                    "unknown content block type {other}"
                )));
            }
        };
        Ok(ContentBlock::Known(known))
    }
}

pub fn deserialize_content_block<'de, D: Deserializer<'de>>(
    deserializer: D,
) -> Result<ContentBlock, D::Error> {
    deserializer.deserialize_map(ContentBlockVisitor)
}

fn message_source_from_value(value: Value) -> Result<MessageSource, String> {
    let kind = value.get("kind").and_then(Value::as_str);
    if kind.is_some_and(|kind| matches!(kind, "user" | "model" | "tool" | "system-prompt")) {
        let known = KnownMessageSource::deserialize(value).map_err(|error| error.to_string())?;
        return Ok(MessageSource::Known(known));
    }
    match value {
        Value::Object(object) => Ok(MessageSource::Other(object)),
        other => Err(format!(
            "a message source must be a JSON object, got {other}"
        )),
    }
}

struct MessageSourceVisitor;

impl<'de> Visitor<'de> for MessageSourceVisitor {
    type Value = MessageSource;

    fn expecting(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str("a message source object")
    }

    fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Self::Value, A::Error> {
        let Some(first_key) = map.next_key::<String>()? else {
            return Ok(MessageSource::Other(Map::new()));
        };
        if first_key != "kind" {
            let object = value_from_remaining(&mut map, Some(first_key))?;
            return message_source_from_value(Value::Object(object)).map_err(de::Error::custom);
        }
        let kind: String = map.next_value()?;
        if !matches!(kind.as_str(), "user" | "model" | "tool" | "system-prompt") {
            let mut object = Map::new();
            object.insert("kind".to_owned(), Value::String(kind));
            while let Some(key) = map.next_key::<String>()? {
                object.insert(key, map.next_value()?);
            }
            return Ok(MessageSource::Other(object));
        }
        let fields = KnownSourceFields::read(&mut map, &kind)?;
        let admissions = fields.admissions(&kind);
        if fields.missing_required(&kind) || KnownSourceFields::malformed(admissions.as_ref()) {
            return fields.into_other::<A::Error>(kind);
        }
        let known = fields.into_known::<A::Error>(&kind, admissions)?;
        Ok(MessageSource::Known(known))
    }
}

/// The per-kind fields the streaming decoder collects for a known source
/// kind: the typed keys by kind, plus every other key in `extra`.
struct KnownSourceFields {
    provider: Option<String>,
    model: Option<String>,
    replay_state: Option<Value>,
    call_id: Option<crate::ids::ToolCallId>,
    complete: Option<Value>,
    reset: Option<Value>,
    sections: Option<Value>,
    extra: Map<String, Value>,
}

/// The typed `system-prompt` admissions (`complete`, `reset`, `sections`):
/// each present key parses typed, and a malformed value stays `Err` so the
/// caller keeps the raw record.
type Admissions = (
    Result<Option<TrueOnly>, serde_json::Error>,
    Result<Option<TrueOnly>, serde_json::Error>,
    Result<Option<Vec<SystemPromptSectionState>>, serde_json::Error>,
);

impl KnownSourceFields {
    /// Reads the remaining keys of one known-kind source map.
    fn read<'de, A: MapAccess<'de>>(map: &mut A, kind: &str) -> Result<Self, A::Error> {
        let mut fields = Self {
            provider: None,
            model: None,
            replay_state: None,
            call_id: None,
            complete: None,
            reset: None,
            sections: None,
            extra: Map::new(),
        };
        while let Some(key) = map.next_key::<String>()? {
            match (kind, key.as_str()) {
                ("model", "provider") => fields.provider = Some(map.next_value()?),
                ("model", "model") => fields.model = Some(map.next_value()?),
                ("model", "replayState") => fields.replay_state = map.next_value()?,
                ("tool", "callId") => fields.call_id = Some(map.next_value()?),
                ("system-prompt", "complete") => fields.complete = Some(map.next_value()?),
                ("system-prompt", "reset") => fields.reset = Some(map.next_value()?),
                ("system-prompt", "sections") => fields.sections = Some(map.next_value()?),
                _ => {
                    let value: Value = map.next_value()?;
                    fields.extra.insert(key, value);
                }
            }
        }
        Ok(fields)
    }

    /// The typed admissions of a `system-prompt` source; `None` for every
    /// other kind.
    fn admissions(&self, kind: &str) -> Option<Admissions> {
        (kind == "system-prompt").then(|| {
            let complete = self
                .complete
                .as_ref()
                .map(|value| serde_json::from_value::<TrueOnly>(value.clone()))
                .transpose();
            let reset = self
                .reset
                .as_ref()
                .map(|value| serde_json::from_value::<TrueOnly>(value.clone()))
                .transpose();
            let sections = self
                .sections
                .as_ref()
                .map(|value| serde_json::from_value::<Vec<SystemPromptSectionState>>(value.clone()))
                .transpose();
            (complete, reset, sections)
        })
    }

    /// Whether a typed admission failed to parse (the raw record must stay).
    fn malformed(admissions: Option<&Admissions>) -> bool {
        admissions.is_some_and(|(complete, reset, sections)| {
            complete.is_err() || reset.is_err() || sections.is_err()
        })
    }

    /// Whether a known kind misses a required field.
    fn missing_required(&self, kind: &str) -> bool {
        (kind == "model" && (self.provider.is_none() || self.model.is_none()))
            || (kind == "tool" && self.call_id.is_none())
    }

    /// The original untagged enum falls back to `Other` when a known kind
    /// misses a required field or carries a malformed typed field; preserve
    /// that instead of turning partially-populated sources into hard decode
    /// failures.
    fn into_other<E: de::Error>(self, kind: String) -> Result<MessageSource, E> {
        let mut object = Map::new();
        object.insert("kind".to_owned(), Value::String(kind));
        if let Some(provider) = self.provider {
            object.insert("provider".to_owned(), Value::String(provider));
        }
        if let Some(model) = self.model {
            object.insert("model".to_owned(), Value::String(model));
        }
        if let Some(replay_state) = self.replay_state {
            object.insert("replayState".to_owned(), replay_state);
        }
        if let Some(call_id) = self.call_id {
            object.insert(
                "callId".to_owned(),
                serde_json::to_value(call_id).map_err(de::Error::custom)?,
            );
        }
        for (key, value) in [
            ("complete", self.complete),
            ("reset", self.reset),
            ("sections", self.sections),
        ]
        .into_iter()
        .filter_map(|(key, value)| value.map(|value| (key, value)))
        {
            object.insert(key.to_owned(), value);
        }
        for (key, value) in self.extra {
            object.insert(key, value);
        }
        Ok(MessageSource::Other(object))
    }

    /// Builds the known source (every required field present, every typed
    /// admission parsed).
    fn into_known<E: de::Error>(
        self,
        kind: &str,
        admissions: Option<Admissions>,
    ) -> Result<KnownMessageSource, E> {
        let known = match kind {
            "user" => KnownMessageSource::User { extra: self.extra },
            "model" => KnownMessageSource::Model {
                provider: self.provider.unwrap_or_default(),
                model: self.model.unwrap_or_default(),
                replay_state: self.replay_state,
                extra: self.extra,
            },
            "tool" => KnownMessageSource::Tool {
                call_id: self
                    .call_id
                    .ok_or_else(|| de::Error::missing_field("callId"))?,
                extra: self.extra,
            },
            _ => {
                let (complete, reset, sections) =
                    admissions.unwrap_or((Ok(None), Ok(None), Ok(None)));
                KnownMessageSource::SystemPrompt {
                    complete: complete.map_err(de::Error::custom)?,
                    reset: reset.map_err(de::Error::custom)?,
                    sections: sections.map_err(de::Error::custom)?,
                    extra: self.extra,
                }
            }
        };
        Ok(known)
    }
}

pub fn deserialize_message_source<'de, D: Deserializer<'de>>(
    deserializer: D,
) -> Result<MessageSource, D::Error> {
    deserializer.deserialize_map(MessageSourceVisitor)
}

fn message_from_value(value: Value) -> Result<Message, String> {
    let role = value.get("role").and_then(Value::as_str);
    if role
        .is_some_and(|role| matches!(role, "system" | "user" | "assistant" | "developer" | "tool"))
    {
        let known = KnownMessage::deserialize(value).map_err(|error| error.to_string())?;
        return Ok(Message::Known(Box::new(known)));
    }
    match value {
        Value::Object(object) => Ok(Message::Other(object)),
        other => Err(format!("a message must be a JSON object, got {other}")),
    }
}

struct MessageVisitor;

impl<'de> Visitor<'de> for MessageVisitor {
    type Value = Message;

    fn expecting(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str("a message object")
    }

    fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Self::Value, A::Error> {
        let Some(first_key) = map.next_key::<String>()? else {
            return Ok(Message::Other(Map::new()));
        };
        if first_key != "role" {
            let object = value_from_remaining(&mut map, Some(first_key))?;
            return message_from_value(Value::Object(object)).map_err(de::Error::custom);
        }
        let role: String = map.next_value()?;
        if !matches!(
            role.as_str(),
            "system" | "user" | "assistant" | "developer" | "tool"
        ) {
            let mut object = Map::new();
            object.insert("role".to_owned(), Value::String(role));
            while let Some(key) = map.next_key::<String>()? {
                object.insert(key, map.next_value()?);
            }
            return Ok(Message::Other(object));
        }
        let mut id: Option<MessageId> = None;
        let mut content: Option<Vec<ContentBlock>> = None;
        let mut source: Option<MessageSource> = None;
        let mut tool_call_id: Option<crate::ids::ToolCallId> = None;
        let mut is_error: Option<Option<bool>> = None;
        let mut extra = Map::new();
        while let Some(key) = map.next_key::<String>()? {
            match (role.as_str(), key.as_str()) {
                (_, "id") => id = Some(map.next_value()?),
                (_, "content") => content = Some(map.next_value()?),
                (_, "source") => source = Some(map.next_value()?),
                ("tool", "toolCallId") => tool_call_id = Some(map.next_value()?),
                ("tool", "isError") => is_error = Some(map.next_value()?),
                _ => {
                    let value: Value = map.next_value()?;
                    extra.insert(key, value);
                }
            }
        }
        let id = id.ok_or_else(|| de::Error::missing_field("id"))?;
        let content = content.ok_or_else(|| de::Error::missing_field("content"))?;
        let source = source.ok_or_else(|| de::Error::missing_field("source"))?;
        let known = match role.as_str() {
            "system" => KnownMessage::System {
                id,
                content,
                source,
                extra,
            },
            "user" => KnownMessage::User {
                id,
                content,
                source,
                extra,
            },
            "assistant" => KnownMessage::Assistant {
                id,
                content,
                source,
                extra,
            },
            "developer" => KnownMessage::Developer {
                id,
                content,
                source,
                extra,
            },
            _ => KnownMessage::Tool {
                id,
                content,
                source,
                tool_call_id: tool_call_id.ok_or_else(|| de::Error::missing_field("toolCallId"))?,
                is_error: is_error.unwrap_or(None),
                extra,
            },
        };
        Ok(Message::Known(Box::new(known)))
    }
}

pub fn deserialize_message<'de, D: Deserializer<'de>>(
    deserializer: D,
) -> Result<Message, D::Error> {
    deserializer.deserialize_map(MessageVisitor)
}

macro_rules! flat_data {
    ($name:ident, required { $($rf:ident : $rt:ty => $rk:literal),* $(,)? }, optional { $($of:ident : $ot:ty => $ok:literal = $default:expr),* $(,)? }) => {
        impl<'de> Deserialize<'de> for $name {
            fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
                struct V;
                impl<'de> Visitor<'de> for V {
                    type Value = $name;
                    fn expecting(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                        formatter.write_str(stringify!($name))
                    }
                    fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Self::Value, A::Error> {
                        $(let mut $rf: Option<$rt> = None;)*
                        $(let mut $of: Option<$ot> = Some($default);)*
                        let mut extra = Map::new();
                        while let Some(key) = map.next_key::<String>()? {
                            match key.as_str() {
                                $($rk => $rf = Some(map.next_value()?),)*
                                $($ok => $of = Some(map.next_value()?),)*
                                _ => {
                                    let value: Value = map.next_value()?;
                                    extra.insert(key, value);
                                }
                            }
                        }
                        Ok($name {
                            $($rf: $rf.ok_or_else(|| de::Error::missing_field($rk))?,)*
                            $($of: $of.unwrap_or($default),)*
                            extra,
                        })
                    }
                }
                deserializer.deserialize_map(V)
            }
        }
    };
}

flat_data!(
    TurnStartData,
    required { turn: u64 => "turn" },
    optional {}
);
flat_data!(
    TurnEndData,
    required { turn: u64 => "turn", reason: crate::event::TurnEndReason => "reason" },
    optional {}
);
flat_data!(
    StepBoundsData,
    required { turn: u64 => "turn", step: u64 => "step" },
    optional {}
);
flat_data!(
    DeveloperMessageData,
    required {
        turn: u64 => "turn",
        step: u64 => "step",
        message: Message => "message"
    },
    optional { header_seq: Option<crate::ids::SessionSeq> => "headerSeq" = None }
);
flat_data!(
    SystemMessageData,
    required {
        turn: u64 => "turn",
        step: u64 => "step",
        message: Message => "message"
    },
    optional {}
);
flat_data!(
    AssistantMessageData,
    required {
        turn: u64 => "turn",
        step: u64 => "step",
        message: Message => "message"
    },
    optional {
        stream: Vec<crate::stream::AssistantStreamRecord> => "stream" = Vec::new(),
        usage: Option<crate::call_config::TokenUsage> => "usage" = None,
        interrupted: Option<TrueOnly> => "interrupted" = None
    }
);
flat_data!(
    AssistantAttemptData,
    required { turn: u64 => "turn", step: u64 => "step" },
    optional { stream: Vec<crate::stream::AssistantStreamRecord> => "stream" = Vec::new() }
);
flat_data!(
    ToolCallData,
    required {
        turn: u64 => "turn",
        step: u64 => "step",
        call_id: crate::ids::ToolCallId => "callId",
        name: String => "name",
        arguments: String => "arguments"
    },
    optional {}
);
flat_data!(
    ToolResultData,
    required {
        turn: u64 => "turn",
        step: u64 => "step",
        message: Message => "message"
    },
    optional {
        error: Option<crate::event::ToolResultError> => "error" = None,
        meta: Option<Value> => "meta" = None
    }
);
flat_data!(
    RequestHeaderData,
    required {
        header: crate::event::EpochHeader => "header",
        reason: crate::event::RequestHeaderReason => "reason"
    },
    optional { starts_series: Option<TrueOnly> => "startsSeries" = None }
);
flat_data!(
    EndSeedData,
    required {},
    optional { inherited: Option<TrueOnly> => "inherited" = None }
);
