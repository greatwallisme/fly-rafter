//! Append- and restore-side admission checks over typed events (dsh
//! `validateSessionEventData`, `assertMessageEventShape`, and the seed
//! contiguity contract).

#![forbid(unsafe_code)]
use crate::error::AdmissionError;
use fr_wire::content::ContentBlock;
use fr_wire::content::KnownContentBlock;
use fr_wire::event::SessionEvent;
use fr_wire::event::SessionEventData;
use fr_wire::event::event_type;
use fr_wire::message::{KnownMessage, KnownMessageSource, Message, MessageSource};

/// The surface-eligible role each message-producing event type must carry.
fn expected_role(event_type: &str) -> Option<&'static str> {
    match event_type {
        event_type::SYSTEM_MESSAGE => Some("system"),
        event_type::DEVELOPER_MESSAGE => Some("developer"),
        event_type::USER_MESSAGE => Some("user"),
        event_type::ASSISTANT_MESSAGE => Some("assistant"),
        event_type::TOOL_RESULT => Some("tool"),
        _ => None,
    }
}

/// Validates one event's payload invariants (dsh `validateSessionEventData`
/// plus the message-shape checks the seed boundary enforces).
///
/// # Errors
///
/// Returns the owning check's message when role pairing, tool-change
/// block shape, header sequencing, tool-error consistency, or message
/// identity invariants are violated.
pub fn validate_event_data(event: &SessionEvent) -> Result<(), AdmissionError> {
    match &event.data {
        SessionEventData::DeveloperMessage(data) => {
            validate_developer(data.header_seq, &data.message)?;
            validate_coordinates("developer/message", data.turn, data.step)?;
            validate_message_shape(event.event_type(), &data.message)
        }
        SessionEventData::SystemMessage(data) => {
            validate_coordinates("system/message", data.turn, data.step)?;
            validate_message_shape(event.event_type(), &data.message)
        }
        SessionEventData::UserMessage(message) => {
            validate_message_shape(event.event_type(), message)
        }
        SessionEventData::AssistantMessage(data) => {
            validate_message_shape(event.event_type(), &data.message)
        }
        SessionEventData::ToolResult(data) => {
            validate_message_shape(event.event_type(), &data.message)?;
            validate_tool_result(data, &data.message)
        }
        SessionEventData::RequestHeader(data) => validate_request_header(&data.header),
        _ => Ok(()),
    }
}

/// The write-side counterpart of the reader's `request/header` header
/// checks (dsh `validateSessionEventData` -> `assertV4HeaderData`): an
/// empty `tools` array or an empty `adapterDefaults` object must be
/// OMITTED, not written empty. Without this, the wire append path could
/// persist a header the reader then refuses, bricking the session
/// (session.md item 16; gate findings validation-drift /
/// data-lifecycle).
///
/// # Errors
///
/// Returns the dsh refusal wording for either empty shape.
fn validate_request_header(header: &fr_wire::event::EpochHeader) -> Result<(), AdmissionError> {
    if header.tools.as_ref().is_some_and(Vec::is_empty) {
        return Err(AdmissionError::new(
            "session event request/header must omit empty tools",
        ));
    }
    if header.adapter_defaults.as_ref().is_some_and(|defaults| {
        defaults.reasoning_effort.is_none() && defaults.max_tokens.is_none()
    }) {
        return Err(AdmissionError::new(
            "session event request/header must omit empty adapterDefaults",
        ));
    }
    Ok(())
}

fn validate_developer(
    header_seq: Option<fr_wire::ids::SessionSeq>,
    message: &Message,
) -> Result<(), AdmissionError> {
    let blocks = developer_blocks(message)?;
    let mut has_additions = false;
    for block in blocks {
        if let ContentBlock::Known(KnownContentBlock::ToolAddition { tool_name }) = block {
            has_additions = true;
            if tool_name.is_empty() {
                return Err(AdmissionError::new(
                    "session event tool-addition requires a nonempty toolName",
                ));
            }
        }
    }
    // The header reference is required exactly when additions are present.
    if has_additions != header_seq.is_some() {
        return Err(AdmissionError::new(
            "session event requires headerSeq exactly when tool additions are present",
        ));
    }
    Ok(())
}

