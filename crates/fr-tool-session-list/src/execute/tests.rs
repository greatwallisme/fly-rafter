// Rust guideline compliant 2026-12-30
//! Tests for the two read-only Session list bodies.
use serde_json::json;

use super::*;

#[derive(Default)]
struct FakeBackend {
    workspaces: Vec<Value>,
    archived: Vec<String>,
    headers: Vec<Value>,
    live: BTreeMap<String, bool>,
    live_states: BTreeMap<(String, String), Value>,
    live_error: Option<String>,
    cache: BTreeMap<String, Value>,
    predecessor: BTreeMap<String, Value>,
}

impl ListingBackend for FakeBackend {
    fn workspace_baseline(&self) -> Result<Value, String> {
        Ok(json!({
            "items": self.workspaces,
            "archivedSessionIds": self.archived,
            "pinnedSessionIds": [],
        }))
    }

    fn persisted_list(&self) -> Result<Vec<Value>, String> {
        Ok(self.headers.clone())
    }

    fn live_set(&self, ids: &[String]) -> Result<BTreeMap<String, bool>, String> {
        Ok(ids
            .iter()
            .map(|id| (id.clone(), self.live.get(id).copied().unwrap_or(false)))
            .collect())
    }

    fn live_state(&self, id: &str, key: &str) -> Result<Option<Value>, String> {
        if let Some(error) = &self.live_error {
            return Err(error.clone());
        }
        Ok(self
            .live_states
            .get(&(id.to_owned(), key.to_owned()))
            .cloned())
    }

    fn cached_projections(
        &self,
        header: &Value,
        keys: &[&str],
        accept_lower_format_version: bool,
    ) -> Result<Option<Value>, String> {
        let id = header.get("id").and_then(Value::as_str).unwrap_or_default();
        let table = if accept_lower_format_version {
            &self.predecessor
        } else {
            &self.cache
        };
        let Some(snapshot) = table.get(id) else {
            return Ok(None);
        };
        let mut values = serde_json::Map::new();
        for key in keys {
            if let Some(value) = snapshot.get(*key) {
                values.insert((*key).to_owned(), value.clone());
            }
        }
        if values.is_empty() {
            return Ok(None);
        }
        Ok(Some(json!({ "values": values, "asOfSeq": 1 })))
    }
}

fn header(id: &str, created_at: i64) -> Value {
    json!({ "id": id, "version": 4, "createdAt": created_at, "isSeeded": false })
}

fn workspace(id: &str, path: &str, sessions: &[&str], title: &str) -> Value {
    json!({
        "workspaceId": id,
        "path": path,
        "title": title,
        "sessionIds": sessions,
        "createdAt": "2026-01-01T00:00:00.000Z",
        "updatedAt": "2026-01-02T00:00:00.000Z",
    })
}

fn item(id: &str, created_at: i64, updated_at: i64, title: Option<&str>) -> Value {
    json!({
        "session_id": id,
        "title": title,
        "created_at": crate::instant::canonical_instant(created_at),
        "updated_at": crate::instant::canonical_instant(updated_at),
    })
}

#[test]
fn lists_empty_workspaces_in_registry_order_and_pages_them() {
    let backend = FakeBackend {
        workspaces: vec![
            workspace("z-workspace", "/first", &[], "First"),
            workspace("a-workspace", "/second", &[], "Second"),
        ],
        ..FakeBackend::default()
    };
    let rows = list_workspace(&backend, &json!({})).expect("rows");
    assert_eq!(
        rows,
        json!([
            {
                "workspace_id": "z-workspace",
                "title": "First",
                "path": "/first",
                "created_at": "2026-01-01T00:00:00.000Z",
                "updated_at": "2026-01-02T00:00:00.000Z",
            },
            {
                "workspace_id": "a-workspace",
                "title": "Second",
                "path": "/second",
                "created_at": "2026-01-01T00:00:00.000Z",
                "updated_at": "2026-01-02T00:00:00.000Z",
            },
        ])
    );
    assert_eq!(
        list_workspace(&backend, &json!({ "limit": 1, "offset": 1 })).expect("page"),
        json!([{
            "workspace_id": "a-workspace",
            "title": "Second",
            "path": "/second",
            "created_at": "2026-01-01T00:00:00.000Z",
            "updated_at": "2026-01-02T00:00:00.000Z",
        }])
    );
    assert_eq!(
        list_workspace(&backend, &json!({ "offset": 2 })).expect("past end"),
        json!([])
    );
    assert_eq!(
        list_session(&backend, &json!({})).expect("sessions"),
        json!([])
    );
}

