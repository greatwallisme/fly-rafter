// Rust guideline compliant 2026-12-30
//! Tests for the mcp-manager row configuration.

use serde_json::json;

use super::{DEFAULT_STARTUP_TIMEOUT_MS, parse_config, parse_entry};

#[test]
fn absent_config_is_an_empty_fleet() {
    assert_eq!(parse_config(&json!(null)).expect("null").len(), 0);
    assert_eq!(parse_config(&json!({})).expect("empty").len(), 0);
    parse_config(&json!(3)).expect_err("non-object");
    parse_config(&json!({ "servers": [] })).expect_err("array servers");
}

#[test]
fn parses_stdio_and_http_entries_with_the_dsh_defaults() {
    let entries = parse_config(&json!({
        "servers": {
            "github": {
                "transport": "stdio",
                "command": "npx",
                "args": ["-y", "server-github"],
            },
            "remote": {
                "transport": "streamable-http",
                "url": "https://mcp.example.com/mcp",
                "enabled": false,
                "startup-timeout-ms": 5000,
                "tool-loading": "on-demand",
            },
        },
    }))
    .expect("entries");
    assert_eq!(entries.len(), 2);
    let github = entries
        .iter()
        .find(|entry| entry.name == "github")
        .expect("github");
    assert!(github.enabled);
    assert_eq!(github.startup_timeout_ms, DEFAULT_STARTUP_TIMEOUT_MS);
    assert_eq!(github.server.server_name(), "github");
    assert_eq!(
        github.server.tool_loading(),
        fr_mcp_core::config::ToolLoading::Eager
    );
    let remote = entries
        .iter()
        .find(|entry| entry.name == "remote")
        .expect("remote");
    assert!(!remote.enabled);
    assert_eq!(remote.startup_timeout_ms, 5000);
    assert_eq!(
        remote.server.tool_loading(),
        fr_mcp_core::config::ToolLoading::OnDemand
    );
}

#[test]
fn refuses_invalid_names_fields_and_transports() {
    parse_entry("bad name", &json!({ "transport": "stdio", "command": "x" }))
        .expect_err("bad name");
    assert!(
        parse_entry(
            "ok",
            &json!({ "transport": "stdio", "command": "x", "enabled": "yes" })
        )
        .expect_err("bad enabled")
        .contains("enabled must be a boolean")
    );
    assert!(
        parse_entry(
            "ok",
            &json!({ "transport": "stdio", "command": "x", "startup-timeout-ms": 0 }),
        )
        .expect_err("zero startup timeout")
        .contains("startup-timeout-ms")
    );
    assert!(
        parse_entry(
            "ok",
            &json!({ "transport": "stdio", "command": "x", "tool-loading": "lazy" }),
        )
        .expect_err("bad tool loading")
        .contains("tool-loading")
    );
    assert!(
        parse_entry(
            "ok",
            &json!({ "transport": "stdio", "command": "x", "close-timeout-ms": -1 }),
        )
        .expect_err("bad close timeout")
        .contains("close-timeout-ms")
    );
    parse_entry("ok", &json!({ "transport": "websocket" })).expect_err("bad transport");
    parse_entry(
        "ok",
        &json!({ "transport": "stdio", "command": "x", "oauth": {} }),
    )
    .expect_err("oauth excluded");
    parse_entry(
        "ok",
        &json!({ "transport": "stdio", "command": "x", "enabled": true }),
    )
    .expect("valid entry");
    parse_entry(
        "ok",
        &json!({ "transport": "stdio", "command": "x", "server-name": "other" }),
    )
    .expect_err("server-name rejected in an entry");
}
