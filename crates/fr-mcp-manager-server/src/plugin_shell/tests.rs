// Rust guideline compliant 2026-12-30
//! Tests for the mcp-manager server-row shell.

use serde_json::json;

use super::{descriptor_json, split_row_config};

#[test]
fn the_descriptor_injects_the_manager_and_provides_nothing() {
    let descriptor: serde_json::Value =
        serde_json::from_str(&descriptor_json()).expect("descriptor");
    assert_eq!(descriptor["name"], json!("fr-mcp-manager-server"));
    assert_eq!(descriptor["provide"], json!([]));
    assert_eq!(descriptor["inject"], json!(["mcpManager"]));
}

#[test]
fn splits_the_server_name_from_the_entry_fields() {
    let (name, entry) = split_row_config(&json!({
        "server-name": "github",
        "transport": "stdio",
        "command": "npx",
    }))
    .expect("split");
    assert_eq!(name, "github");
    assert_eq!(entry, json!({ "transport": "stdio", "command": "npx" }));
}

#[test]
fn refuses_a_missing_name_and_the_enabled_field() {
    assert!(
        split_row_config(&json!({ "transport": "stdio" }))
            .expect_err("missing name")
            .contains("server-name")
    );
    assert!(
        split_row_config(&json!({
            "server-name": "github",
            "transport": "stdio",
            "command": "npx",
            "enabled": false,
        }))
        .expect_err("enabled rejected")
        .contains("enabled is not accepted")
    );
}
