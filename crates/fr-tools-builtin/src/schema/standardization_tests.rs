use super::standardize_required;
use serde_json::json;

#[test]
fn per_property_flags_become_object_level_arrays() {
    let mut schema = json!({
        "type": "object",
        "additionalProperties": false,
        "properties": {
            "kind": { "type": "string", "required": true, "const": "background" },
            "jobId": { "type": "string", "required": true },
            "cwd": { "type": "string" },
        },
    });
    standardize_required(&mut schema);
    assert_eq!(
        schema,
        json!({
            "type": "object",
            "additionalProperties": false,
            "properties": {
                "kind": { "type": "string", "const": "background" },
                "jobId": { "type": "string" },
                "cwd": { "type": "string" },
            },
            "required": ["kind", "jobId"],
        })
    );
}

#[test]
fn nested_objects_and_arrays_convert_recursively() {
    let mut schema = json!({
        "oneOf": [
            {
                "type": "object",
                "properties": {
                    "stdout": {
                        "type": "object",
                        "properties": {
                            "text": { "type": "string", "required": true },
                            "spillPath": { "type": "string" },
                        },
                    },
                    "sandbox": {
                        "type": "object",
                        "properties": {
                            "mode": { "type": "string", "required": true },
                            "denied": { "type": "boolean", "required": true },
                            "enforcement": { "type": "string" },
                        },
                    },
                },
            },
        ],
    });
    standardize_required(&mut schema);
    let arm = &schema["oneOf"][0];
    assert_eq!(arm["properties"]["stdout"]["required"], json!(["text"]));
    assert_eq!(
        arm["properties"]["sandbox"]["required"],
        json!(["mode", "denied"])
    );
    assert_eq!(
        arm["properties"]["stdout"]["properties"]["text"],
        json!({ "type": "string" })
    );
}
