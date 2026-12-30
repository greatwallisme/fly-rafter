// Rust guideline compliant 2026-12-30
//! Tests for the auxiliary-model shell helpers and descriptor.

use serde_json::json;

use super::{
    DefaultEffort, DefaultModel, ModelPreference, descriptor_json, error_envelope,
    parse_preference, parse_primary, parse_task,
};
use crate::config::Route;

#[test]
fn the_descriptor_names_the_service_and_llm_injection() {
    let descriptor: serde_json::Value =
        serde_json::from_str(&descriptor_json()).expect("descriptor");
    assert_eq!(descriptor["name"], json!("fr-auxiliary-model"));
    assert_eq!(descriptor["provide"], json!(["auxiliaryModel"]));
    assert_eq!(descriptor["inject"], json!(["llm"]));
}

#[test]
fn parses_task_descriptors_and_primary_routes() {
    let task = parse_task(&json!({
        "id": "session-title",
        "defaultModel": "auxiliary",
        "defaultEffort": "lowest",
    }))
    .expect("task");
    assert_eq!(task.id, "session-title");
    assert_eq!(task.default_model, DefaultModel::Auxiliary);
    assert_eq!(task.default_effort, DefaultEffort::Lowest);
    let selected = parse_task(&json!({
        "task": "session-title",
        "defaultModel": "auxiliary",
        "defaultEffort": "lowest",
    }))
    .expect("select request names the task");
    assert_eq!(selected.id, "session-title");
    parse_task(&json!({ "id": "", "defaultModel": "primary", "defaultEffort": "inherit" }))
        .expect_err("empty id");
    parse_task(&json!({ "id": "t", "defaultModel": "other", "defaultEffort": "inherit" }))
        .expect_err("bad model word");
    assert_eq!(parse_primary(&json!({})).expect("absent"), None);
    assert_eq!(
        parse_primary(&json!({ "primary": { "provider": "p", "model": "m" } })).expect("route"),
        Some(Route {
            provider: "p".to_owned(),
            model: "m".to_owned(),
        })
    );
}

#[test]
fn parses_preference_rows() {
    let (task, preference) = parse_preference(&json!({
        "task": "session-title",
        "model": "auxiliary",
        "reasoningEffort": "off",
    }))
    .expect("preference");
    assert_eq!(task, "session-title");
    assert_eq!(preference.model, Some(ModelPreference::Auxiliary));
    assert_eq!(preference.reasoning_effort.as_deref(), Some("off"));
    let (_, exact) = parse_preference(&json!({
        "task": "t",
        "model": { "provider": "p", "model": "m" },
    }))
    .expect("exact");
    assert_eq!(
        exact.model,
        Some(ModelPreference::Exact(Route {
            provider: "p".to_owned(),
            model: "m".to_owned(),
        }))
    );
    parse_preference(&json!({ "task": "" })).expect_err("empty task");
    parse_preference(&json!({ "task": "t", "model": "other" })).expect_err("bad model");
    parse_preference(&json!({ "task": "t", "reasoningEffort": "" })).expect_err("empty effort");
}

#[test]
fn the_error_envelope_carries_the_code_name_and_message() {
    let error = crate::core::ModelError {
        code: Some("AUXILIARY_MODEL_UNAVAILABLE"),
        name: "AuxiliaryModelError",
        message: "Select a primary model or set an auxiliary model.".to_owned(),
    };
    let envelope: serde_json::Value =
        serde_json::from_slice(&error_envelope(&error)).expect("envelope");
    assert_eq!(
        envelope["error"]["code"],
        json!("AUXILIARY_MODEL_UNAVAILABLE")
    );
    assert_eq!(envelope["error"]["name"], json!("AuxiliaryModelError"));
    let plain: serde_json::Value =
        serde_json::from_slice(&error_envelope(&crate::core::ModelError::plain("boom")))
            .expect("envelope");
    assert!(plain["error"].get("code").is_none());
}
