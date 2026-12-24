// Rust guideline compliant 2026-12-24
//! Structural and pure-endpoint tests for the session-folds activation.

use fr_wire::services::{session_folds, session_projections};
use serde_json::{Value, json};

use crate::plugin_shell::{descriptor_value, serve};

#[test]
fn descriptor_declares_the_zero_outbound_fold_service() {
    let value = descriptor_value();
    assert_eq!(value["name"], json!("fr-session-folds"));
    assert_eq!(value["provide"], json!([session_folds::SERVICE_NAME]));
    assert_eq!(value["inject"], json!(["session-projections"]));
    assert_eq!(value["listen"], json!({}));
    assert_eq!(session_folds::SERVICE_NAME, "session-folds");
}

#[test]
fn describe_reports_the_service_identity() {
    let value: Value =
        serde_json::from_slice(&serve(session_folds::METHOD_DESCRIBE, b"{}").expect("describe"))
            .expect("json");
    assert_eq!(value["service"], json!(session_folds::SERVICE_NAME));
    assert_eq!(value["name"], json!("fr-session-folds"));
}

#[test]
fn agent_fold_and_view_endpoints_are_served() {
    let request = json!({
        "header": {},
        "inheritedEventCount": 0,
        "events": [],
        "seed": null,
        "fromSeq": null,
    });
    let fold: Value = serde_json::from_slice(
        &serve(
            session_folds::METHOD_AGENT_TURN_BOUNDARY_FOLD,
            request.to_string().as_bytes(),
        )
        .expect("turnBoundary fold"),
    )
    .expect("json");
    assert_eq!(fold["state"]["openTurnStartSeq"], Value::Null);
    let view: Value = serde_json::from_slice(
        &serve(
            session_folds::METHOD_AGENT_INBOX_VIEW,
            br#"{"state":{"next-turn":[],"next-step":[]}}"#,
        )
        .expect("inbox view"),
    )
    .expect("json");
    assert_eq!(view["value"], json!({"next-turn": [], "next-step": []}));
}

#[test]
fn subagent_fold_and_view_endpoints_are_served() {
    let fold: Value = serde_json::from_slice(
        &serve(
            session_folds::METHOD_SUBAGENT_AGENT_PRESET_FOLD,
            br#"{"header":{"agentPreset":"standard"},"events":[]}"#,
        )
        .expect("agentPreset fold"),
    )
    .expect("json");
    assert_eq!(fold["state"], json!("standard"));
    let view: Value = serde_json::from_slice(
        &serve(
            session_folds::METHOD_SUBAGENT_AGENT_PRESET_VIEW,
            br#"{"state":"standard"}"#,
        )
        .expect("agentPreset view"),
    )
    .expect("json");
    assert_eq!(view["value"], json!("standard"));
}

#[test]
fn unknown_method_refuses() {
    let error = serve(999, b"{}").expect_err("unknown method");
    assert!(error.contains("provides no method 999"), "{error}");
}

#[test]
fn grant_target_is_the_projections_relay() {
    // The relay is the only consumer that calls these endpoints; the
    // `session-folds` service name is the one registrations target.
    assert_eq!(session_projections::SERVICE_NAME, "session-projections");
}
