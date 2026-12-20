use super::standardize_required;

#[test]
fn shell_output_schema_fully_normalizes() {
    let mut schema = super::shell_output_schema();
    standardize_required(&mut schema);
    let arm = &schema["oneOf"][0];
    println!("arm0 after: {arm}");
    assert_eq!(arm["required"], serde_json::json!(["kind", "jobId", "cwd"]));
    assert_eq!(
        arm["properties"]["kind"].get("required"),
        None,
        "the per-property flag must be stripped"
    );
    let stream = &schema["oneOf"][2]["properties"]["stdout"];
    assert_eq!(stream["required"], serde_json::json!(["text", "truncated"]));
}
