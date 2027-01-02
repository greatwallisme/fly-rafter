// Rust guideline compliant 2026-12-30
//! Tests for the terminal-panel shell descriptor, config, registration
//! rows and the pure render/present/refusal arms.

use fr_host_link::HostLink;
use serde_json::{Value, json};

use super::{
    DEFAULT_MAX_READ_BYTES, METHOD_EXECUTE_LIST, METHOD_PRESENT_READ, METHOD_RENDER_LIST,
    METHOD_RENDER_READ, PLUGIN_NAME, RowConfig, descriptor_json, dispatch, parse_section_order,
    resolve_config, tool_registrations,
};

fn link() -> HostLink {
    HostLink::new(fr_wire::vtable::inert_host_exports())
}

fn config() -> RowConfig {
    resolve_config(&json!({})).expect("default config")
}

#[test]
fn the_descriptor_names_the_face_and_the_four_injected_services() {
    let descriptor: Value = serde_json::from_str(&descriptor_json()).expect("descriptor");
    assert_eq!(descriptor["name"], json!(PLUGIN_NAME));
    assert_eq!(descriptor["provide"], json!(["terminal-panel-tool"]));
    assert_eq!(
        descriptor["inject"],
        json!(["tools", "terminals", "session-persistence", "system-prompt"])
    );
    assert_eq!(descriptor["listen"], json!({}));
}