#[test]
fn uses_live_metadata_cached_metadata_and_creation_time() {
    let mut live_states = BTreeMap::new();
    live_states.insert(("live".to_owned(), "title".to_owned()), json!("Live title"));
    live_states.insert(
        ("live".to_owned(), "sessionListMetadata".to_owned()),
        json!({ "blank": false, "lastPromptAt": 150 }),
    );
    let backend = FakeBackend {
        headers: vec![
            header("cold", 10),
            header("missing", 30),
            header("live", 20),
        ],
        live: BTreeMap::from([("live".to_owned(), true)]),
        live_states,
        cache: BTreeMap::from([(
            "cold".to_owned(),
            json!({
                "title": "Cold title",
                "sessionListMetadata": { "blank": false, "lastPromptAt": 100 },
            }),
        )]),
        ..FakeBackend::default()
    };
    let rows = list_session(&backend, &json!({})).expect("rows");
    assert_eq!(
        rows,
        json!([
            item("live", 20, 150, Some("Live title")),
            item("cold", 10, 100, Some("Cold title")),
            item("missing", 30, 30, None),
        ])
    );
}

#[test]
fn a_live_unit_failure_fails_the_listing() {
    let backend = FakeBackend {
        headers: vec![header("live", 20)],
        live: BTreeMap::from([("live".to_owned(), true)]),
        live_error: Some("title unit stopped".to_owned()),
        ..FakeBackend::default()
    };
    let error = list_session(&backend, &json!({})).expect_err("failure");
    assert!(error.message.contains("title unit stopped"), "{error:?}");
    assert_eq!(error.name, "Error");
}

#[test]
fn a_predecessor_cache_keeps_only_the_title_hint() {
    let backend = FakeBackend {
        headers: vec![header("predecessor", 10)],
        predecessor: BTreeMap::from([(
            "predecessor".to_owned(),
            json!({ "title": "Prior title" }),
        )]),
        ..FakeBackend::default()
    };
    assert_eq!(
        list_session(&backend, &json!({})).expect("rows"),
        json!([item("predecessor", 10, 10, Some("Prior title"))])
    );
}

#[test]
fn filters_archive_and_subagents_before_sorting_and_pagination() {
    let backend = FakeBackend {
        headers: vec![
            header("z", 100),
            header("b", 100),
            header("a", 100),
            header("archived", 500),
            json!({
                "id": "child", "version": 4, "createdAt": 200,
                "isSeeded": false, "origin": "subagent", "parentSession": "z",
            }),
        ],
        archived: vec!["archived".to_owned()],
        ..FakeBackend::default()
    };
    assert_eq!(
        list_session(&backend, &json!({ "limit": 1, "offset": 1 })).expect("page"),
        json!([item("b", 100, 100, None)])
    );
    assert_eq!(
        list_session(&backend, &json!({})).expect("rows"),
        json!([
            item("a", 100, 100, None),
            item("b", 100, 100, None),
            item("z", 100, 100, None),
        ])
    );
    assert_eq!(
        list_session(&backend, &json!({ "archived": true })).expect("archived"),
        json!([item("archived", 500, 500, None)])
    );
    assert_eq!(
        list_session(&backend, &json!({ "archived": true, "offset": 1 })).expect("past"),
        json!([])
    );
}

#[test]
fn breaks_cached_activity_ties_by_id() {
    let headers = vec![header("a", 10), header("b", 20), header("z", 30)];
    let cache = headers
        .iter()
        .map(|header| {
            let id = header["id"].as_str().unwrap_or_default().to_owned();
            (
                id,
                json!({ "sessionListMetadata": { "blank": false, "lastPromptAt": 100 } }),
            )
        })
        .collect();
    let backend = FakeBackend {
        headers,
        cache,
        ..FakeBackend::default()
    };
    assert_eq!(
        list_session(&backend, &json!({})).expect("rows"),
        json!([
            item("a", 10, 100, None),
            item("b", 20, 100, None),
            item("z", 30, 100, None),
        ])
    );
}

