// Rust guideline compliant 2026-12-30
//! Tests for the session-control plugin shell descriptor and row.
use super::*;

#[test]
fn the_descriptor_names_the_face_and_injections() {
    let descriptor: Value = serde_json::from_str(&descriptor_json()).expect("descriptor");
    assert_eq!(descriptor["name"], json!(PLUGIN_NAME));
    assert_eq!(descriptor["provide"], json!([SERVICE_NAME]));
    assert_eq!(
        descriptor["inject"],
        json!(["tools", "agent", "session-persistence", "workspace"])
    );
}

#[test]
fn the_tool_row_matches_the_catalog() {
    let row = tool_registration();
    assert_eq!(row["name"], json!("session_send_message"));
    assert_eq!(row["description"], json!(schema::DESCRIPTION));
    assert_eq!(row["execute"]["service"], json!(SERVICE_NAME));
    assert_eq!(row["execute"]["method"], json!(METHOD_EXECUTE));
    assert_eq!(row["output"]["render"]["method"], json!(METHOD_RENDER));
    assert_eq!(row["presentCall"]["method"], json!(METHOD_PRESENT_CALL));
    assert!(row.get("isConcurrencySafe").is_none());
}

#[test]
fn present_call_carries_the_other_card_and_message_text() {
    assert_eq!(
        present_call(&json!({ "session_id": "recipient", "message": "Review this" })),
        json!({
            "card": "generic",
            "kind": "other",
            "title": "Send message",
            "rawInput": "recipient",
            "content": [{ "type": "text", "text": "Review this" }],
        })
    );
}
