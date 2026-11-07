// Rust guideline compliant 2026-11-07
//! The model-visible text projection of MCP content arrays (dsh
//! `tools.ts:449-511` 1:1).
//!
//! Text blocks join with `\n`; every other block shape carries its
//! verbatim notice; images ride the not-admitted default notice (the
//! durable admission path needs the model route on the wire, the
//! recorded M1 wire gap).

use serde_json::Value;

/// Extracts the single model-visible string from one MCP content array.
///
/// Text blocks join with `\n`; resource links, audio, embedded
/// resources, unknown types, non-object blocks, and the empty-content
/// notice are verbatim; images ride the not-admitted default notice.
#[must_use]
pub fn extract_text(content: &[Value], tool_name: &str) -> String {
    let mut parts: Vec<String> = Vec::new();
    for block in content {
        let Some(object) = block.as_object() else {
            parts.push("[unsupported MCP content block: expected an object]".to_owned());
            continue;
        };
        let block_type = object
            .get("type")
            .and_then(Value::as_str)
            .unwrap_or_default();
        match block_type {
            "text" => {
                if let Some(text) = object.get("text").and_then(Value::as_str) {
                    parts.push(text.to_owned());
                }
            }
            "image" => {
                let media_type = object
                    .get("mimeType")
                    .and_then(Value::as_str)
                    .unwrap_or("unknown media type");
                parts.push(format!(
                    "[image unavailable: {media_type}; this result was not admitted to durable model context; raw image data remains available to programmatic callers]"
                ));
            }
            "resource_link" => {
                let name = object.get("name").and_then(Value::as_str);
                let uri = object.get("uri").and_then(Value::as_str);
                match (name, uri) {
                    (Some(name), Some(uri)) => parts.push(format!("Resource link: {name} ({uri})")),
                    _ => parts.push(
                        "[resource link unavailable: the MCP block is missing its name or URI]"
                            .to_owned(),
                    ),
                }
            }
            "audio" => {
                let media_type = object
                    .get("mimeType")
                    .and_then(Value::as_str)
                    .unwrap_or("unknown media type");
                parts.push(format!(
                    "[audio result unsupported: {media_type}; raw audio data remains available to programmatic callers]"
                ));
            }
            "resource" => {
                parts.push(
                    "[embedded resource unsupported; raw resource data remains available to programmatic callers]"
                        .to_owned(),
                );
            }
            other => {
                parts.push(format!("[unsupported MCP content type: {other}]"));
            }
        }
    }
    if parts.is_empty() {
        return format!("({tool_name} returned no model-visible content)");
    }
    parts.join("\n")
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::extract_text;

    #[test]
    fn content_blocks_project_verbatim() {
        let text = extract_text(
            &[
                json!({ "type": "text", "text": "hello" }),
                json!({ "type": "text", "text": "world" }),
            ],
            "tool",
        );
        assert_eq!(text, "hello\nworld");
        assert_eq!(
            extract_text(
                &[json!({ "type": "resource_link", "name": "n", "uri": "u" })],
                "t"
            ),
            "Resource link: n (u)"
        );
        assert_eq!(
            extract_text(&[json!({ "type": "resource_link", "name": "n" })], "t"),
            "[resource link unavailable: the MCP block is missing its name or URI]"
        );
        assert_eq!(
            extract_text(&[json!({ "type": "audio", "mimeType": "audio/wav" })], "t"),
            "[audio result unsupported: audio/wav; raw audio data remains available to programmatic callers]"
        );
        assert_eq!(
            extract_text(&[json!({ "type": "resource" })], "t"),
            "[embedded resource unsupported; raw resource data remains available to programmatic callers]"
        );
        assert_eq!(
            extract_text(&[json!({ "type": "mystery" })], "t"),
            "[unsupported MCP content type: mystery]"
        );
        assert_eq!(
            extract_text(&[json!("primitive")], "t"),
            "[unsupported MCP content block: expected an object]"
        );
        assert_eq!(
            extract_text(
                &[json!({ "type": "image", "mimeType": "image/png", "data": "AAAA" })],
                "t"
            ),
            "[image unavailable: image/png; this result was not admitted to durable model context; raw image data remains available to programmatic callers]"
        );
    }

    #[test]
    fn empty_content_placeholder_uses_the_tool_name() {
        assert_eq!(
            extract_text(&[], "raw-tool"),
            "(raw-tool returned no model-visible content)"
        );
    }
}
