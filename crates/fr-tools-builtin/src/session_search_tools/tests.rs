use super::*;
use crate::session_query::{EngineConfig, QueryLog, QueryWire, SessionQueryEngine};
use crate::session_query_tools::BAKED_MAX_SEARCH_RESULTS;
use std::sync::Arc;

/// The scripted wire for the tool bodies: one live session with a
/// configurable header, and the projection state.
struct ToolWire {
    header: Value,
    boundary: Option<Value>,
}

impl QueryWire for ToolWire {
    fn session_read(&self, id: &str) -> Result<Option<QueryLog>, String> {
        Ok(Some(QueryLog {
            header: {
                let mut header = self.header.clone();
                header["id"] = json!(id);
                header
            },
            inherited_event_count: 0,
            events: Vec::new(),
        }))
    }

    fn persisted_list(&self) -> Result<Vec<Value>, String> {
        Ok(Vec::new())
    }

    fn persisted_cold_read(&self, _id: &str) -> Result<Option<QueryLog>, String> {
        Ok(None)
    }

    fn projection_state(&self, _session: &str, _key: &str) -> Result<Option<Value>, String> {
        Ok(self.boundary.clone())
    }
}

/// The scripted session-search service: disabled by default, with
/// configurable capabilities, results, and wire failures.
#[derive(Default)]
struct FakeSearch {
    enabled: bool,
    indexed_fields: Vec<SessionSearchField>,
    result: Option<SessionSearchResult>,
    within: Option<SessionSearchWithinResult>,
    error: Option<String>,
}

impl SessionSearchWire for FakeSearch {
    fn capabilities(&self) -> Result<SessionSearchCapabilities, String> {
        let indexed_fields = if self.indexed_fields.is_empty() {
            vec![
                SessionSearchField::Title,
                SessionSearchField::Prompt,
                SessionSearchField::Response,
                SessionSearchField::Thinking,
                SessionSearchField::ToolCall,
            ]
        } else {
            self.indexed_fields.clone()
        };
        Ok(SessionSearchCapabilities {
            enabled: self.enabled,
            indexed_fields,
            max_limit: 100,
        })
    }

    fn search(&self, _request: &SessionSearchRequest) -> Result<SessionSearchResult, String> {
        if let Some(error) = &self.error {
            return Err(error.clone());
        }
        Ok(self.result.clone().unwrap_or(SessionSearchResult {
            items: Vec::new(),
            has_more: false,
            complete: true,
        }))
    }

    fn search_session(
        &self,
        _request: &SessionSearchWithinRequest,
    ) -> Result<SessionSearchWithinResult, String> {
        if let Some(error) = &self.error {
            return Err(error.clone());
        }
        Ok(self
            .within
            .clone()
            .unwrap_or_else(|| SessionSearchWithinResult {
                session_id: "s1".to_owned(),
                cwd: None,
                items: Vec::new(),
                has_more: false,
                complete: true,
            }))
    }
}

fn runtime_with_search(cwd: Option<&str>, search: FakeSearch) -> SessionQueryRuntime {
    let mut header = json!({ "createdAt": 1_000, "isSeeded": false });
    if let Some(cwd) = cwd {
        header["cwd"] = json!(cwd);
    }
    let wire = ToolWire {
        header,
        boundary: None,
    };
    SessionQueryRuntime {
        engine: Arc::new(SessionQueryEngine::new(
            Arc::new(wire),
            EngineConfig::default(),
        )),
        search: Arc::new(search),
        max_search_results: BAKED_MAX_SEARCH_RESULTS,
    }
}

/// The tool runtime over one workspace header with a disabled search.
fn runtime_with(cwd: Option<&str>) -> SessionQueryRuntime {
    runtime_with_search(cwd, FakeSearch::default())
}

