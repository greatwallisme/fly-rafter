// Rust guideline compliant 2026-12-30
//! Tests for the session-list plugin shell descriptors and envelopes.
use super::*;

#[test]
fn the_descriptor_names_the_face_and_injections() {
    let descriptor: Value = serde_json::from_str(&descriptor_json()).expect("descriptor");
    assert_eq!(descriptor["name"], json!(PLUGIN_NAME));
    assert_eq!(descriptor["provide"], json!([SERVICE_NAME]));
    assert_eq!(descriptor["inject"], json!(INJECTED_SERVICES));
    assert_eq!(
        INJECTED_SERVICES,
        &[
            "tools",
            "session-persistence",
            "session-projections",
            "session-projection-cache",
            "workspace",
            "agent",
        ]
    );
}

#[test]
fn the_tool_rows_match_the_catalog_schemas() {
    let rows = tool_rows();
    assert_eq!(rows[0].0, "list_workspace");
    assert_eq!(rows[1].0, "list_session");
    let session = &rows[1].1;
    assert_eq!(session["name"], json!("list_session"));
    assert_eq!(
        session["description"],
        json!(schema::LIST_SESSION_DESCRIPTION)
    );
    assert_eq!(session["isConcurrencySafe"], json!(true));
    assert_eq!(session["execute"]["service"], json!(SERVICE_NAME));
    assert_eq!(
        session["execute"]["method"],
        json!(METHOD_LIST_SESSION_EXECUTE)
    );
    let workspace = &rows[0].1;
    assert_eq!(
        workspace["presentCall"]["method"],
        json!(METHOD_LIST_WORKSPACE_PRESENT_CALL)
    );
}

#[test]
fn render_emits_one_json_text_block() {
    let reply = render_json_value(&json!([{ "session_id": "s1" }]));
    let blocks: Value = serde_json::from_slice(&reply).expect("blocks");
    assert_eq!(
        blocks,
        json!([{ "type": "text", "text": "[{\"session_id\":\"s1\"}]" }])
    );
}

#[test]
fn the_error_envelope_carries_code_name_and_message() {
    let coded: Value =
        serde_json::from_slice(&error_envelope(&BodyError::args("bad limit"))).expect("json");
    assert_eq!(coded["error"]["code"], json!("INVALID_ARGS"));
    assert_eq!(coded["error"]["name"], json!("ToolArgsError"));
    assert_eq!(coded["error"]["message"], json!("bad limit"));
    let plain: Value =
        serde_json::from_slice(&error_envelope(&BodyError::plain("boom"))).expect("json");
    assert!(plain["error"].get("code").is_none());
    assert_eq!(plain["error"]["name"], json!("Error"));
}

#[test]
fn present_call_carries_the_generic_read_card() {
    assert_eq!(
        present_call("List sessions", &json!({ "limit": 5 })),
        json!({
            "card": "generic",
            "title": "List sessions",
            "kind": "read",
            "rawInput": { "limit": 5 },
        })
    );
}