#[test]
fn section_order_reply_parses_a_finite_number_and_refuses_malformed_shapes() {
    assert_eq!(parse_section_order(b"{\"order\":1710}"), Ok(1710.0));
    for malformed in [
        &b"{}"[..],
        &b"{\"order\":\"1710\"}"[..],
        &b"{\"order\":null}"[..],
        &b"not json"[..],
    ] {
        let failure = parse_section_order(malformed).expect_err("malformed order reply refuses");
        assert!(failure.contains("no finite order"), "{failure}");
    }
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
    let configured = resolve_config(&json!({
        "backend-type": "pty-other",
        "cols": 80,
        "rows": 24,
        "preferred-shells": ["bash"],
        "environment": { "PAGER": "less" },
        "startup-silence-ms": 100,
        "startup-timeout-ms": 2000,
        "prompt-silence-ms": 150,
        "probe-interval-ms": 300,
        "idle-silence-ms": 500,
        "timeout-ms": 1000,
        "max-read-bytes": 4096,
    }))
    .expect("configured");
    assert_eq!(configured.backend_type, "pty-other");
    assert_eq!(configured.cols, 80);
    assert_eq!(configured.preferred_shells, vec!["bash".to_owned()]);
    assert_eq!(
        configured.environment.get("PAGER").map(String::as_str),
        Some("less")
    );
    assert_eq!(configured.to_value()["probe-interval-ms"], json!(300));
    for bad in [
        json!({ "backend-type": "" }),
        json!({ "cols": 1 }),
        json!({ "rows": 0 }),
        json!({ "max-read-bytes": 63 }),
        json!({ "prompt-silence-ms": 600, "idle-silence-ms": 500 }),
        json!({ "idle-silence-ms": 2000, "timeout-ms": 1000 }),
        json!({ "startup-silence-ms": 3000, "startup-timeout-ms": 2000 }),
    ] {
        resolve_config(&bad).expect_err("invalid config");
    }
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
        &config,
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
        &config,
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
        &config,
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
    let config = config();
    let rendered = dispatch(
        &link,
        &config,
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

use std::sync::Mutex;

static RECORDED: Mutex<Vec<(String, u32, Value)>> = Mutex::new(Vec::new());

fn scripted_link() -> HostLink {
    extern "C" fn require(
        _host: *mut std::os::raw::c_void,
        service: *const u8,
        service_len: usize,
        method: u32,
        in_data: *const u8,
        in_len: usize,
        out_buf: *mut u8,
        cap: usize,
        out_len: *mut usize,
    ) -> i32 {
        // SAFETY: the host passes valid buffers for their lengths.
        let service = unsafe {
            std::str::from_utf8_unchecked(fr_host_link::read_host_slice(service, service_len))
        }
        .to_owned();
        let payload: Value = if in_len == 0 || in_data.is_null() {
            Value::Null
        } else {
            // SAFETY: nonzero length with a valid pointer.
            serde_json::from_slice(unsafe { fr_host_link::read_host_slice(in_data, in_len) })
                .unwrap_or(Value::Null)
        };
        RECORDED
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .push((service.clone(), method, payload));
        let reply = match (service.as_str(), method) {
            (
                "session-persistence",
                fr_wire::services::session_persistence::METHOD_PERSISTED_LIST,
            ) => {
                json!({ "sessions": [{ "header": { "id": "s1" } }] })
            }
            ("terminals", 4002) => json!({
                "terminals": [
                    { "id": "u1", "title": "bash", "cwd": "/w", "state": "running", "control": "user" },
                    { "id": "a1", "title": "agent", "cwd": "/w", "state": "running", "control": "agent" },
                ]
            }),
            ("terminals", 4011) => json!({ "activity": "busy" }),
            ("terminals", 4010) => json!({
                "text": "screen",
                "totalLines": 1,
                "lineBegin": 0,
                "lineEnd": 1,
                "truncated": false,
            }),
            _ => json!({ "error": { "message": "unscripted" } }),
        };
        let bytes = reply.to_string();
        if bytes.len() > cap {
            return 1;
        }
        // SAFETY: capacity was checked; the lengths are the host's contract.
        unsafe {
            std::ptr::copy_nonoverlapping(bytes.as_ptr(), out_buf, bytes.len());
            *out_len = bytes.len();
        }
        0
    }
    let host = dougong_abi::HostExports {
        host_handle: std::ptr::null_mut(),
        require,
        ..fr_wire::vtable::inert_host_exports()
    };
    HostLink::new(host)
}

#[test]
fn user_terminal_tools_list_only_user_controlled_terminals_and_pass_max_bytes() {
    RECORDED
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .clear();
    let link = scripted_link();
    let config = resolve_config(&json!({ "max-read-bytes": 4096 })).expect("config");
    let listed = dispatch(
        &link,
        &config,
        METHOD_EXECUTE_LIST,
        br#"{"call":{"agent":"s1","arguments":{}}}"#,
    )
    .expect("execute list");
    let listed: Value = serde_json::from_slice(&listed).expect("list json");
    assert_eq!(
        listed["value"].as_array().map(Vec::len),
        Some(1),
        "{listed}"
    );
    assert_eq!(listed["value"][0]["id"], json!("u1"));
    assert_eq!(listed["value"][0]["running"], json!("yes"));
    let recorded = RECORDED
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .clone();
    assert!(
        recorded
            .iter()
            .any(|(service, method, payload)| service == "terminals"
                && *method == 4011
                && payload["id"] == json!("u1")),
        "the running probe targets the user terminal: {recorded:?}"
    );
    assert!(
        !recorded
            .iter()
            .any(|(service, method, payload)| service == "terminals"
                && *method == 4011
                && payload["id"] == json!("a1")),
        "agent-controlled terminals stay out of the user list"
    );
    let read = dispatch(
        &link,
        &config,
        3,
        br#"{"call":{"agent":"s1","arguments":{"id":"u1","lines":5}}}"#,
    )
    .expect("execute read");
    let read: Value = serde_json::from_slice(&read).expect("read json");
    assert_eq!(read["value"]["text"], json!("screen"), "{read}");
    let recorded = RECORDED
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .clone();
    assert!(
        recorded
            .iter()
            .any(|(service, method, payload)| service == "terminals"
                && *method == 4010
                && payload["maxBytes"] == json!(4096)),
        "screen reads carry the configured byte bound: {recorded:?}"
    );
    let refused = dispatch(
        &link,
        &config,
        3,
        br#"{"call":{"agent":"s1","arguments":{"id":"a1"}}}"#,
    )
    .expect("execute read reply");
    let refused: Value = serde_json::from_slice(&refused).expect("refused json");
    assert_eq!(
        refused["error"]["message"],
        json!("No user terminal has id a1; call user_terminal_list for current ids.")
    );
}

#[test]
fn duplicate_backend_registration_carries_the_opt_in_hint() {
    let duplicate =
        super::backend_registration_error("a PTY backend named \"shell\" is already registered");
    assert!(duplicate.contains("backend registration failed"));
    assert!(
        duplicate.contains("terminal-backend to false"),
        "{duplicate}"
    );
    let other = super::backend_registration_error("transport closed");
    assert_eq!(other, "backend registration failed: transport closed");
}
