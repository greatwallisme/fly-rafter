// Rust guideline compliant 2026-12-30
//! Tests for the auxiliary-model slot shell descriptor and refusal parsing.

use serde_json::json;

use super::{descriptor_json, refusal_message};

#[test]
fn the_descriptor_injects_the_service_and_provides_nothing() {
    let descriptor: serde_json::Value =
        serde_json::from_str(&descriptor_json()).expect("descriptor");
    assert_eq!(descriptor["name"], json!("fr-auxiliary-model-slot"));
    assert_eq!(descriptor["provide"], json!([]));
    assert_eq!(descriptor["inject"], json!(["auxiliaryModel"]));
}

#[test]
fn refusal_messages_unwrap_the_coded_envelope_or_the_plain_error() {
    assert_eq!(
        refusal_message(
            br#"{"error":{"code":"AUXILIARY_TASK_CONFLICT","name":"AuxiliaryModelError","message":"Duplicate preferences for \"session-title\""}}"#
        ),
        "Duplicate preferences for \"session-title\""
    );
    assert_eq!(
        refusal_message(br#"{"error":"plain failure"}"#),
        "plain failure"
    );
    assert_eq!(refusal_message(b"raw text"), "raw text");
}
