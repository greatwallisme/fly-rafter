// Rust guideline compliant 2026-12-31
//! Shell descriptor and handler pins.

use super::{INJECTED_SERVICES, PLUGIN_NAME, descriptor_json};

#[test]
fn the_descriptor_names_the_driver_and_its_edges() {
    let value: serde_json::Value = serde_json::from_str(&descriptor_json()).expect("json");
    assert_eq!(value["name"], serde_json::json!(PLUGIN_NAME));
    assert_eq!(value["provide"], serde_json::json!([]));
    assert_eq!(value["inject"], serde_json::json!(INJECTED_SERVICES));
    assert_eq!(
        value["listen"],
        serde_json::json!({
            "agent/status": 1,
            "agent/error": 2,
            "session/disposed": 3,
            "agent/inbox/inserted": 4,
            "agent/inbox/claimed": 5,
            "agent/inbox/discarded": 6,
            "goal/changed": 7,
            "session/event-projection": 8,
            "agent/pre-step": 9,
        })
    );
}
