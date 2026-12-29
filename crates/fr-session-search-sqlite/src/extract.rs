//! Semantic field extraction from session event payloads (dsh
//! `session-search-sqlite/extract.ts` 1:1).

use fr_wire::session_search::SessionSearchField;
use serde::Serialize;
use serde_json::Value;

use crate::text::clean_text;

/// Field switches and byte caps that decide what text enters the index.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ExtractionConfig {
    /// Whether `assistant/message` reasoning blocks are extracted.
    pub index_thinking: bool,
    /// Whether `tool/result` text payloads are extracted.
    pub index_tool_results: bool,
    /// Maximum UTF-8 bytes retained per `tool/call` argument string (`0`
    /// disables truncation).
    pub max_tool_call_bytes: usize,
    /// Maximum UTF-8 bytes retained per `tool/result` text payload (`0`
    /// disables truncation).
    pub max_tool_result_bytes: usize,
    /// Maximum UTF-8 bytes retained per prompt, response, or reasoning text
    /// (`0` disables truncation).
    pub max_message_bytes: usize,
}

impl Default for ExtractionConfig {
    fn default() -> Self {
        Self {
            index_thinking: true,
            index_tool_results: false,
            max_tool_call_bytes: 1_048_576,
            max_tool_result_bytes: 4096,
            max_message_bytes: 1_048_576,
        }
    }
}

/// Event types that carry searchable text.
const INDEXED_EVENT_TYPES: [&str; 5] = [
    "session/title",
    "user/message",
    "assistant/message",
    "tool/call",
    "tool/result",
];

/// Event types whose fields the configuration indexes: `tool/result` only
/// when tool results are indexed (dsh `indexedEventTypes`).
#[must_use]
pub fn indexed_event_types(config: &ExtractionConfig) -> Vec<&'static str> {
    INDEXED_EVENT_TYPES
        .into_iter()
        .filter(|kind| *kind != "tool/result" || config.index_tool_results)
        .collect()
}

/// Whether one event type carries searchable text under the configuration.
#[must_use]
pub fn is_indexed_event_type(event_type: &str, config: &ExtractionConfig) -> bool {
    INDEXED_EVENT_TYPES.contains(&event_type)
        && (event_type != "tool/result" || config.index_tool_results)
}

/// Truncates a string to at most `max_bytes` UTF-8 bytes on a valid Unicode
/// scalar boundary (dsh `truncateUtf8`).
#[must_use]
pub fn truncate_utf8(text: &str, max_bytes: usize) -> String {
    if max_bytes == 0 || text.len() <= max_bytes {
        return text.to_owned();
    }
    let mut used = 0usize;
    let mut end = 0usize;
    for ch in text.chars() {
        let bytes = ch.len_utf8();
        if used + bytes > max_bytes {
            break;
        }
        used += bytes;
        end += ch.len_utf8();
    }
    text[..end].to_owned()
}

/// Extracts the searchable fields of one decoded event payload as stored text
/// (dsh `extractEventFields`).
///
/// Only `session/title`, `user/message` from the user (`source.kind` `user`,
/// not harness-injected context), `assistant/message` (`text` and, when
/// configured, `reasoning` blocks), `tool/call`, and, when configured,
/// `tool/result` contribute text.
#[must_use]
pub fn extract_event_fields(
    event_type: &str,
    data: &Value,
    config: &ExtractionConfig,
) -> Vec<(SessionSearchField, String)> {
    if !data.is_object() {
        return Vec::new();
    }
    match event_type {
        "session/title" => stored(
            SessionSearchField::Title,
            data.get("title").and_then(Value::as_str).unwrap_or(""),
            0,
        ),
        "user/message" => {
            if data.pointer("/source/kind").and_then(Value::as_str) != Some("user") {
                return Vec::new();
            }
            stored(
                SessionSearchField::Prompt,
                &text_blocks(data.get("content"), "text").join("\n"),
                config.max_message_bytes,
            )
        }
        "assistant/message" => {
            let content = data.pointer("/message/content");
            let mut fields = stored(
                SessionSearchField::Response,
                &text_blocks(content, "text").join("\n"),
                config.max_message_bytes,
            );
            if config.index_thinking {
                fields.extend(stored(
                    SessionSearchField::Thinking,
                    &text_blocks(content, "reasoning").join("\n"),
                    config.max_message_bytes,
                ));
            }
            fields
        }
        "tool/call" => {
            let name = data
                .get("name")
                .and_then(Value::as_str)
                .unwrap_or("")
                .trim();
            let arguments = data
                .get("arguments")
                .and_then(Value::as_str)
                .map(|text| truncate_utf8(text.trim(), config.max_tool_call_bytes))
                .unwrap_or_default();
            let parts: Vec<&str> = [name, arguments.as_str()]
                .into_iter()
                .filter(|part| !part.is_empty())
                .collect();
            stored(SessionSearchField::ToolCall, &parts.join("\n"), 0)
        }
        "tool/result" => {
            if !config.index_tool_results {
                return Vec::new();
            }
            let mut parts = text_blocks(data.pointer("/message/content"), "text");
            if let Some(error) = data.get("error").filter(|value| value.is_object()) {
                for key in ["code", "reason"] {
                    if let Some(value) = error.get(key).and_then(Value::as_str)
                        && !value.trim().is_empty()
                    {
                        parts.push(value.trim().to_owned());
                    }
                }
            }
            stored(
                SessionSearchField::ToolResult,
                &parts.join("\n"),
                config.max_tool_result_bytes,
            )
        }
        _ => Vec::new(),
    }
}

/// Collects the trimmed text blocks of one content kind.
fn text_blocks(content: Option<&Value>, kind: &str) -> Vec<String> {
    let Some(blocks) = content.and_then(Value::as_array) else {
        return Vec::new();
    };
    blocks
        .iter()
        .filter_map(|block| {
            if block.get("type").and_then(Value::as_str) != Some(kind) {
                return None;
            }
            let text = block.get("text").and_then(Value::as_str)?.trim();
            (!text.is_empty()).then(|| text.to_owned())
        })
        .collect()
}

/// Cleans and bounds one field's text; empty text yields no field.
fn stored(
    field: SessionSearchField,
    raw: &str,
    max_bytes: usize,
) -> Vec<(SessionSearchField, String)> {
    let text = clean_text(&truncate_utf8(raw, max_bytes));
    if text.is_empty() {
        Vec::new()
    } else {
        vec![(field, text)]
    }
}

#[cfg(test)]
mod tests;
