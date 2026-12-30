// Rust guideline compliant 2026-12-30
//! Tests for the mcp-manager shell descriptor, status shapes and pure
//! service arms.

use std::sync::{Arc, Mutex};

use fr_mcp_core::connection::ConnectionStatus;
use serde_json::json;

use super::{
    EntrySlot, Inner, PLUGIN_NAME, ShellState, descriptor_json, dispatch, route, status_value,
};

fn state_with_disabled() -> ShellState {
    let entry = crate::config::parse_entry(
        "github",
        &json!({ "transport": "stdio", "command": "npx", "enabled": false }),
    )
    .expect("entry");
    let mut inner = Inner::default();
    inner
        .statuses
        .insert("github".to_owned(), json!({ "state": "disabled" }));
    inner
        .entries
        .insert("github".to_owned(), EntrySlot { entry, owner: None });
    let host = fr_wire::vtable::inert_host_exports();
    ShellState {
        link: fr_host_link::HostLink::new(host),
        host,
        inner: Arc::new(Mutex::new(inner)),
    }
}

#[test]
fn the_descriptor_names_the_service_and_the_two_routing_events() {
    let descriptor: serde_json::Value =
        serde_json::from_str(&descriptor_json()).expect("descriptor");
    assert_eq!(descriptor["name"], json!(PLUGIN_NAME));
    assert_eq!(descriptor["provide"], json!(["mcpManager"]));
    assert_eq!(
        descriptor["inject"],
        json!([
            "tools",
            "system-prompt",
            "mcp-resources",
            "attachments",
            "llm"
        ])
    );
    assert_eq!(
        descriptor["listen"],
        json!({ "mcp-tools/route": 1, "mcp-resources/request": 2 })
    );
}

#[test]
fn status_shapes_match_the_dsh_connection_status_union() {
    assert_eq!(
        status_value(&ConnectionStatus::Connecting { attempt: 0 }),
        json!({ "state": "connecting", "attempt": 0 })
    );
    assert_eq!(
        status_value(&ConnectionStatus::Connected {
            tool_count: 2,
            connected_at_ms: 1000,
        }),
        json!({ "state": "connected", "toolCount": 2, "connectedAt": 1000 })
    );
    assert_eq!(
        status_value(&ConnectionStatus::Reconnecting {
            attempt: 1,
            max_attempts: 10,
            next_retry_at_ms: 2000,
            last_error: "boom".to_owned(),
        }),
        json!({
            "state": "reconnecting",
            "attempt": 1,
            "maxAttempts": 10,
            "nextRetryAtMs": 2000,
            "lastError": "boom",
        })
    );
    assert_eq!(
        status_value(&ConnectionStatus::Failed {
            reason: "gave-up",
            last_error: None,
        }),
        json!({ "state": "failed", "reason": "gave-up", "lastError": null })
    );
    assert_eq!(
        status_value(&ConnectionStatus::Closed {
            result: fr_mcp_core::connection::CloseResult::confirmed(),
        }),
        json!({ "state": "closed", "result": { "closeConfirmed": true } })
    );
    assert_eq!(
        status_value(&ConnectionStatus::Closed {
            result: fr_mcp_core::connection::CloseResult {
                close_confirmed: false,
                cleanup_error: Some("MCP cleanup did not settle".to_owned()),
            },
        }),
        json!({
            "state": "closed",
            "result": {
                "closeConfirmed": false,
                "cleanupError": "MCP cleanup did not settle",
            }
        })
    );
}

#[test]
fn list_status_and_when_settled_answer_from_the_manager_state() {
    let state = state_with_disabled();
    let listed =
        dispatch(&state, fr_wire::services::mcp_manager::METHOD_LIST, b"{}").expect("list");
    assert_eq!(
        listed,
        json!({ "servers": [{ "name": "github", "configured": true, "status": { "state": "disabled" } }] })
    );
    let status = dispatch(
        &state,
        fr_wire::services::mcp_manager::METHOD_STATUS,
        br#"{"name":"github"}"#,
    )
    .expect("status");
    assert_eq!(status["status"]["state"], json!("disabled"));
    let unknown = dispatch(
        &state,
        fr_wire::services::mcp_manager::METHOD_STATUS,
        br#"{"name":"absent"}"#,
    )
    .expect_err("unknown");
    assert!(
        unknown.contains("mcp-manager: unknown server \"absent\""),
        "{unknown}"
    );
    let settled = dispatch(
        &state,
        fr_wire::services::mcp_manager::METHOD_WHEN_SETTLED,
        b"{}",
    )
    .expect("settled");
    assert_eq!(settled, json!({ "pending": [] }));
    let restart = dispatch(
        &state,
        fr_wire::services::mcp_manager::METHOD_RESTART,
        br#"{"name":"absent"}"#,
    )
    .expect_err("unknown restart");
    assert!(restart.contains("unknown server"), "{restart}");
    let unregister = dispatch(
        &state,
        fr_wire::services::mcp_manager::METHOD_UNREGISTER,
        br#"{"name":"github"}"#,
    )
    .expect_err("configured cannot unregister");
    assert!(
        unregister.contains("cannot be unregistered"),
        "{unregister}"
    );
    let describe = dispatch(
        &state,
        fr_wire::services::mcp_manager::METHOD_DESCRIBE,
        b"{}",
    )
    .expect("describe");
    assert_eq!(describe["service"], json!("mcpManager"));
}

#[test]
fn routing_passes_non_owned_frames_through() {
    let state = state_with_disabled();
    let frame = br#"{"server":"other","kind":"execute","frame":{},"session":null}"#;
    assert_eq!(route(&state, 1, frame), frame.to_vec());
    let scoped = br#"{"server":"github","kind":"execute","frame":{},"session":"s1"}"#;
    assert_eq!(route(&state, 1, scoped), scoped.to_vec());
    let unknown_event = route(&state, 9, frame);
    assert_eq!(unknown_event, frame.to_vec());
}
