// Rust guideline compliant 2026-12-30
//! Tests for the mcp-manager shell descriptor, status shapes and pure
//! service arms.

use std::sync::{Arc, Mutex};

use fr_mcp_core::connection::{CloseResult, ConnectionStatus};
use serde_json::json;

use super::{
    EntrySlot, Inner, PLUGIN_NAME, ShellState, cleanup_incomplete, cleanup_status, descriptor_json,
    dispatch, merge_close_result, publish_status, retain_failure, route, settle_dispose,
    status_value, watch_open, watch_poll,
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
    ShellState::for_test(inner, host)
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
        json!({ "mcp-tools/route": 1, "mcp-resources/request": 2, "settings/applied": 3 })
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
fn when_settled_waits_natively_and_validates_the_timeout() {
    use std::time::{Duration, Instant};
    let entry = crate::config::parse_entry(
        "slow",
        &json!({ "transport": "stdio", "command": "npx", "enabled": true }),
    )
    .expect("entry");
    let mut inner = Inner::default();
    inner
        .entries
        .insert("slow".to_owned(), EntrySlot { entry, owner: None });
    let host = fr_wire::vtable::inert_host_exports();
    let state = ShellState::for_test(inner, host);
    let error = dispatch(
        &state,
        fr_wire::services::mcp_manager::METHOD_WHEN_SETTLED,
        br#"{"timeoutMs":"soon"}"#,
    )
    .expect_err("bad timeoutMs");
    assert!(
        error.contains("timeoutMs must be an integer between 0 and 2147483647"),
        "{error}"
    );
    let immediate = dispatch(
        &state,
        fr_wire::services::mcp_manager::METHOD_WHEN_SETTLED,
        b"{}",
    )
    .expect("immediate");
    assert_eq!(immediate, json!({ "pending": ["slow"] }));

    // A parked wait wakes when a status change publishes before the budget.
    let inner = Arc::clone(&state.inner);
    let notifier = std::thread::spawn(move || {
        let (_ready_tx, ready_rx) = std::sync::mpsc::channel::<()>();
        let _ = ready_rx.recv_timeout(Duration::from_millis(20));
        let mut guard = inner.lock().expect("inner lock");
        publish_status(
            &mut guard,
            "slow",
            &json!({ "state": "connected", "toolCount": 1, "connectedAt": 1 }),
        );
    });
    let started = Instant::now();
    let settled = dispatch(
        &state,
        fr_wire::services::mcp_manager::METHOD_WHEN_SETTLED,
        br#"{"timeoutMs":2000}"#,
    )
    .expect("waited");
    notifier.join().expect("notifier");
    assert_eq!(settled, json!({ "pending": [] }));
    assert!(
        started.elapsed() < Duration::from_secs(2),
        "the wait woke on the status change, not the full budget"
    );

    // An expired budget answers the unresolved roster.
    let mut inner = Inner::default();
    let entry = crate::config::parse_entry(
        "slow",
        &json!({ "transport": "stdio", "command": "npx", "enabled": true }),
    )
    .expect("entry");
    inner
        .entries
        .insert("slow".to_owned(), EntrySlot { entry, owner: None });
    *state.inner.lock().expect("inner lock") = inner;
    let timed = dispatch(
        &state,
        fr_wire::services::mcp_manager::METHOD_WHEN_SETTLED,
        br#"{"timeoutMs":30}"#,
    )
    .expect("timed");
    assert_eq!(timed, json!({ "pending": ["slow"] }));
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

#[test]
fn cleanup_failures_are_retained_and_block_replacement() {
    use fr_wire::services::mcp_manager as wire;
    let state = state_with_disabled();
    let cleanup = CloseResult {
        close_confirmed: false,
        cleanup_error: Some("MCP cleanup did not settle".to_owned()),
    };
    let first = CloseResult {
        close_confirmed: true,
        cleanup_error: Some("first diagnostic".to_owned()),
    };
    let merged = merge_close_result(None, &first);
    assert!(merged.close_confirmed);
    assert_eq!(merged.cleanup_error.as_deref(), Some("first diagnostic"));
    let merged = merge_close_result(
        Some(&merged),
        &CloseResult {
            close_confirmed: false,
            cleanup_error: Some("second diagnostic".to_owned()),
        },
    );
    assert!(!merged.close_confirmed);
    assert_eq!(merged.cleanup_error.as_deref(), Some("first diagnostic"));
    let retained = {
        let mut guard = state.lock();
        let retained = retain_failure(&mut guard, "github", &cleanup);
        drop(guard);
        retained
    };
    assert_eq!(cleanup_status(&retained)["reason"], json!("cleanup"));
    let listed = dispatch(&state, wire::METHOD_LIST, b"{}").expect("list");
    assert_eq!(listed["servers"][0]["status"]["reason"], json!("cleanup"));
    assert_eq!(
        listed["servers"][0]["status"]["result"]["closeConfirmed"],
        json!(false)
    );
    for method in [wire::METHOD_RESTART, wire::METHOD_PROBE] {
        let refused = dispatch(&state, method, br#"{"name":"github"}"#).expect_err("refused");
        assert_eq!(refused, cleanup_incomplete("github"));
    }

    let removed = state_with_disabled();
    {
        let mut guard = removed.lock();
        guard.entries.remove("github");
        guard.statuses.remove("github");
        guard.version = guard.version.saturating_add(1);
        retain_failure(&mut guard, "github", &cleanup);
        drop(guard);
    }
    let listed = dispatch(&removed, wire::METHOD_LIST, b"{}").expect("list");
    assert_eq!(
        listed["servers"],
        json!([{
            "name": "github",
            "configured": false,
            "status": {
                "state": "failed",
                "reason": "cleanup",
                "result": {
                    "closeConfirmed": false,
                    "cleanupError": "MCP cleanup did not settle",
                },
            },
        }])
    );
    let status = dispatch(&removed, wire::METHOD_STATUS, br#"{"name":"github"}"#).expect("status");
    assert_eq!(status["status"]["reason"], json!("cleanup"));
    let restart = dispatch(&removed, wire::METHOD_RESTART, br#"{"name":"github"}"#)
        .expect_err("removed entry is unknown");
    assert!(restart.contains("unknown server"), "{restart}");
    let (settled, failures_empty, status_retained) = {
        let mut guard = removed.lock();
        let settled = settle_dispose(&mut guard, "github", &CloseResult::confirmed());
        let failures_empty = guard.failures.is_empty();
        let status_retained = guard.statuses.contains_key("github");
        drop(guard);
        (settled, failures_empty, status_retained)
    };
    assert_eq!(settled, Some(cleanup.clone()));
    assert!(!failures_empty);
    assert!(status_retained);

    // A prior retained failure is monotonic: a later clean disposal must not
    // erase it (dsh keeps `record.failure` across closes).
    let monotonic = state_with_disabled();
    {
        let mut guard = monotonic.lock();
        retain_failure(&mut guard, "github", &cleanup);
        let retained = settle_dispose(&mut guard, "github", &CloseResult::confirmed());
        drop(guard);
        assert_eq!(retained, Some(cleanup));
    }
    let listed = dispatch(&monotonic, wire::METHOD_LIST, b"{}").expect("list");
    assert_eq!(listed["servers"][0]["status"]["reason"], json!("cleanup"));
    let refused = dispatch(&monotonic, wire::METHOD_RESTART, br#"{"name":"github"}"#)
        .expect_err("retained failure still blocks restart");
    assert_eq!(refused, cleanup_incomplete("github"));
}

#[test]
fn watch_open_and_poll_coalesce_list_changes() {
    use fr_wire::services::mcp_manager as wire;
    let state = state_with_disabled();
    let opened = watch_open(&state);
    assert_eq!(opened["frames"].as_array().map(Vec::len), Some(1));
    assert_eq!(opened["frames"][0][0]["name"], json!("github"));
    assert_eq!(opened["closed"], json!(false));
    let cursor = opened["cursor"].as_u64().expect("cursor");
    let unchanged = watch_poll(&state, &json!({ "cursor": cursor })).expect("poll");
    assert!(unchanged["frames"].as_array().is_some_and(Vec::is_empty));
    assert_eq!(unchanged["cursor"].as_u64(), Some(cursor));
    {
        let mut guard = state.lock();
        assert!(!publish_status(
            &mut guard,
            "github",
            &json!({ "state": "disabled" })
        ));
        assert!(publish_status(
            &mut guard,
            "github",
            &json!({ "state": "connecting", "attempt": 1 })
        ));
    }
    let changed = watch_poll(&state, &json!({ "cursor": cursor })).expect("poll");
    assert_eq!(changed["frames"].as_array().map(Vec::len), Some(1));
    assert_eq!(changed["frames"][0][0]["status"]["attempt"], json!(1));
    let next = changed["cursor"].as_u64().expect("cursor");
    assert!(next > cursor);
    let again = watch_poll(&state, &json!({ "cursor": next })).expect("poll");
    assert!(again["frames"].as_array().is_some_and(Vec::is_empty));
    let missing = watch_poll(&state, &json!({})).expect_err("cursor required");
    assert!(missing.contains("requires cursor"), "{missing}");
    let dispatched = dispatch(&state, wire::METHOD_WATCH_OPEN, b"{}").expect("watch open");
    assert_eq!(dispatched["cursor"], json!(next));
    let polled = dispatch(&state, wire::METHOD_WATCH_POLL, br#"{"cursor":0}"#).expect("watch poll");
    assert_eq!(polled["frames"][0][0]["name"], json!("github"));
}

#[test]
fn reconcile_config_replaces_configured_entries_and_leaves_registered_servers() {
    let entry = |name: &str, command: &str| {
        crate::config::parse_entry(
            name,
            &json!({ "transport": "stdio", "command": command, "enabled": false }),
        )
        .expect("entry")
    };
    let mut inner = Inner::default();
    inner.entries.insert(
        "keep".to_owned(),
        EntrySlot {
            entry: entry("keep", "npx"),
            owner: None,
        },
    );
    inner.entries.insert(
        "changed".to_owned(),
        EntrySlot {
            entry: entry("changed", "npx"),
            owner: None,
        },
    );
    inner.entries.insert(
        "removed".to_owned(),
        EntrySlot {
            entry: entry("removed", "npx"),
            owner: None,
        },
    );
    inner.entries.insert(
        "registered".to_owned(),
        EntrySlot {
            entry: entry("registered", "npx"),
            owner: Some(7),
        },
    );
    let host = fr_wire::vtable::inert_host_exports();
    let link = fr_host_link::HostLink::new(host);
    let lifecycle = Mutex::new(());
    let inner = Arc::new(Mutex::new(inner));
    let value = json!({
        "servers": {
            "keep": { "transport": "stdio", "command": "npx", "enabled": false },
            "changed": { "transport": "stdio", "command": "/usr/bin/true", "enabled": false },
            "added": { "transport": "stdio", "command": "npx", "enabled": false },
        }
    });
    super::reconcile_config(&inner, link, host, &lifecycle, &value);
    let guard = inner.lock().expect("inner lock");
    assert!(guard.entries.contains_key("keep"));
    assert!(guard.entries.contains_key("changed"));
    assert_eq!(
        guard.entries["changed"].entry.server.server_name(),
        "changed"
    );
    assert!(
        !guard.entries.contains_key("removed"),
        "removed entry is unmounted"
    );
    assert!(
        guard.entries.contains_key("added"),
        "added entry is mounted"
    );
    assert_eq!(
        guard.entries["registered"].owner,
        Some(7),
        "registered server is untouched"
    );
}

#[test]
fn a_settings_applied_event_reconciles_the_configured_fleet_live() {
    let mut inner = Inner::default();
    let initial = crate::config::parse_entry(
        "github",
        &json!({ "transport": "stdio", "command": "npx", "enabled": false }),
    )
    .expect("entry");
    inner.entries.insert(
        "github".to_owned(),
        EntrySlot {
            entry: initial,
            owner: None,
        },
    );
    let host = fr_wire::vtable::inert_host_exports();
    let state =
        Box::new(ShellState::for_test_with_lane(inner, host).expect("reconcile lane spawns"));
    let inner = Arc::clone(&state.inner);
    let handle = Box::into_raw(state).cast::<std::ffi::c_void>();
    let payload = json!({
        "ns": "mcp-manager",
        "name": PLUGIN_NAME,
        "value": {
            "servers": {
                "added": { "transport": "stdio", "command": "npx", "enabled": false }
            }
        }
    })
    .to_string();
    let mut out = vec![0_u8; 4096];
    let mut out_len = 0_usize;
    // SAFETY: handle is the live shell state; payload/out are caller-owned.
    let status = unsafe {
        super::on_event(
            handle,
            super::LISTEN_ID_SETTINGS_APPLIED,
            0,
            payload.as_ptr(),
            payload.len(),
            0,
            out.as_mut_ptr(),
            out.len(),
            &raw mut out_len,
        )
    };
    assert_eq!(status, dougong_abi::STATUS_OK);
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(2);
    let mut guard = inner.lock().expect("inner lock");
    loop {
        let listed = guard.entries.keys().cloned().collect::<Vec<_>>();
        if listed == vec!["added".to_owned()] {
            break;
        }
        let now = std::time::Instant::now();
        assert!(
            now < deadline,
            "the reconcile worker applies the posted config: {listed:?}"
        );
        let cv = Arc::clone(&guard.cv);
        let (next, _timeout) = cv
            .wait_timeout(
                guard,
                (deadline - now).min(std::time::Duration::from_millis(50)),
            )
            .expect("cv wait");
        guard = next;
    }
    drop(guard);
    // SAFETY: the shell state is torn down exactly once here; teardown joins
    // the reconcile worker before clearing the fleet.
    unsafe { super::teardown(handle) };
}