fn developer_blocks(message: &Message) -> Result<&[ContentBlock], AdmissionError> {
    match message {
        Message::Known(known) if known.role_name() == "developer" => Ok(known.content()),
        _ => Err(AdmissionError::new(
            "session event developer/message and developer role must occur together",
        )),
    }
}

/// Rejects zero turn/step coordinates on the step-message families (the
/// write side of the stored positivity gates; PRD 19.2 item 17 — dsh live
/// appends lack this check, fr refuses at admission time).
fn validate_coordinates(event_type: &str, turn: u64, step: u64) -> Result<(), AdmissionError> {
    if turn == 0 {
        return Err(AdmissionError::new(format!(
            "session event {event_type} turn must be positive"
        )));
    }
    if step == 0 {
        return Err(AdmissionError::new(format!(
            "session event {event_type} step must be positive"
        )));
    }
    Ok(())
}

fn validate_message_shape(event_type: &str, message: &Message) -> Result<(), AdmissionError> {
    let known = match message {
        Message::Known(known) => known.as_ref(),
        Message::Other(_) => {
            return Err(AdmissionError::new(format!(
                "session event {event_type} carries an unknown message role"
            )));
        }
    };
    let role = known.role_name();
    let expected = expected_role(event_type).unwrap_or_default();
    if role != expected {
        return Err(AdmissionError::new(format!(
            "session event {event_type} message must have role \"{expected}\""
        )));
    }
    // The write-side mirror of the stored-check `assert_tool_change`: a
    // tool-change block outside a developer message is admitted live and then
    // refused by the reader on the next open, which would make the log
    // self-unreadable.
    if role != "developer" && has_tool_change_block(known.content()) {
        return Err(AdmissionError::new(format!(
            "session event {event_type} tool-change blocks require developer role"
        )));
    }
    if known.id().as_str().is_empty() {
        return Err(AdmissionError::new(format!(
            "session event {event_type} lacks an identified message"
        )));
    }
    match known {
        KnownMessage::System { source, .. } => {
            if source_kind(source) != Some("system-prompt") {
                return Err(AdmissionError::new(
                    "session event message must have system-prompt source",
                ));
            }
        }
        KnownMessage::Assistant { source, .. } => match source_kind(source) {
            Some("model") => {
                let (provider, model) = model_pair(source).ok_or_else(|| {
                    AdmissionError::new("session event message must have model source")
                })?;
                if provider.is_empty() || model.is_empty() {
                    return Err(AdmissionError::new(
                        "session event message must have model source",
                    ));
                }
            }
            _ => {
                return Err(AdmissionError::new(
                    "session event message must have model source",
                ));
            }
        },
        KnownMessage::Tool {
            source,
            tool_call_id,
            ..
        } => match source_kind(source) {
            Some("tool") => {
                let call = tool_call_id_of(source).ok_or_else(|| {
                    AdmissionError::new("session event message must have tool source")
                })?;
                if call.as_str().is_empty() || &call != tool_call_id {
                    return Err(AdmissionError::new(
                        "session event message has mismatched tool call ids",
                    ));
                }
            }
            _ => {
                return Err(AdmissionError::new(
                    "session event message must have tool source",
                ));
            }
        },
        KnownMessage::User { .. } | KnownMessage::Developer { .. } => {}
    }
    Ok(())
}

fn has_tool_change_block(blocks: &[ContentBlock]) -> bool {
    blocks.iter().any(|block| match block {
        ContentBlock::Known(
            KnownContentBlock::ToolAddition { .. } | KnownContentBlock::ToolRemoval { .. },
        ) => true,
        // A merge-extensible block whose known shape this build does not
        // recognize still carries its `type` discriminator verbatim, and the
        // stored check reads that same text.
        ContentBlock::Other(raw) => matches!(
            raw.get("type").and_then(serde_json::Value::as_str),
            Some("tool-addition" | "tool-removal")
        ),
        ContentBlock::Known(_) => false,
    })
}

const fn source_kind(source: &MessageSource) -> Option<&str> {
    match source {
        MessageSource::Known(known) => match known {
            KnownMessageSource::User { .. } => Some("user"),
            KnownMessageSource::Model { .. } => Some("model"),
            KnownMessageSource::Tool { .. } => Some("tool"),
            KnownMessageSource::SystemPrompt { .. } => Some("system-prompt"),
        },
        MessageSource::Other(_) => None,
    }
}

