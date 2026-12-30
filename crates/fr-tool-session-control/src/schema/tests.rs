// Rust guideline compliant 2026-12-30
//! Tests for the `session_send_message` schemas.
use super::*;

#[test]
fn the_schema_matches_the_catalog() {
    let parameters = parameters();
    assert_eq!(parameters["required"], json!(["session_id", "message"]));
    assert_eq!(
        parameters["properties"]["session_id"]["description"],
        json!("The target session ID.")
    );
    assert_eq!(
        parameters["properties"]["message"]["description"],
        json!("Nonblank message to deliver.")
    );
    let output = output_schema();
    assert_eq!(output["required"], json!(["message_id"]));
    assert_eq!(output["additionalProperties"], json!(false));
}
