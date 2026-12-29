use super::*;

fn config() -> SearchQueryPlanConfig {
    SearchQueryPlanConfig {
        indexed_fields: vec![
            SessionSearchField::Title,
            SessionSearchField::Prompt,
            SessionSearchField::Response,
            SessionSearchField::Thinking,
            SessionSearchField::ToolCall,
        ],
        default_fields: vec![
            SessionSearchField::Title,
            SessionSearchField::Prompt,
            SessionSearchField::Response,
            SessionSearchField::Thinking,
            SessionSearchField::ToolCall,
        ],
        default_limit: 20,
        max_limit: 100,
    }
}

fn query(text: &str) -> SessionSearchQuery {
    SessionSearchQuery {
        query: text.to_owned(),
        scope: None,
        require_cwd: None,
        fields: None,
        include_session_ids: None,
        exclude_session_ids: None,
        origins: None,
        parent_sessions: None,
        created_at: None,
        event_time: None,
        event_seq: None,
        limit: None,
    }
}

#[test]
fn query_validation_refuses_bad_shapes() {
    assert_eq!(
        resolve_session_search_query(&query("  "), &config())
            .expect_err("blank")
            .code,
        SessionSearchErrorCode::InvalidQuery
    );
    assert_eq!(
        resolve_session_search_query(&query("a\0b"), &config())
            .expect_err("nul")
            .code,
        SessionSearchErrorCode::InvalidQuery
    );
    let mut limited = query("ok");
    limited.limit = Some(0);
    assert_eq!(
        resolve_session_search_query(&limited, &config())
            .expect_err("limit")
            .code,
        SessionSearchErrorCode::InvalidLimit
    );
    let mut empty_fields = query("ok");
    empty_fields.fields = Some(Vec::new());
    assert_eq!(
        resolve_session_search_query(&empty_fields, &config())
            .expect_err("fields")
            .code,
        SessionSearchErrorCode::InvalidFilter
    );
    let mut unindexed = query("ok");
    unindexed.fields = Some(vec![SessionSearchField::ToolResult]);
    let resolved = resolve_session_search_query(&unindexed, &config()).expect("resolved");
    assert!(!resolved.search_title);
    assert_eq!(resolved.event_fields, vec![]);
    assert!(compile_session_predicate(&resolved).impossible);
}

#[test]
fn predicate_compiles_filters_and_impossible_shapes() {
    let mut spec = query("ok");
    spec.scope = Some(fr_wire::session_search::SessionSearchScope::Workspace {
        paths: vec!["/w/a".to_owned(), "/w/a".to_owned()],
    });
    spec.require_cwd = Some(true);
    spec.origins = Some(vec![None, Some("rewind".to_owned())]);
    spec.created_at = Some(SessionSearchNumberRange {
        from: Some(10),
        to: Some(20),
    });
    let resolved = resolve_session_search_query(&spec, &config()).expect("resolved");
    assert_eq!(resolved.workspace_paths, Some(vec!["/w/a".to_owned()]));
    let predicate = compile_session_predicate(&resolved);
    assert!(!predicate.impossible);
    assert!(
        predicate
            .sql
            .contains("s.cwd IN (SELECT value FROM json_each(?))")
    );
    assert!(predicate.sql.contains("s.cwd IS NOT NULL"));
    assert!(
        predicate
            .sql
            .contains("(s.origin IN (SELECT value FROM json_each(?)) OR s.origin IS NULL)")
    );
    assert!(predicate.sql.contains("s.created_at >= ?"));
    assert_eq!(predicate.params.len(), 4);
    let mut empty = query("ok");
    empty.origins = Some(Vec::new());
    let resolved = resolve_session_search_query(&empty, &config()).expect("resolved");
    assert!(compile_session_predicate(&resolved).impossible);
    let mut reversed = query("ok");
    reversed.created_at = Some(SessionSearchNumberRange {
        from: Some(20),
        to: Some(10),
    });
    let resolved = resolve_session_search_query(&reversed, &config()).expect("resolved");
    assert!(compile_session_predicate(&resolved).impossible);
}
