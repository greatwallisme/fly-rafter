// Rust guideline compliant 2026-12-30
//! Tests for the auxiliary-model slot row configuration.

use serde_json::json;

use super::{ModelPreference, Route, SlotConfig};

#[test]
fn parses_the_task_and_optional_preferences() {
    let config = SlotConfig::parse(&json!({ "task": "session-title" })).expect("bare task");
    assert_eq!(config.task, "session-title");
    assert_eq!(config.model, None);
    assert_eq!(config.reasoning_effort, None);
    assert_eq!(
        config.registration_payload(),
        json!({ "task": "session-title" })
    );
    let config = SlotConfig::parse(&json!({
        "task": "session-title",
        "model": "auxiliary",
        "reasoning-effort": "off",
    }))
    .expect("full row");
    assert_eq!(config.model, Some(ModelPreference::Auxiliary));
    assert_eq!(config.reasoning_effort.as_deref(), Some("off"));
    assert_eq!(
        config.registration_payload(),
        json!({
            "task": "session-title",
            "model": "auxiliary",
            "reasoningEffort": "off",
        })
    );
}

#[test]
fn parses_primary_and_exact_routes() {
    let primary = SlotConfig::parse(&json!({ "task": "t", "model": "primary" })).expect("primary");
    assert_eq!(
        primary.registration_payload(),
        json!({ "task": "t", "model": "primary" })
    );
    let exact = SlotConfig::parse(&json!({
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
    assert_eq!(
        exact.registration_payload(),
        json!({ "task": "t", "model": { "provider": "p", "model": "m" } })
    );
}

#[test]
fn refuses_a_missing_task_with_the_dsh_slot_id_message() {
    for value in [
        json!(null),
        json!({}),
        json!({ "task": "" }),
        json!({ "task": 3 }),
    ] {
        assert_eq!(
            SlotConfig::parse(&value),
            Err("Use auxiliary-model-<task> as the model preference row id.".to_owned())
        );
    }
    assert!(
        SlotConfig::parse(&json!({ "task": "t", "model": "other" }))
            .expect_err("bad model")
            .contains("model must be")
    );
    assert!(
        SlotConfig::parse(&json!({ "task": "t", "model": { "provider": "" } }))
            .expect_err("empty provider")
            .contains("model.provider")
    );
    assert!(
        SlotConfig::parse(&json!({ "task": "t", "reasoning-effort": "" }))
            .expect_err("empty effort")
            .contains("reasoning-effort")
    );
}
