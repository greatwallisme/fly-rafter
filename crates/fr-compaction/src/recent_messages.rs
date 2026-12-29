//! Recent dialogue and tool steps recorded as text inside a compaction
//! checkpoint (dsh `compaction-basic/src/recent-messages.ts` 1:1).

use fr_wire::content::{ContentBlock, FileAttachmentRef, KnownContentBlock};
use fr_wire::ids::ToolCallId;
use fr_wire::message::{KnownMessage, Message, MessageSource};

use crate::types::ToolResultLimits;

/// User-role sources that carry a person's or an external task's input.
const DIALOGUE_SOURCE_KINDS: &[&str] = &[
    "user",
    "user-question-reply",
    "im",
    "agent-message",
    "team-message",
    "goal",
    "schedule",
    "webhook",
];

/// The wire `kind` of one message source.
fn source_kind(source: &MessageSource) -> Option<&str> {
    match source {
        MessageSource::Known(known) => Some(match known {
            fr_wire::message::KnownMessageSource::User { .. } => "user",
            fr_wire::message::KnownMessageSource::Model { .. } => "model",
            fr_wire::message::KnownMessageSource::Tool { .. } => "tool",
            fr_wire::message::KnownMessageSource::SystemPrompt { .. } => "system-prompt",
        }),
        MessageSource::Other(raw) => raw.get("kind").and_then(serde_json::Value::as_str),
    }
}

/// Text of one user message or tool result; an image leaves only its name, a
/// file its handle text.
fn content_text(
    content: &[ContentBlock],
    file_text: &dyn Fn(&FileAttachmentRef) -> String,
) -> String {
    let mut parts: Vec<String> = Vec::new();
    for block in content {
        match block {
            ContentBlock::Known(KnownContentBlock::Text { text }) => parts.push(text.clone()),
            ContentBlock::Known(KnownContentBlock::Image { attachment, .. }) => {
                parts.push(
                    attachment
                        .name
                        .as_ref()
                        .map_or_else(|| "[image]".to_owned(), |name| format!("[image: {name}]")),
                );
            }
            ContentBlock::Known(KnownContentBlock::File { attachment }) => {
                parts.push(file_text(attachment));
            }
            _ => {}
        }
    }
    parts.join("\n").trim().to_owned()
}

/// `text` with its middle replaced by the count of omitted characters when it
/// holds more than `limits.threshold_chars` Unicode code points.
fn cut_middle(text: &str, limits: ToolResultLimits) -> String {
    let threshold = usize::try_from(limits.threshold_chars).unwrap_or(usize::MAX);
    let points: Vec<char> = text.chars().collect();
    if points.len() <= threshold {
        return text.to_owned();
    }
    let head = usize::try_from(limits.head_chars)
        .unwrap_or(usize::MAX)
        .min(points.len());
    let tail = usize::try_from(limits.tail_chars)
        .unwrap_or(usize::MAX)
        .min(points.len() - head);
    let head_text: String = points[..head].iter().collect();
    let tail_text: String = points[points.len() - tail..].iter().collect();
    let omitted = points.len() - head - tail;
    format!("{head_text}\n[... {omitted} characters omitted ...]\n{tail_text}")
}

