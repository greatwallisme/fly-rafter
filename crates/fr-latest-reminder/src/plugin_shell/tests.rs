// Rust guideline compliant 2026-12-30
//! Tests for the latest-reminder shell descriptor, config and pre-step
//! settlement.

use serde_json::json;

use super::{ShellState, descriptor_json, resolve_config};

fn state() -> ShellState {
    let config = resolve_config(&json!({
        "language": "en",
        "time-zone": "UTC",
    }))
    .expect("config");
    ShellState::with_clock(config, 1_795_651_200_000)
}

#[test]
fn the_descriptor_listens_to_the_pre_step_event() {
    let descriptor: serde_json::Value =
        serde_json::from_str(&descriptor_json()).expect("descriptor");
    assert_eq!(descriptor["name"], json!("fr-latest-reminder"));
    assert_eq!(descriptor["provide"], json!([]));
    assert_eq!(descriptor["inject"], json!([]));
    assert_eq!(descriptor["listen"], json!({ "agent/pre-step": 1 }));
}

#[test]
fn the_config_refuses_unknown_languages_and_zones() {
    resolve_config(&json!({ "language": "klingon", "time-zone": "UTC" }))
        .expect_err("unknown language");
    let error = resolve_config(&json!({ "language": "en", "time-zone": "Not/A_Zone" }))
        .expect_err("bad zone");
    assert!(
        error.contains("latest-reminder: invalid IANA timeZone \"Not/A_Zone\""),
        "{error}"
    );
    let config = resolve_config(&json!({ "language": "zh", "time-zone": "UTC" })).expect("zh");
    assert_eq!(config.language, "zh");
}

#[test]
fn appends_one_reminder_behind_a_user_message() {
    let state = state();
    state
        .handle_pre_step(br#"{"sessionId":"s1","messages":[],"turn":1,"step":1}"#)
        .expect("pending");
    let chain = br#"{"kind":"enter","messages":[{"role":"user","id":"m1","content":[{"type":"text","text":"hi"}],"source":{"kind":"user"}}]}"#;
    let settled = state.settle_pre_step(chain, false);
    let value: serde_json::Value = serde_json::from_slice(&settled).expect("settled json");
    let messages = value["messages"].as_array().expect("messages");
    assert_eq!(messages.len(), 2);
    assert_eq!(
        messages[1]["content"],
        json!([{ "type": "text", "text": "<system-reminder>\n2026-11-26,Thursday,,Web,English\n</system-reminder>" }])
    );
    assert_eq!(
        messages[1]["source"],
        json!({
            "kind": "latest-reminder",
            "form": "snapshot",
            "sections": [{ "name": "latest-reminder", "text": "2026-11-26,Thursday,,Web,English" }],
        })
    );
    assert_eq!(messages[1]["role"], json!("user"));
}

#[test]
fn an_untouched_payload_becomes_an_enter_decision() {
    let state = state();
    state
        .handle_pre_step(br#"{"sessionId":"s1","messages":[],"turn":1,"step":1}"#)
        .expect("pending");
    let chain = br#"{"sessionId":"s1","messages":[{"role":"user","id":"m1","content":[],"source":{"kind":"user"}}],"turn":1,"step":1}"#;
    let settled = state.settle_pre_step(chain, false);
    let value: serde_json::Value = serde_json::from_slice(&settled).expect("settled json");
    assert_eq!(value["kind"], json!("enter"));
    assert_eq!(value["messages"].as_array().map(Vec::len), Some(2));
}

#[test]
fn tool_result_steps_and_rejections_receive_no_line() {
    let state = state();
    state
        .handle_pre_step(br#"{"sessionId":"s1","messages":[],"turn":1,"step":2}"#)
        .expect("pending");
    let tool_step = br#"{"kind":"enter","messages":[{"role":"user","id":"r1","content":[],"source":{"kind":"tool"}}]}"#;
    assert_eq!(state.settle_pre_step(tool_step, false), tool_step.to_vec());

    state
        .handle_pre_step(br#"{"sessionId":"s1","messages":[],"turn":1,"step":2}"#)
        .expect("pending");
    let rejected = br#"{"kind":"reject","messages":[{"role":"user","id":"m1","content":[],"source":{"kind":"user"}}]}"#;
    assert_eq!(state.settle_pre_step(rejected, false), rejected.to_vec());
}

#[test]
fn the_user_messages_browser_zone_overrides_the_fallback() {
    let state = state();
    state
        .handle_pre_step(br#"{"sessionId":"s1","messages":[],"turn":1,"step":1}"#)
        .expect("pending");
    let chain = br#"{"kind":"enter","messages":[{"role":"user","id":"m1","content":[],"source":{"kind":"user","clientTimeZone":"Asia/Tokyo"}}]}"#;
    let settled = state.settle_pre_step(chain, false);
    let value: serde_json::Value = serde_json::from_slice(&settled).expect("settled json");
    let text = value["messages"][1]["content"][0]["text"]
        .as_str()
        .expect("text");
    assert!(text.contains("2026-11-26,Thursday,,Web,English"), "{text}");
}

#[test]
fn a_failed_chain_passes_through_verbatim() {
    let state = state();
    state
        .handle_pre_step(br#"{"sessionId":"s1","messages":[],"turn":1,"step":1}"#)
        .expect("pending");
    let chain = br#"{"kind":"enter","messages":[]}"#;
    assert_eq!(state.settle_pre_step(chain, true), chain.to_vec());
}
