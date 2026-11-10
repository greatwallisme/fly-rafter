//! Standard ACP updates derived from committed session events (dsh
//! `acp/src/updates.ts` behavior).
//!
//! Only committed semantics cross this wire: assistant text/thought
//! blocks, generic tool-call lifecycles, and the context occupancy. Raw
//! provider deltas and retry details never appear.

use fr_wire::acp::{AcpContentBlock, SessionUpdate, ToolCallContent};
use fr_wire::content::{ContentBlock, KnownContentBlock};
use fr_wire::event::{AssistantMessageData, ToolCallData, ToolResultData};
use fr_wire::message::Message;
use fr_wire::services::token_meter;
use serde_json::{Value, json};

use crate::content::assistant_block_to_acp;
use crate::error::AcpError;
use crate::link::Link;

/// Converts one committed assistant message and its context usage in
/// block order.
///
/// # Errors
///
/// Returns the internal failure when an assistant image cannot be
/// re-read (the dsh `outputError`).
pub fn assistant_updates(
    link: &dyn Link,
    session_id: &str,
    context_window: Option<u64>,
    data: &AssistantMessageData,
) -> Result<Vec<SessionUpdate>, AcpError> {
    let (message_id, blocks, _) = crate::session::message_content(&data.message);
    let mut updates = Vec::new();
    for block in blocks {
        if let ContentBlock::Known(KnownContentBlock::Reasoning { text }) = block {
            if !text.is_empty() {
                updates.push(SessionUpdate::AgentThoughtChunk {
                    message_id: Some(message_id.to_owned()),
                    content: AcpContentBlock::Text { text: text.clone() },
                });
            }
            continue;
        }
        if let Some(content) = assistant_block_to_acp(link, block)? {
            updates.push(SessionUpdate::AgentMessageChunk {
                message_id: Some(message_id.to_owned()),
                content,
            });
        }
    }
    if data.usage.is_some()
        && let Some(size) = context_window
        && let Some(used) = measure_context(link, session_id)
    {
        updates.push(SessionUpdate::UsageUpdate { used, size });
    }
    Ok(updates)
}

/// Reads the replay meter's total tokens for one session (the dsh
/// `tokenMeter.measure(session).totalTokens`); an absent or refusing
/// meter answers none.
fn measure_context(link: &dyn Link, session_id: &str) -> Option<u64> {
    let reply = link
        .require(
            token_meter::SERVICE_NAME,
            token_meter::METHOD_MEASURE,
            &json!({ "id": session_id }),
        )
        .ok()?;
    reply.get("totalTokens").and_then(Value::as_u64)
}

/// Starts one generic tool lifecycle from the durable call fact.
#[must_use]
pub fn tool_call_update(data: &ToolCallData) -> SessionUpdate {
    SessionUpdate::ToolCall {
        tool_call_id: data.call_id.as_str().to_owned(),
        title: data.name.clone(),
        kind: Some("other".to_owned()),
        status: Some("in_progress".to_owned()),
        raw_input: Some(parse_tool_arguments(&data.arguments)),
    }
}

/// Finishes one generic tool lifecycle from its committed model-facing
/// result.
///
/// # Errors
///
/// Returns the internal failure when a result image cannot be re-read.
pub fn tool_result_update(
    link: &dyn Link,
    data: &ToolResultData,
) -> Result<SessionUpdate, AcpError> {
    let message = &data.message;
    let (_, blocks, is_error) = crate::session::message_content(message);
    let tool_call_id = match message {
        Message::Known(known) => known
            .tool_call_id()
            .map(|id| id.as_str().to_owned())
            .unwrap_or_default(),
        Message::Other(_) => String::new(),
    };
    let mut content = Vec::new();
    for block in blocks {
        if let Some(converted) = assistant_block_to_acp(link, block)? {
            content.push(ToolCallContent::Content { content: converted });
        }
    }
    Ok(SessionUpdate::ToolCallUpdate {
        tool_call_id,
        status: Some(if is_error == Some(true) {
            "failed".to_owned()
        } else {
            "completed".to_owned()
        }),
        content: Some(content),
    })
}

/// Preserves malformed model output as opaque input instead of dropping
/// the call update.
fn parse_tool_arguments(value: &str) -> Value {
    serde_json::from_str(value).unwrap_or_else(|_| Value::String(value.to_owned()))
}
