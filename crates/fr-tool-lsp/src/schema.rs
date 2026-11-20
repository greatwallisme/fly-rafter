// Rust guideline compliant 2026-11-14
//! The `lsp` tool's parameter and output tables (the catalog-frozen row
//! and the dsh `defineTool` output union).

use serde_json::{Value, json};

use crate::catalog_gen;

/// The `lsp` parameter table, parsed from the catalog row (single source:
/// the earlier hand-written twin drifted from the catalog's `required`
/// array).
///
/// # Panics
///
/// Panics when the generated catalog constant stops being valid JSON, which
/// is a build artefact defect (the generator emits it).
#[must_use]
pub fn lsp_parameters() -> Value {
    serde_json::from_str(catalog_gen::LSP_PARAMETERS_JSON)
        .expect("the generated lsp parameter table is valid JSON")
}

/// The `lsp` output contract (the dsh `defineTool` `output.schema`
/// verbatim two-arm union over the shared position/range shapes).
#[must_use]
pub fn lsp_output_schema() -> Value {
    let position = |required: bool| {
        json!({
            "type": "object",
            "additionalProperties": false,
            "properties": {
                "line": { "type": "integer", "required": true },
                "character": { "type": "integer", "required": true },
            },
            "required": required,
        })
    };
    // One range generator for both arms: the locations arm used to inline
    // its own copy, so a change to the shared shape could miss it
    // (session.md item 51).
    // One generator for both arms: the locations arm used to inline its own
    // copy, so a change to the shared shape could miss it
    // (session.md item 51). `required` is the authoring boolean the dialect
    // standardizer folds into an array, so `false` must stay absent.
    let range = |required: bool| {
        let mut shape = json!({
            "type": "object",
            "additionalProperties": false,
            "properties": {
                "start": position(true),
                "end": position(true),
            },
        });
        if required {
            shape["required"] = json!(true);
        }
        shape
    };
    json!({
        "oneOf": [
            {
                "type": "object",
                "additionalProperties": false,
                "properties": {
                    "kind": { "type": "string", "required": true, "const": "locations" },
                    "locations": {
                        "type": "array",
                        "required": true,
                        "items": {
                            "type": "object",
                            "additionalProperties": false,
                            "properties": {
                                "uri": { "type": "string", "required": true },
                                "range": range(true),
                            },
                        },
                    },
                    "resolvedWorkspaceUri": { "type": "string", "required": true },
                },
            },
            {
                "type": "object",
                "additionalProperties": false,
                "properties": {
                    "kind": { "type": "string", "required": true, "const": "hover" },
                    "hover": {
                        "required": true,
                        "oneOf": [
                            { "type": "null" },
                            {
                                "type": "object",
                                "additionalProperties": false,
                                "properties": {
                                    "contents": { "type": "string", "required": true },
                                    "range": range(false),
                                },
                            },
                        ],
                    },
                },
            },
        ],
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The lsp tables pin their catalog rows (Q97-A: the four rows,
    /// the enum, and the two-arm output union).
    #[test]
    fn lsp_tools_pin_the_catalog_tables() {
        let parameters = super::lsp_parameters();
        let keys = parameters
            .pointer("/properties")
            .and_then(Value::as_object)
            .expect("lsp properties");
        assert_eq!(
            keys.keys().collect::<Vec<_>>(),
            vec!["operation", "file_path", "line", "character"]
        );
        assert_eq!(
            keys["operation"]["enum"],
            serde_json::json!([
                "goToDefinition",
                "findReferences",
                "goToImplementation",
                "hover"
            ])
        );
        assert_eq!(
            parameters["required"],
            serde_json::json!(["operation", "file_path", "line", "character"]),
            "the catalog's required array is the single source"
        );
        assert_eq!(keys["line"]["type"], serde_json::json!("number"));
        assert_eq!(keys["character"]["type"], serde_json::json!("number"));
        assert_eq!(
            keys["operation"]["description"],
            serde_json::json!(catalog_gen::LSP_OPERATION_TEXT)
        );
        assert_eq!(
            keys["file_path"]["description"],
            serde_json::json!(catalog_gen::LSP_FILE_PATH_TEXT)
        );
        let output = super::lsp_output_schema();
        let arms = output["oneOf"].as_array().expect("two arms");
        assert_eq!(arms.len(), 2);
        let locations = &arms[0]["properties"];
        assert_eq!(locations["kind"]["const"], serde_json::json!("locations"));
        assert_eq!(
            locations["resolvedWorkspaceUri"]["required"],
            serde_json::json!(true)
        );
        let hover = &arms[1]["properties"];
        assert_eq!(hover["kind"]["const"], serde_json::json!("hover"));
        let hover_arms = hover["hover"]["oneOf"].as_array().expect("hover union");
        assert_eq!(hover_arms.len(), 2);
        assert_eq!(hover_arms[0], serde_json::json!({ "type": "null" }));
    }
}
