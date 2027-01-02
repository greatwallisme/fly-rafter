// Rust guideline compliant 2026-12-18
//! The `workflow` parameter and output tables (the catalog-frozen row and
//! the dsh `defineTool` output contract).

use serde_json::{Value, json};

use crate::workflow_texts;

/// The `workflow` parameter table, parsed from the catalog row.
///
/// # Panics
///
/// Panics when the generated catalog constant stops being valid JSON.
#[must_use]
pub fn workflow_parameters(enable_background: bool) -> Value {
    let mut parameters: Value = serde_json::from_str(workflow_texts::WORKFLOW_PARAMETERS_JSON)
        .expect("the generated workflow parameter table is valid JSON");
    if !enable_background
        && let Some(properties) = parameters
            .get_mut("properties")
            .and_then(Value::as_object_mut)
    {
        properties.remove("run_in_background");
    }
    parameters
}

/// The `workflow` output contract (the dsh `defineTool` `output.schema`).
#[must_use]
pub fn workflow_output_schema() -> Value {
    json!({
        "oneOf": [
            {
                "type": "object",
                "additionalProperties": false,
                "properties": {
                    "kind": { "type": "string", "required": true, "const": "background" },
                    "jobId": { "type": "string", "required": true },
                    "runId": { "type": "string", "required": true },
                },
            },
            {
                "type": "object",
                "additionalProperties": false,
                "properties": {
                    "kind": { "type": "string", "required": true, "const": "foreground" },
                    "runId": { "type": "string", "required": true },
                    "agentsStarted": { "type": "integer", "required": true },
                    "result": { "required": true },
                },
            },
        ],
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parameters_pin_the_catalog_row_and_background_gate() {
        let parameters = workflow_parameters(true);
        let properties = parameters["properties"].as_object().expect("properties");
        assert_eq!(
            properties.keys().collect::<Vec<_>>(),
            vec!["script", "meta", "args", "run_in_background"]
        );
        assert_eq!(
            properties["script"]["description"],
            json!(workflow_texts::WORKFLOW_SCRIPT_TEXT)
        );
        let disabled = workflow_parameters(false);
        assert!(
            disabled["properties"].get("run_in_background").is_none(),
            "background flag hidden when disabled"
        );
    }

    #[test]
    fn output_schema_pins_the_foreground_and_background_arms() {
        let output = workflow_output_schema();
        let arms = output["oneOf"].as_array().expect("oneOf");
        assert_eq!(arms.len(), 2);
        assert_eq!(arms[0]["properties"]["kind"]["const"], json!("background"));
        assert_eq!(arms[1]["properties"]["kind"]["const"], json!("foreground"));
        assert!(arms[1]["properties"]["result"].get("type").is_none());
    }
}
