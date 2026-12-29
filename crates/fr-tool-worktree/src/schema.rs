// Rust guideline compliant 2026-12-29
//! The `enter_worktree` / `exit_worktree` parameter and output tables
//! (the dsh 0.4.0 `defineTool` shapes).

use serde_json::{Value, json};

use crate::tool_texts_v4;

/// The `enter_worktree` parameter table (dsh `defineTool` parameters).
#[must_use]
pub fn enter_worktree_parameters() -> Value {
    json!({
        "type": "object",
        "properties": {
            "name": {
                "type": "string",
                "description": tool_texts_v4::ENTER_WORKTREE_NAME_TEXT,
            },
            "from": {
                "type": "string",
                "description": tool_texts_v4::ENTER_WORKTREE_FROM_TEXT,
            },
        },
    })
}

/// The `exit_worktree` parameter table (the empty object).
#[must_use]
pub fn exit_worktree_parameters() -> Value {
    json!({
        "type": "object",
        "properties": {},
    })
}

/// The `enter_worktree` output contract (the dsh `ENTERED_SCHEMA`: the
/// four entered fields plus `created`).
#[must_use]
pub fn enter_worktree_output_schema() -> Value {
    json!({
        "type": "object",
        "additionalProperties": false,
        "properties": {
            "path": { "type": "string", "required": true },
            "branch": { "type": "string" },
            "baseCommit": { "type": "string" },
            "repositoryRoot": { "type": "string", "required": true },
            "created": { "type": "boolean", "required": true },
        },
    })
}

/// The `exit_worktree` output contract (the dsh `EXITED_SCHEMA`).
#[must_use]
pub fn exit_worktree_output_schema() -> Value {
    json!({
        "type": "object",
        "additionalProperties": false,
        "properties": {
            "path": { "type": "string", "required": true },
            "branch": { "type": "string" },
            "baseCommit": { "type": "string" },
            "repositoryRoot": { "type": "string", "required": true },
        },
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The `enter_worktree` parameters pin the two optional rows.
    #[test]
    fn enter_parameters_pin_the_two_rows() {
        let parameters = enter_worktree_parameters();
        let properties = parameters
            .pointer("/properties")
            .and_then(Value::as_object)
            .expect("properties");
        assert_eq!(properties.keys().collect::<Vec<_>>(), vec!["name", "from"]);
        assert_eq!(properties["name"]["type"], json!("string"));
        assert_eq!(
            properties["name"]["description"],
            json!(tool_texts_v4::ENTER_WORKTREE_NAME_TEXT)
        );
        assert_eq!(properties["from"]["type"], json!("string"));
        assert_eq!(
            properties["from"]["description"],
            json!(tool_texts_v4::ENTER_WORKTREE_FROM_TEXT)
        );
        assert!(parameters.get("required").is_none());
    }

    /// The `exit_worktree` parameters are the empty object.
    #[test]
    fn exit_parameters_are_the_empty_object() {
        let parameters = exit_worktree_parameters();
        assert_eq!(parameters["type"], json!("object"));
        assert_eq!(parameters["properties"], json!({}));
        assert!(parameters.get("required").is_none());
    }

    /// The two output schemas carry their required and optional fields.
    #[test]
    fn output_schemas_pin_the_fields() {
        let entered = enter_worktree_output_schema();
        assert_eq!(entered["additionalProperties"], json!(false));
        let properties = entered["properties"].as_object().expect("properties");
        assert_eq!(
            properties.keys().collect::<Vec<_>>(),
            vec!["path", "branch", "baseCommit", "repositoryRoot", "created"]
        );
        assert_eq!(properties["created"]["required"], json!(true));
        assert_eq!(properties["baseCommit"].get("required"), None);

        let exited = exit_worktree_output_schema();
        let properties = exited["properties"].as_object().expect("properties");
        assert_eq!(
            properties.keys().collect::<Vec<_>>(),
            vec!["path", "branch", "baseCommit", "repositoryRoot"]
        );
        assert_eq!(properties["path"]["required"], json!(true));
        assert_eq!(properties["branch"].get("required"), None);
    }
}