#[test]
fn session_search_walks_the_filters_then_queries_the_search_service() {
    let runtime = runtime_with(None);
    // The missing workspace refuses before the query normalization.
    let error = execute_session_search(&json!({ "query": "x" }), Some("s1"), &runtime)
        .expect_err("no workspace");
    assert_eq!(
        error.message,
        "cross-session search is unavailable because the caller session has no workspace"
    );

    let runtime = runtime_with(Some("/repo"));
    // The blank query refuses before the provider leg.
    let error =
        execute_session_search(&json!({ "query": "  " }), Some("s1"), &runtime).expect_err("blank");
    assert_eq!(
        error.message,
        "session-search query must contain non-whitespace text"
    );
    // The parent ids whose corpus authorization answers nothing
    // collapse onto the empty text (the empty array itself refuses
    // the dsh non-empty assert).
    let value = execute_session_search(
        &json!({ "query": "x", "parent_session_ids": ["unknown-parent"] }),
        Some("s1"),
        &runtime,
    )
    .expect("unauthorized parents");
    assert_eq!(value, json!(format_empty_session_search()));
    // The disabled service answers the dsh disabled refusal.
    let error = execute_session_search(&json!({ "query": "x" }), Some("s1"), &runtime)
        .expect_err("disabled");
    assert_eq!(error.code.as_deref(), Some("SESSION_SEARCH_DISABLED"));
    assert_eq!(
        error.message,
        "session search is unavailable in this deployment"
    );
    // An enabled service returns its hits, authorized against the
    // caller workspace.
    let search = FakeSearch {
        enabled: true,
        result: Some(SessionSearchResult {
            items: vec![SessionSearchSessionHit {
                session_id: "s1".to_owned(),
                title: Some("Plan".to_owned()),
                cwd: Some("/repo".to_owned()),
                created_at: 1_000,
                parent_session: None,
                r#match: SessionSearchMatch {
                    field: SessionSearchField::Prompt,
                    seq: Some(3),
                    time: 1_001,
                    snippet: "zebra prompt".to_owned(),
                    highlights: vec![],
                },
            }],
            has_more: false,
            complete: true,
        }),
        ..FakeSearch::default()
    };
    let runtime = runtime_with_search(Some("/repo"), search);
    let value =
        execute_session_search(&json!({ "query": "zebra" }), Some("s1"), &runtime).expect("search");
    let text = value.as_str().expect("text");
    assert!(text.contains("Session search results (1):"));
    assert!(text.contains("Session s1 — Plan"));
    assert!(text.contains("Match: seq 3 | prompt |"));
    assert!(text.contains("Snippet: zebra prompt"));
    // A requested field this deployment does not index refuses
    // naming the indexed fields.
    let runtime = runtime_with_search(
        Some("/repo"),
        FakeSearch {
            enabled: true,
            ..FakeSearch::default()
        },
    );
    let error = execute_session_search(
        &json!({ "query": "x", "fields": ["tool-result"] }),
        Some("s1"),
        &runtime,
    )
    .expect_err("unindexed");
    assert_eq!(error.code.as_deref(), Some("SESSION_SEARCH_INVALID_FILTER"));
    assert!(error.message.contains("indexed fields: title, prompt"));
}

#[test]
fn event_search_caps_the_current_session_step() {
    let runtime = runtime_with(Some("/repo"));
    // The absent boundary marker refuses with the dsh text.
    let error = execute_event_search(&json!({ "query": "x" }), Some("s1"), &runtime)
        .expect_err("no boundary");
    assert_eq!(
        error.code.as_deref(),
        Some("SESSION_QUERY_TOOL_NO_CURRENT_STEP")
    );
    assert_eq!(
        error.message,
        "current-session search requires an active step boundary"
    );

    // The null marker caps the range to the degenerate bound the
    // filter validation rejects.
    let wire = ToolWire {
        header: json!({ "createdAt": 1_000, "isSeeded": false, "cwd": "/repo" }),
        boundary: Some(json!({ "lastStepStartSeq": Value::Null })),
    };
    let degenerate = SessionQueryRuntime {
        engine: Arc::new(SessionQueryEngine::new(
            Arc::new(wire),
            EngineConfig::default(),
        )),
        search: Arc::new(FakeSearch::default()),
        max_search_results: BAKED_MAX_SEARCH_RESULTS,
    };
    let error = execute_event_search(&json!({ "query": "x" }), Some("s1"), &degenerate)
        .expect_err("degenerate");
    assert_eq!(
        error.message,
        "sequence upper bound must be a non-negative safe integer"
    );
}