/// The recorded entries of one message; empty when it is not dialogue. An
/// assistant message lists each tool call with its result from `results`, and
/// leaves out a call whose result is an error unless `failed_tool_calls`.
fn message_entries(
    message: &Message,
    file_text: &dyn Fn(&FileAttachmentRef) -> String,
    limits: ToolResultLimits,
    results: &std::collections::HashMap<ToolCallId, &Message>,
    failed_tool_calls: bool,
) -> Vec<String> {
    let Message::Known(known) = message else {
        return Vec::new();
    };
    match known.as_ref() {
        KnownMessage::User {
            content, source, ..
        } => {
            if !source_kind(source).is_some_and(|kind| DIALOGUE_SOURCE_KINDS.contains(&kind)) {
                return Vec::new();
            }
            let text = content_text(content, file_text);
            if text.is_empty() {
                Vec::new()
            } else {
                vec![format!("[User] {text}")]
            }
        }
        KnownMessage::Assistant { content, .. } => {
            let mut entries = Vec::new();
            let text = content
                .iter()
                .filter_map(|block| match block {
                    ContentBlock::Known(KnownContentBlock::Text { text }) => Some(text.as_str()),
                    _ => None,
                })
                .collect::<Vec<_>>()
                .join("\n");
            let text = text.trim();
            if !text.is_empty() {
                entries.push(format!("[Assistant] {text}"));
            }
            for block in content {
                let ContentBlock::Known(KnownContentBlock::ToolCall {
                    id,
                    name,
                    arguments,
                }) = block
                else {
                    continue;
                };
                let result = results.get(id).copied();
                let failed = result.is_some_and(|result| {
                    matches!(
                        result,
                        Message::Known(known)
                            if matches!(known.as_ref(), KnownMessage::Tool { is_error: Some(true), .. })
                    )
                });
                if failed && !failed_tool_calls {
                    continue;
                }
                entries.push(format!(
                    "[Tool call] {name}({})",
                    cut_middle(arguments, limits)
                ));
                if let Some(result) = result
                    && let Message::Known(known) = result
                    && let KnownMessage::Tool { content, .. } = known.as_ref()
                {
                    let label = if failed {
                        "[Tool error]"
                    } else {
                        "[Tool result]"
                    };
                    let text = cut_middle(&content_text(content, file_text), limits);
                    entries.push(format!("{label} {text}").trim_end().to_owned());
                }
            }
            entries
        }
        KnownMessage::System { .. }
        | KnownMessage::Developer { .. }
        | KnownMessage::Tool { .. } => Vec::new(),
    }
}

/// A copy of `message` whose content is one text block holding `text`.
fn with_text_content(message: &Message, text: &str) -> Message {
    let content = vec![ContentBlock::Known(KnownContentBlock::Text {
        text: text.to_owned(),
    })];
    match message {
        Message::Known(known) => {
            let mut known = known.clone();
            match known.as_mut() {
                KnownMessage::System { content: c, .. }
                | KnownMessage::User { content: c, .. }
                | KnownMessage::Assistant { content: c, .. }
                | KnownMessage::Developer { content: c, .. }
                | KnownMessage::Tool { content: c, .. } => *c = content,
            }
            Message::Known(known)
        }
        Message::Other(raw) => {
            let mut raw = raw.clone();
            raw.insert(
                "content".to_owned(),
                serde_json::to_value(&content).unwrap_or(serde_json::Value::Null),
            );
            Message::Other(raw)
        }
    }
}

/// Record the newest dialogue and tool steps of a compacted span as text.
///
/// Whole messages are taken from the newest backwards until the next one
/// would exceed the budget. An assistant message and the results of its tool
/// calls are taken or left together. A tool call whose result is an error is
/// left out with that result unless `failed_tool_calls`, which records the
/// result as `[Tool error]`; a long tool argument string or result is cut to
/// `limits`.
#[must_use]
pub fn recent_messages(
    messages: &[Message],
    budget_tokens: u64,
    price: &dyn Fn(&Message) -> u64,
    file_text: &dyn Fn(&FileAttachmentRef) -> String,
    limits: ToolResultLimits,
    failed_tool_calls: bool,
) -> Option<String> {
    let mut kept: Vec<String> = Vec::new();
    let mut results: std::collections::HashMap<ToolCallId, &Message> =
        std::collections::HashMap::new();
    let mut used_tokens = 0u64;
    for message in messages.iter().rev() {
        if let Message::Known(known) = message
            && let KnownMessage::Tool { tool_call_id, .. } = known.as_ref()
        {
            results.insert(tool_call_id.clone(), message);
            continue;
        }
        let entries = message_entries(message, file_text, limits, &results, failed_tool_calls);
        if matches!(message, Message::Known(known) if matches!(known.as_ref(), KnownMessage::Assistant { .. }))
        {
            results.clear();
        }
        if entries.is_empty() {
            continue;
        }
        let recorded = entries.join("\n");
        used_tokens = used_tokens.saturating_add(price(&with_text_content(message, &recorded)));
        if used_tokens > budget_tokens {
            break;
        }
        kept.push(recorded);
    }
    if kept.is_empty() {
        return None;
    }
    kept.reverse();
    Some(kept.join("\n\n"))
}

#[cfg(test)]
mod tests;
