// Rust guideline compliant 2026-12-30
//! Tests for the session-list tool schemas.
use super::*;

#[test]
fn the_schemas_carry_the_catalog_shapes() {
    let workspace = list_workspace_parameters();
    let properties = workspace["properties"].as_object().expect("properties");
    assert_eq!(
        properties.keys().collect::<Vec<_>>(),
        vec!["limit", "offset"]
    );
    assert!(workspace.get("required").is_none());
    let session = list_session_parameters();
    let properties = session["properties"].as_object().expect("properties");
    assert_eq!(
        properties.keys().collect::<Vec<_>>(),
        vec!["workspace_id", "archived", "limit", "offset"]
    );
    let output = list_session_output_schema();
    assert_eq!(output["type"], json!("array"));
    assert_eq!(
        output["items"]["required"],
        json!(["session_id", "title", "created_at", "updated_at"])
    );
    assert_eq!(output["items"]["additionalProperties"], json!(false));
}
