use super::*;

#[test]
fn config_resolves_defaults_and_refuses_inconsistent_rows() {
    let config = ResolvedConfig::from_value(&Value::Null).expect("defaults");
    assert_eq!(config.default_limit, 20);
    assert_eq!(config.max_limit, 100);
    assert_eq!(config.snippet_chars, 160);
    assert_eq!(config.indexed_fields.len(), 6);
    assert_eq!(config.default_fields.len(), 5);
    let bad = ResolvedConfig::from_value(&serde_json::json!({
        "default-limit": 200,
        "max-limit": 100,
    }))
    .expect_err("defaultLimit exceeds maxLimit");
    assert_eq!(bad.code, SessionSearchErrorCode::InvalidConfig);
    let bad = ResolvedConfig::from_value(&serde_json::json!({
        "default-fields": ["tool-result"],
    }))
    .expect_err("no indexed field");
    assert_eq!(bad.code, SessionSearchErrorCode::InvalidConfig);
    let bad = ResolvedConfig::from_value(&serde_json::json!({
        "candidate-limit": 10,
        "candidate-depth": 5,
    }))
    .expect_err("candidateLimit exceeds candidateDepth");
    assert_eq!(bad.code, SessionSearchErrorCode::InvalidConfig);
    let thinking_off = ResolvedConfig::from_value(&serde_json::json!({
        "index-thinking": false,
        "index-tool-results": true,
    }))
    .expect("resolved");
    assert!(
        !thinking_off
            .indexed_fields
            .contains(&SessionSearchField::Thinking)
    );
    assert!(
        thinking_off
            .indexed_fields
            .contains(&SessionSearchField::ToolResult)
    );
    assert!(
        !thinking_off
            .default_fields
            .contains(&SessionSearchField::Thinking)
    );
}

#[test]
fn default_index_path_is_memory_for_an_unidentified_store() {
    assert_eq!(default_index_path(None, "[]"), ":memory:");
    let path = default_index_path(Some("[\"zstd\",\"/tmp/sessions\"]"), "[]");
    assert!(path.ends_with(".sqlite"));
}
