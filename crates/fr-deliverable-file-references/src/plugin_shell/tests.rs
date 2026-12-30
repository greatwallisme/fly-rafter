// Rust guideline compliant 2026-12-30
//! Tests for the deliverable-file-references shell descriptor and section
//! payload.

use serde_json::json;

use super::{FILE_REFERENCE_PROMPT, SECTION_NAME, SECTION_ORDER, descriptor_json, section_payload};

#[test]
fn the_descriptor_injects_the_system_prompt_and_provides_nothing() {
    let descriptor: serde_json::Value =
        serde_json::from_str(&descriptor_json()).expect("descriptor");
    assert_eq!(descriptor["name"], json!("fr-deliverable-file-references"));
    assert_eq!(descriptor["provide"], json!([]));
    assert_eq!(descriptor["inject"], json!(["system-prompt"]));
}

#[test]
fn the_section_payload_matches_the_dsh_registration() {
    assert_eq!(
        section_payload(),
        json!({
            "name": "ui:deliverable-file-references",
            "order": 9000.0,
            "text": FILE_REFERENCE_PROMPT,
            "retirement": "The instructions for ui:deliverable-file-references no longer apply.",
        })
    );
    assert_eq!(SECTION_NAME, "ui:deliverable-file-references");
    assert_eq!(SECTION_ORDER, 9000.0);
    assert!(FILE_REFERENCE_PROMPT.starts_with("Prefer showing the primary results"));
    assert!(FILE_REFERENCE_PROMPT.ends_with("with no # or L in the line suffix."));
    assert!(FILE_REFERENCE_PROMPT.contains(":24–30"));
    assert!(FILE_REFERENCE_PROMPT.contains("Do not call present just to list edited source files"));
}