#[test]
fn workspace_selection_lists_only_members() {
    let mut headers = vec![
        header("parent", 10),
        header("member", 20),
        header("same-cwd", 30),
        json!({
            "id": "assigned-child", "version": 4, "createdAt": 50,
            "isSeeded": false, "origin": "subagent", "parentSession": "parent",
        }),
        header("other-member", 60),
    ];
    for header in &mut headers {
        if let Some(id) = header["id"].as_str() {
            header["cwd"] = json!(if id == "other-member" {
                "/other"
            } else {
                "/primary"
            });
        }
    }
    let backend = FakeBackend {
        headers,
        workspaces: vec![
            workspace(
                "primary",
                "/primary",
                &["parent", "member", "assigned-child"],
                "Primary",
            ),
            workspace("other", "/other", &["other-member"], "Other"),
        ],
        archived: vec!["parent".to_owned()],
        ..FakeBackend::default()
    };
    assert_eq!(
        list_session(&backend, &json!({ "workspace_id": "primary" })).expect("primary"),
        json!([item("member", 20, 20, None)])
    );
    assert_eq!(
        list_session(
            &backend,
            &json!({ "workspace_id": "primary", "archived": true })
        )
        .expect("archived"),
        json!([item("parent", 10, 10, None)])
    );
    assert_eq!(
        list_session(&backend, &json!({ "workspace_id": "other" })).expect("other"),
        json!([item("other-member", 60, 60, None)])
    );
    assert_eq!(
        list_session(&backend, &json!({})).expect("all"),
        json!([
            item("other-member", 60, 60, None),
            item("same-cwd", 30, 30, None),
            item("member", 20, 20, None),
        ])
    );
}

#[test]
fn defaults_to_twenty_rows_and_accepts_the_upper_limit() {
    let headers = (0..101)
        .map(|index| header(&format!("session-{index:03}"), index))
        .collect();
    let backend = FakeBackend {
        headers,
        ..FakeBackend::default()
    };
    let rows = list_session(&backend, &json!({})).expect("default");
    assert_eq!(rows.as_array().map(Vec::len), Some(20));
    let rows = list_session(&backend, &json!({ "limit": 100 })).expect("hundred");
    assert_eq!(rows.as_array().map(Vec::len), Some(100));
    assert_eq!(
        list_session(&backend, &json!({ "limit": 100, "offset": 100 })).expect("tail"),
        json!([item("session-000", 0, 0, None)])
    );
}

#[test]
fn rejects_invalid_pagination_with_invalid_args() {
    for args in [
        json!({ "limit": 0 }),
        json!({ "limit": 101 }),
        json!({ "limit": 1.5 }),
        json!({ "offset": -1 }),
        json!({ "offset": 1.5 }),
        json!({ "offset": 9_007_199_254_740_992_i64 }),
        json!({ "offset": i64::MIN }),
    ] {
        let error = resolve_page(&args).expect_err("invalid");
        assert_eq!(error.code.as_deref(), Some("INVALID_ARGS"), "{args}");
        assert_eq!(error.name, "ToolArgsError", "{args}");
    }
    assert_eq!(
        resolve_page(&json!({ "limit": 1.0, "offset": 0.0 })).expect("integral floats"),
        super::Page {
            limit: 1,
            offset: 0
        }
    );
}

#[test]
fn rejects_an_unknown_workspace_with_a_typed_failure() {
    let backend = FakeBackend::default();
    let error = list_session(&backend, &json!({ "workspace_id": "absent" }))
        .expect_err("unknown workspace");
    assert_eq!(error.code.as_deref(), Some("INVALID_ARGS"));
    assert_eq!(error.name, "ToolArgsError");
    assert_eq!(
        error.message,
        "workspace_id \"absent\" is not registered; use list_workspace to find a workspace"
    );
    assert_eq!(BodyError::args("x").code.as_deref(), Some("INVALID_ARGS"));
}
