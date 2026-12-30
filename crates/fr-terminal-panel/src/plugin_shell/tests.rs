// Rust guideline compliant 2026-12-30
//! Tests for the terminal-panel shell descriptor, config, registration
//! rows and the pure render/present/refusal arms.

use fr_host_link::HostLink;
use serde_json::{Value, json};

use super::{
    DEFAULT_MAX_READ_BYTES, METHOD_EXECUTE_LIST, METHOD_PRESENT_READ, METHOD_RENDER_LIST,
    METHOD_RENDER_READ, PLUGIN_NAME, RowConfig, descriptor_json, dispatch, resolve_config,
    tool_registrations,
};

fn link() -> HostLink {
    HostLink::new(fr_wire::vtable::inert_host_exports())
}

fn config() -> RowConfig {
    resolve_config(&json!({})).expect("default config")
}

#[test]
fn the_descriptor_names_the_face_and_the_three_injected_services() {
    let descriptor: Value = serde_json::from_str(&descriptor_json()).expect("descriptor");
    assert_eq!(descriptor["name"], json!(PLUGIN_NAME));
    assert_eq!(descriptor["provide"], json!(["terminal-panel-tool"]));
    assert_eq!(
        descriptor["inject"],
        json!(["tools", "terminals", "session-persistence"])
    );
    assert_eq!(descriptor["listen"], json!({}));
}

#[test]
fn the_config_defaults_and_refuses_invalid_values() {
    let defaults = config();
    assert!(defaults.read_user_terminals);
    assert_eq!(defaults.max_read_bytes as u64, DEFAULT_MAX_READ_BYTES);
    let off = resolve_config(&json!({ "read-user-terminals": false, "max-read-bytes": 1024 }))
        .expect("off config");
    assert!(!off.read_user_terminals);
    assert_eq!(off.max_read_bytes, 1024);
    resolve_config(&json!({ "read-user-terminals": "yes" })).expect_err("bad bool");
    resolve_config(&json!({ "max-read-bytes": 0 })).expect_err("zero bound");
    resolve_config(&json!({ "max-read-bytes": -1 })).expect_err("negative bound");
}

#[test]
fn the_two_tool_rows_carry_the_dsh_descriptions_and_endpoints() {
    let rows = tool_registrations();
    assert_eq!(rows.len(), 2);
    assert_eq!(rows[0]["name"], json!("user_terminal_list"));
    assert_eq!(
        rows[0]["description"],
        json!(crate::domain::LIST_DESCRIPTION)
    );
    assert_eq!(rows[0]["execute"]["method"], json!(METHOD_EXECUTE_LIST));
    assert_eq!(
        rows[0]["output"]["render"]["method"],
        json!(METHOD_RENDER_LIST)
    );
    assert_eq!(rows[1]["name"], json!("user_terminal_read"));
    assert_eq!(
        rows[1]["description"],
        json!(crate::domain::READ_DESCRIPTION)
    );
    assert_eq!(rows[1]["parameters"]["required"], json!(["id"]));
    assert_eq!(
        rows[1]["output"]["render"]["method"],
        json!(METHOD_RENDER_READ)
    );
}

#[test]
fn renders_the_list_and_screen_through_the_endpoint_face() {
    let link = link();
    let config = config();
    let rendered = dispatch(
        &link,
        config,
        METHOD_RENDER_LIST,
        json!({ "value": [{ "id": "t1", "title": "bash", "cwd": "/work", "running": "yes" }] })
            .to_string()
            .as_bytes(),
    )
    .expect("render list");
    let document: Value = serde_json::from_slice(&rendered).expect("render json");
    assert_eq!(
        document,
        json!([{ "type": "text", "text": "t1 · bash · /work · command running: yes" }])
    );
    let rendered = dispatch(
        &link,
        config,
        METHOD_RENDER_READ,
        json!({
            "value": {
                "text": "boom",
                "totalLines": 1,
                "lineBegin": 0,
                "lineEnd": 1,
                "truncated": false,
            }
        })
        .to_string()
        .as_bytes(),
    )
    .expect("render read");
    let document: Value = serde_json::from_slice(&rendered).expect("render json");
    assert_eq!(
        document,
        json!([{ "type": "text", "text": "boom\n[lines: 0-1 of 1]" }])
    );
    let presented = dispatch(
        &link,
        config,
        METHOD_PRESENT_READ,
        br#"{"args":{"id":"t1"}}"#,
    )
    .expect("present read");
    let presented: Value = serde_json::from_slice(&presented).expect("present json");
    assert_eq!(
        presented,
        json!({ "card": "generic", "title": "Read user terminal t1", "kind": "read" })
    );
}

#[test]
fn execute_without_an_agent_refuses_before_any_service_call() {
    let link = link();
    let rendered = dispatch(
        &link,
        config(),
        METHOD_EXECUTE_LIST,
        br#"{"call":{"arguments":{}}}"#,
    )
    .expect("execute reply");
    let document: Value = serde_json::from_slice(&rendered).expect("execute json");
    assert_eq!(
        document["error"]["message"],
        json!("user terminal tools require an initiating agent")
    );
}