const fn model_pair(source: &MessageSource) -> Option<(&str, &str)> {
    match source {
        MessageSource::Known(KnownMessageSource::Model {
            provider, model, ..
        }) => Some((provider.as_str(), model.as_str())),
        _ => None,
    }
}

fn tool_call_id_of(source: &MessageSource) -> Option<fr_wire::ids::ToolCallId> {
    match source {
        MessageSource::Known(KnownMessageSource::Tool { call_id, .. }) => Some(call_id.clone()),
        _ => None,
    }
}

fn known_tool_is_error(message: &Message) -> Option<bool> {
    match message {
        Message::Known(known) if known.role_name() == "tool" => known.is_error(),
        _ => None,
    }
}

fn validate_tool_result(
    data: &fr_wire::event::ToolResultData,
    message: &Message,
) -> Result<(), AdmissionError> {
    if data.error.is_some() && known_tool_is_error(message) != Some(true) {
        return Err(AdmissionError::new(
            "session event error requires message.isError === true",
        ));
    }
    Ok(())
}

/// Whether one event type name follows the plugin-record grammar.
///
/// The grammar: `plugin:` followed by slash-separated segments of lowercase
/// letters, digits, `.`, `_`, and `-`, each starting with a letter or digit
/// (dsh types.ts:525).
#[must_use]
pub fn is_plugin_record_type(type_name: &str) -> bool {
    let Some(rest) = type_name.strip_prefix("plugin:") else {
        return false;
    };
    if rest.is_empty() {
        return false;
    }
    rest.split('/').all(|segment| {
        let mut chars = segment.chars();
        match chars.next() {
            Some(first) if first.is_ascii_lowercase() || first.is_ascii_digit() => {}
            _ => return false,
        }
        chars.all(|c| {
            c.is_ascii_lowercase() || c.is_ascii_digit() || c == '.' || c == '_' || c == '-'
        })
    })
}

#[cfg(test)]
mod tests {
    use super::validate_event_data;
    use fr_wire::call_config::{AdapterDefaults, CallConfig};
    use fr_wire::event::{EpochHeader, RequestHeaderData, RequestHeaderReason, SessionEventData};
    use fr_wire::ids::SessionSeq;

    fn header_event(header: EpochHeader) -> fr_wire::event::SessionEvent {
        fr_wire::event::SessionEvent {
            seq: SessionSeq::new(0).expect("seq"),
            time: 0,
            data: SessionEventData::RequestHeader(RequestHeaderData {
                header,
                reason: RequestHeaderReason::Initial,
                starts_series: None,
                extra: fr_wire::content::RawObject::new(),
            }),
            ignorable: None,
            surface_op: None,
            source_event_seqs: None,
        }
    }

    fn config() -> CallConfig {
        serde_json::from_value(serde_json::json!({
            "provider": "p", "model": "m"
        }))
        .expect("config")
    }

    /// P3-16 write side: the append/admission gate must refuse the same
    /// empty shapes the reader refuses, so a wire client cannot persist a
    /// header the reader then rejects (session.md item 16; gate finding
    /// validation-drift).
    #[test]
    fn request_header_admission_refuses_empty_tools_and_adapter_defaults() {
        let empty_tools = header_event(EpochHeader {
            config: config(),
            adapter_defaults: None,
            tools: Some(Vec::new()),
        });
        let error = validate_event_data(&empty_tools).expect_err("empty tools");
        assert!(
            error.to_string().contains("must omit empty tools"),
            "{}",
            error
        );

        let empty_defaults = header_event(EpochHeader {
            config: config(),
            adapter_defaults: Some(AdapterDefaults {
                reasoning_effort: None,
                max_tokens: None,
            }),
            tools: None,
        });
        let error = validate_event_data(&empty_defaults).expect_err("empty adapterDefaults");
        assert!(
            error
                .to_string()
                .contains("must omit empty adapterDefaults"),
            "{}",
            error
        );

        // A well-formed header still passes.
        let ok = header_event(EpochHeader {
            config: config(),
            adapter_defaults: None,
            tools: None,
        });
        validate_event_data(&ok).expect("a valid header admits");
    }
}
