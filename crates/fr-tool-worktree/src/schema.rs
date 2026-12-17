// Rust guideline compliant 2026-12-17
//! The `create_worktree` parameter and output tables (the catalog-frozen
//! row and the dsh `defineTool` output contract).

use serde_json::{Value, json};

use crate::catalog_gen;

/// The `create_worktree` parameter table, parsed from the catalog row.
///
/// # Panics
///
/// Panics when the generated catalog constant stops being valid JSON,
/// which is a build artefact defect (the generator emits it).
#[must_use]
pub fn create_worktree_parameters() -> Value {
    serde_json::from_str(catalog_gen::CREATE_WORKTREE_PARAMETERS_JSON)
        .expect("the generated create_worktree parameter table is valid JSON")
}

/// The `create_worktree` output contract (the dsh `defineTool`
/// `output.schema` verbatim: four required string fields).
#[must_use]
pub fn create_worktree_output_schema() -> Value {
    json!({
        "type": "object",
        "additionalProperties": false,
        "properties": {
            "path": { "type": "string", "required": true },
            "branch": { "type": "string", "required": true },
            "baseCommit": { "type": "string", "required": true },
            "repositoryRoot": { "type": "string", "required": true },
        },
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The parameters pin the catalog row and its optional properties.
    #[test]
    fn parameters_pin_the_catalog_row() {
        let parameters = create_worktree_parameters();
        let properties = parameters
            .pointer("/properties")
            .and_then(Value::as_object)
            .expect("properties");
        assert_eq!(properties.keys().collect::<Vec<_>>(), vec!["name", "from"]);
        assert_eq!(properties["name"]["type"], json!("string"));
        assert_eq!(properties["from"]["type"], json!("string"));
        assert_eq!(
            properties["name"]["description"],
            json!(catalog_gen::CREATE_WORKTREE_NAME_TEXT)
        );
        assert_eq!(
            properties["from"]["description"],
            json!(catalog_gen::CREATE_WORKTREE_FROM_TEXT)
        );
        assert!(parameters.get("required").is_none());
    }

    /// The output schema carries the four required string fields.
    #[test]
    fn output_schema_pins_the_four_fields() {
        let output = create_worktree_output_schema();
        assert_eq!(output["additionalProperties"], json!(false));
        let properties = output["properties"].as_object().expect("properties");
        assert_eq!(
            properties.keys().collect::<Vec<_>>(),
            vec!["path", "branch", "baseCommit", "repositoryRoot"]
        );
        for name in ["path", "branch", "baseCommit", "repositoryRoot"] {
            assert_eq!(properties[name]["type"], json!("string"));
            assert_eq!(properties[name]["required"], json!(true));
        }
    }
}
