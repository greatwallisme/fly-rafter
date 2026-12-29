use super::*;
use serde_json::json;

fn config() -> ExtractionConfig {
    ExtractionConfig {
        index_thinking: true,
        index_tool_results: true,
        max_tool_call_bytes: 0,
        max_tool_result_bytes: 0,
        max_message_bytes: 0,
    }
}

fn user(content: &Value) -> Value {
    json!({ "source": { "kind": "user" }, "content": content })
}

#[test]
fn extraction_keeps_only_the_searchable_fields() {
    let config = config();
    assert_eq!(
        extract_event_fields("session/title", &json!({ "title": 7 }), &config),
        vec![]
    );
    assert_eq!(
        extract_event_fields(
            "session/title",
            &json!({ "title": "  Plan\n\nA  " }),
            &config
        ),
        vec![(SessionSearchField::Title, "Plan A".to_owned())]
    );
    assert_eq!(
        extract_event_fields("assistant/message", &json!({ "message": "x" }), &config),
        vec![]
    );
    assert_eq!(
        extract_event_fields(
            "assistant/message",
            &json!({ "message": { "content": [
                { "type": "reasoning", "text": "why" },
                { "type": "text", "text": "so" }
            ] } }),
            &config
        ),
        vec![
            (SessionSearchField::Response, "so".to_owned()),
            (SessionSearchField::Thinking, "why".to_owned()),
        ]
    );
    assert_eq!(
        extract_event_fields(
            "assistant/message",
            &json!({ "message": { "content": [{ "type": "reasoning", "text": "why" }] } }),
            &ExtractionConfig {
                index_thinking: false,
                ..config
            }
        ),
        vec![]
    );
    assert_eq!(
        extract_event_fields("tool/call", &json!({ "name": 1, "arguments": 2 }), &config),
        vec![]
    );
    assert_eq!(
        extract_event_fields("tool/call", &json!({ "name": "bash" }), &config),
        vec![(SessionSearchField::ToolCall, "bash".to_owned())]
    );
    assert_eq!(
        extract_event_fields(
            "tool/call",
            &json!({ "name": "bash", "arguments": "{\"command\":\"ls\"}" }),
            &ExtractionConfig {
                max_tool_call_bytes: 4,
                ..config
            }
        ),
        vec![(SessionSearchField::ToolCall, "bash {\"co".to_owned())]
    );
    assert_eq!(
        extract_event_fields("session/title", &Value::Null, &config),
        vec![]
    );
    assert_eq!(
        extract_event_fields("turn/start", &json!({ "turn": 1 }), &config),
        vec![]
    );
}

#[test]
fn extraction_covers_tool_results_and_user_messages() {
    let config = config();
    assert_eq!(
        extract_event_fields(
            "tool/result",
            &json!({ "message": "x", "error": { "code": " ", "reason": 3 } }),
            &config
        ),
        vec![]
    );
    assert_eq!(
        extract_event_fields(
            "tool/result",
            &json!({ "message": { "content": [{ "type": "text", "text": " " }, null] } }),
            &config
        ),
        vec![]
    );
    assert_eq!(
        extract_event_fields(
            "tool/result",
            &json!({ "error": { "code": "E", "reason": "broke" } }),
            &config
        ),
        vec![(SessionSearchField::ToolResult, "E broke".to_owned())]
    );
    assert_eq!(
        extract_event_fields(
            "tool/result",
            &json!({ "error": { "code": "E" } }),
            &ExtractionConfig {
                max_tool_result_bytes: 1,
                ..config
            }
        ),
        vec![(SessionSearchField::ToolResult, "E".to_owned())]
    );
    assert_eq!(
        extract_event_fields(
            "tool/result",
            &json!({ "error": { "code": "😀" } }),
            &ExtractionConfig {
                max_tool_result_bytes: 1,
                ..config
            }
        ),
        vec![]
    );
    assert_eq!(
        extract_event_fields(
            "tool/result",
            &json!({ "error": { "code": "E" } }),
            &ExtractionConfig {
                index_tool_results: false,
                ..config
            }
        ),
        vec![]
    );
}

#[test]
fn extraction_covers_user_messages() {
    let config = config();
    assert_eq!(
        extract_event_fields("user/message", &json!({ "content": [] }), &config),
        vec![]
    );
    assert_eq!(
        extract_event_fields("user/message", &user(&json!("x")), &config),
        vec![]
    );
    assert_eq!(
        extract_event_fields(
            "user/message",
            &json!({ "source": "user", "content": [] }),
            &config
        ),
        vec![]
    );
    assert_eq!(
        extract_event_fields(
            "user/message",
            &user(&json!([{ "type": "text", "text": " " }, null])),
            &config
        ),
        vec![]
    );
    assert_eq!(
        extract_event_fields(
            "user/message",
            &user(&json!([
                { "type": "text", "text": " a " },
                { "type": "text", "text": "b" }
            ])),
            &config
        ),
        vec![(SessionSearchField::Prompt, "a b".to_owned())]
    );
    assert_eq!(
        extract_event_fields(
            "user/message",
            &user(&json!([{ "type": "text", "text": "abcdef" }])),
            &ExtractionConfig {
                max_message_bytes: 3,
                ..config
            }
        ),
        vec![(SessionSearchField::Prompt, "abc".to_owned())]
    );
}

#[test]
fn truncation_keeps_code_point_boundaries() {
    assert_eq!(truncate_utf8("héllo", 0), "héllo");
    assert_eq!(truncate_utf8("héllo", 2), "h");
    assert_eq!(truncate_utf8("a😀b", 5), "a😀");
}
