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
        SessionEventData::EnvironmentChange(data) => {
            if data.id.is_empty() {
                return Err(AdmissionError::new(
                    "session event environment/change requires a nonempty id",
                ));
            }
            Ok(())
        }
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
            if let MessageSource::Known(KnownMessageSource::SystemPrompt {
                reset, sections, ..
            }) = source
            {
                validate_system_sections(known.content(), *reset, sections.as_deref())?;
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

/// The dsh section-admission rules for a `system/message` source (dsh
/// `validation.ts:226-282`): a `reset` carries `sections`; with sections the
/// content is all text blocks; names are non-empty and unique; a retired
/// record carries no `contentIndex`; every `contentIndex`/`noticeIndex` is a
/// distinct index inside the content. `complete`/`reset` being literally
/// `true` is enforced by the wire type (`TrueOnly`).
fn validate_system_sections(
    content: &[ContentBlock],
    reset: Option<fr_wire::content::TrueOnly>,
    sections: Option<&[fr_wire::message::SystemPromptSectionState]>,
) -> Result<(), AdmissionError> {
    if reset.is_some() && sections.is_none() {
        return Err(AdmissionError::new(
            "session event system-prompt reset requires sections",
        ));
    }
    let Some(sections) = sections else {
        return Ok(());
    };
    if content
        .iter()
        .any(|block| !matches!(block, ContentBlock::Known(KnownContentBlock::Text { .. })))
    {
        return Err(AdmissionError::new(
            "session event system-prompt sections require text-only content",
        ));
    }
    let len = content.len() as u64;
    let mut names = std::collections::HashSet::with_capacity(sections.len());
    let mut indices = std::collections::HashSet::with_capacity(sections.len() * 2);
    for section in sections {
        if section.name.is_empty() || !names.insert(section.name.as_str()) {
            return Err(AdmissionError::new(
                "session event system-prompt sections require nonempty unique names",
            ));
        }
        let content_index = match &section.status {
            fr_wire::message::SystemPromptSectionStatus::Active { content_index, .. } => {
                Some(*content_index)
            }
            fr_wire::message::SystemPromptSectionStatus::Retired { content_index, .. } => {
                if content_index.is_some() {
                    return Err(AdmissionError::new(
                        "session event retired system-prompt section must not carry contentIndex",
                    ));
                }
                None
            }
        };
        for index in content_index
            .into_iter()
            .chain(section.notice_index.iter().flatten().copied())
        {
            if index >= len || !indices.insert(index) {
                return Err(AdmissionError::new(
                    "session event system-prompt section indices must be distinct content indexes",
                ));
            }
        }
    }
    Ok(())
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
    use fr_wire::content::{ContentBlock, KnownContentBlock, RawObject, TrueOnly};
    use fr_wire::event::{
        EnvironmentChangeData, EpochHeader, RequestHeaderData, RequestHeaderReason, SessionEvent,
        SessionEventData, SystemMessageData,
    };
    use fr_wire::ids::{MessageId, SessionSeq};
    use fr_wire::message::{
        KnownMessage, KnownMessageSource, Message, MessageSource, SystemPromptSectionState,
        SystemPromptSectionStatus,
    };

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

    fn system_message(source: MessageSource, content: Vec<ContentBlock>) -> SessionEvent {
        SessionEvent {
            seq: SessionSeq::new(1).unwrap_or_else(|e| panic!("seq rejected: {e}")),
            time: 1,
            data: SessionEventData::SystemMessage(SystemMessageData {
                turn: 1,
                step: 1,
                message: Message::Known(Box::new(KnownMessage::System {
                    id: MessageId::new("sys-1".to_owned()),
                    content,
                    source,
                    extra: RawObject::new(),
                })),
                extra: RawObject::new(),
            }),
            ignorable: None,
            surface_op: None,
            source_event_seqs: None,
        }
    }

    fn text(value: &str) -> ContentBlock {
        ContentBlock::Known(KnownContentBlock::Text {
            text: value.to_owned(),
        })
    }

    fn prompt_source(
        reset: bool,
        sections: Option<Vec<SystemPromptSectionState>>,
    ) -> MessageSource {
        MessageSource::Known(KnownMessageSource::SystemPrompt {
            complete: None,
            reset: reset.then_some(TrueOnly),
            sections,
            extra: RawObject::new(),
        })
    }

    fn section(
        name: &str,
        status: SystemPromptSectionStatus,
        notice_index: Option<Vec<u64>>,
    ) -> SystemPromptSectionState {
        SystemPromptSectionState {
            name: name.to_owned(),
            notice_index,
            status,
        }
    }

    const fn active(order: i64, content_index: u64) -> SystemPromptSectionStatus {
        SystemPromptSectionStatus::Active {
            order,
            content_index,
        }
    }

    const fn retired(order: Option<i64>, content_index: Option<u64>) -> SystemPromptSectionStatus {
        SystemPromptSectionStatus::Retired {
            order,
            content_index,
        }
    }

    fn admissions_error(event: &SessionEvent) -> String {
        validate_event_data(event)
            .expect_err("malformed admissions refuse")
            .to_string()
    }

    #[test]
    fn system_message_sections_follow_the_dsh_admission_rules() {
        // Active records carry order and contentIndex (empty text included);
        // a retired record omits contentIndex and may still carry an older
        // order; both admit, and so does an empty-section reset with empty
        // content (the post-compaction replacement shape).
        let ok = system_message(
            prompt_source(
                true,
                Some(vec![
                    section("a", active(0, 0), None),
                    section("b", retired(Some(1), None), Some(vec![1])),
                ]),
            ),
            vec![text("alpha"), text("notice")],
        );
        validate_event_data(&ok).expect("valid admissions admit");
        let empty = system_message(prompt_source(true, Some(vec![])), vec![]);
        validate_event_data(&empty).expect("an empty reset admits");

        // A retired record carrying contentIndex refuses.
        let bad = system_message(
            prompt_source(
                false,
                Some(vec![section("a", retired(None, Some(0)), None)]),
            ),
            vec![text("x")],
        );
        assert!(
            admissions_error(&bad).contains("must not carry contentIndex"),
            "{}",
            admissions_error(&bad)
        );
        // reset without sections refuses.
        let bad = system_message(prompt_source(true, None), vec![text("x")]);
        assert!(
            admissions_error(&bad).contains("reset requires sections"),
            "{}",
            admissions_error(&bad)
        );
        // Sections over non-text content refuse.
        let mut image = serde_json::Map::new();
        image.insert("type".to_owned(), serde_json::json!("image"));
        let bad = system_message(
            prompt_source(false, Some(vec![section("a", active(0, 0), None)])),
            vec![ContentBlock::Other(image)],
        );
        assert!(
            admissions_error(&bad).contains("text-only content"),
            "{}",
            admissions_error(&bad)
        );
        // Empty and duplicate names refuse.
        let bad = system_message(
            prompt_source(false, Some(vec![section("", active(0, 0), None)])),
            vec![text("x")],
        );
        assert!(admissions_error(&bad).contains("nonempty unique names"));
        let bad = system_message(
            prompt_source(
                false,
                Some(vec![
                    section("a", active(0, 0), None),
                    section("a", active(1, 1), None),
                ]),
            ),
            vec![text("x"), text("y")],
        );
        assert!(admissions_error(&bad).contains("nonempty unique names"));
        // Out-of-range and duplicate indices refuse.
        let bad = system_message(
            prompt_source(false, Some(vec![section("a", active(0, 2), None)])),
            vec![text("x")],
        );
        assert!(admissions_error(&bad).contains("distinct content indexes"));
        let bad = system_message(
            prompt_source(false, Some(vec![section("a", active(0, 0), Some(vec![0]))])),
            vec![text("x")],
        );
        assert!(admissions_error(&bad).contains("distinct content indexes"));
        // `complete` must be literally true: a false value fails the typed
        // source, the source falls to the unknown-kind fallback, and the
        // system-prompt kind check refuses it.
        let mut raw = serde_json::to_value(&ok).expect("serialize system message");
        raw["data"]["message"]["source"]["complete"] = serde_json::json!(false);
        let decoded: SessionEvent =
            serde_json::from_value(raw).expect("the envelope still decodes");
        assert!(
            admissions_error(&decoded).contains("system-prompt source"),
            "{}",
            admissions_error(&decoded)
        );
    }

    #[test]
    fn environment_change_is_a_core_event_whose_id_must_be_non_empty() {
        use crate::vocabulary::{EventVocabulary, refuse_unknown_required};
        use fr_wire::event::event_type;
        let vocabulary = EventVocabulary::core();
        assert!(vocabulary.knows(event_type::ENVIRONMENT_CHANGE));
        let event = |id: &str| SessionEvent {
            seq: SessionSeq::new(1).unwrap_or_else(|e| panic!("seq rejected: {e}")),
            time: 1,
            data: SessionEventData::EnvironmentChange(EnvironmentChangeData {
                id: id.to_owned(),
                extra: RawObject::new(),
            }),
            ignorable: None,
            surface_op: None,
            source_event_seqs: None,
        };
        let ok = event("env-1");
        refuse_unknown_required(std::slice::from_ref(&ok), &vocabulary)
            .expect("the core vocabulary knows environment/change");
        let json = serde_json::to_value(&ok).expect("serialize environment/change");
        assert_eq!(json["type"], serde_json::json!("environment/change"));
        assert_eq!(json["data"]["id"], serde_json::json!("env-1"));
        let back: SessionEvent = serde_json::from_value(json).expect("deserialize");
        assert_eq!(back, ok);
        let error = validate_event_data(&event("")).expect_err("an empty id refuses");
        assert!(
            error
                .to_string()
                .contains("environment/change requires a nonempty id"),
            "{error}"
        );
    }
}
