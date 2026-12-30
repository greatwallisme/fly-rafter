//! Provider integration tests over a fake persistence wire: cross-session and
//! single-session search, filters, streaming, forks, and incremental indexing.

use std::collections::HashMap;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use fr_session_search_sqlite::index::{ResolvedConfig, SearchProvider};
use fr_session_search_sqlite::source::{
    IndexedEvent, PersistenceWire, SessionRead, SessionSnapshot,
};
use fr_session_search_sqlite::warmup::WarmupWorker;
use fr_wire::event::SessionEvent;
use fr_wire::header::SessionHeader;
use fr_wire::session_search::{
    SessionSearchField, SessionSearchRequest, SessionSearchScope, SessionSearchStreamFrame,
    SessionSearchStreamRequest,
};
use serde_json::{Value, json};

#[derive(Debug, Clone)]
struct Stored {
    header: SessionHeader,
    events: Vec<SessionEvent>,
    revision: String,
    inherited: u64,
}

#[derive(Debug, Default)]
struct FakeStore {
    sessions: Mutex<HashMap<String, Stored>>,
    lists: AtomicUsize,
}

impl FakeStore {
    fn put(&self, id: &str, cwd: Option<&str>, created_at: i64, events: Vec<SessionEvent>) {
        self.put_with(id, cwd, created_at, None, None, 0, events);
    }

    #[expect(
        clippy::too_many_arguments,
        reason = "the test fixture builder takes the header fields explicitly"
    )]
    fn put_with(
        &self,
        id: &str,
        cwd: Option<&str>,
        created_at: i64,
        parent: Option<&str>,
        origin: Option<&str>,
        inherited: u64,
        events: Vec<SessionEvent>,
    ) {
        let header: SessionHeader = serde_json::from_value(json!({
            "version": 4,
            "id": id,
            "createdAt": created_at,
            "cwd": cwd,
            "parentSession": parent,
            "isSeeded": inherited > 0,
            "origin": origin,
        }))
        .expect("header");
        let revision = format!("rev-{}-{}", events.len(), inherited);
        self.sessions.lock().expect("lock").insert(
            id.to_owned(),
            Stored {
                header,
                events,
                revision,
                inherited,
            },
        );
    }

    #[expect(
        clippy::significant_drop_tightening,
        reason = "the test store lock guards the whole mutation"
    )]
    fn append(&self, id: &str, events: Vec<SessionEvent>) {
        let mut sessions = self.sessions.lock().expect("lock");
        let stored = sessions.get_mut(id).expect("stored session");
        stored.events.extend(events);
        stored.revision = format!("rev-{}", stored.events.len());
    }
}

impl PersistenceWire for FakeStore {
    fn list(&self) -> Result<Vec<SessionSnapshot>, String> {
        self.lists.fetch_add(1, Ordering::Relaxed);
        let sessions = self.sessions.lock().expect("lock");
        Ok(sessions
            .values()
            .map(|stored| SessionSnapshot {
                header: stored.header.clone(),
                revision: stored.revision.clone(),
            })
            .collect())
    }

    fn stat(&self, id: &str) -> Result<Option<SessionSnapshot>, String> {
        let sessions = self.sessions.lock().expect("lock");
        Ok(sessions.get(id).map(|stored| SessionSnapshot {
            header: stored.header.clone(),
            revision: stored.revision.clone(),
        }))
    }

    fn read(&self, id: &str) -> Result<Option<SessionRead>, String> {
        let sessions = self.sessions.lock().expect("lock");
        Ok(sessions.get(id).map(|stored| SessionRead {
            header: stored.header.clone(),
            inherited_event_count: stored.inherited,
            events: stored.events.clone(),
            revision: stored.revision.clone(),
        }))
    }

    fn persistence_id(&self) -> Result<Option<String>, String> {
        Ok(Some("[\"fake\",\"/tmp/fake-sessions\"]".to_owned()))
    }
}

#[expect(
    clippy::needless_pass_by_value,
    reason = "the test helper serializes the event data into the envelope"
)]
fn event(seq: u64, time: i64, kind: &str, data: Value) -> SessionEvent {
    serde_json::from_value(json!({
        "seq": seq,
        "time": time,
        "type": kind,
        "data": data,
    }))
    .unwrap_or_else(|error| panic!("event {kind} at {seq}: {error}"))
}

fn title(seq: u64, time: i64, text: &str) -> SessionEvent {
    event(seq, time, "session/title", json!({ "title": text }))
}

fn prompt(seq: u64, time: i64, text: &str) -> SessionEvent {
    event(
        seq,
        time,
        "user/message",
        json!({
            "role": "user",
            "id": format!("m-{seq}"),
            "content": [{ "type": "text", "text": text }],
            "source": { "kind": "user" },
        }),
    )
}

fn reply(seq: u64, time: i64, text: &str, reasoning: Option<&str>) -> SessionEvent {
    let mut content = vec![json!({ "type": "text", "text": text })];
    if let Some(reasoning) = reasoning {
        content.push(json!({ "type": "reasoning", "text": reasoning }));
    }
    event(
        seq,
        time,
        "assistant/message",
        json!({
            "turn": 1,
            "step": 0,
            "message": {
                "role": "assistant",
                "id": format!("m-{seq}"),
                "content": content,
                "source": { "kind": "model", "provider": "p", "model": "m" },
            },
        }),
    )
}

fn tool_call(seq: u64, time: i64, name: &str, arguments: &str) -> SessionEvent {
    event(
        seq,
        time,
        "tool/call",
        json!({
            "turn": 1,
            "step": 0,
            "callId": format!("c-{seq}"),
            "name": name,
            "arguments": arguments,
        }),
    )
}

fn tool_result(seq: u64, time: i64, text: &str) -> SessionEvent {
    event(
        seq,
        time,
        "tool/result",
        json!({
            "turn": 1,
            "step": 0,
            "message": {
                "role": "tool",
                "id": format!("m-{seq}"),
                "content": [{ "type": "text", "text": text }],
                "source": { "kind": "tool", "callId": format!("c-{}", seq - 1) },
                "toolCallId": format!("c-{}", seq - 1),
            },
        }),
    )
}

fn temp_index(name: &str) -> String {
    let dir = std::env::temp_dir().join(format!(
        "fr-session-search-{name}-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |elapsed| elapsed.as_nanos())
    ));
    std::fs::create_dir_all(&dir).expect("temp dir");
    dir.join("index.sqlite").to_string_lossy().into_owned()
}

#[expect(
    clippy::needless_pass_by_value,
    reason = "the test helper merges the JSON object into the provider config"
)]
fn provider(store: &Arc<FakeStore>, extra: Value) -> SearchProvider {
    let mut config = json!({
        "index-path": temp_index("provider"),
        "query-wait-ms": 1000,
        "build-sessions": 100,
        "build-slice-ms": 60000,
        "refresh-interval-ms": 0,
        "active-search-refresh-ms": 0,
    });
    if let Some(object) = extra.as_object() {
        for (key, value) in object {
            config[key] = value.clone();
        }
    }
    let resolved = ResolvedConfig::from_value(&config).expect("config");
    SearchProvider::new(resolved, Arc::clone(store) as Arc<dyn PersistenceWire>)
}

#[expect(
    clippy::needless_pass_by_value,
    reason = "the test helper wraps the query value into the request document"
)]
fn ids(provider: &SearchProvider, query: Value) -> Vec<String> {
    let request: SessionSearchRequest =
        serde_json::from_value(json!({ "query": query })).expect("request");
    let result = provider.search(&request).expect("search");
    result.items.into_iter().map(|hit| hit.session_id).collect()
}

#[test]
fn finds_titles_prompts_responses_thinking_and_tool_calls() {
    let store = Arc::new(FakeStore::default());
    store.put(
        "a",
        Some("/work/a"),
        1000,
        vec![
            title(2, 1002, "Sqlite design review"),
            prompt(3, 1003, "zebra prompt"),
            reply(
                4,
                1004,
                "The answer mentions pelican.",
                Some("Thinking about walrus"),
            ),
            tool_call(5, 1005, "bash", "{\"command\":\"grep otter\"}"),
            tool_result(6, 1006, "output has narwhal"),
        ],
    );
    let provider = provider(&store, json!({}));
    assert!(provider.capabilities().enabled);
    assert_eq!(
        provider.capabilities().indexed_fields,
        vec![
            SessionSearchField::Title,
            SessionSearchField::Prompt,
            SessionSearchField::Response,
            SessionSearchField::Thinking,
            SessionSearchField::ToolCall,
        ]
    );
    let titled = provider
        .search(&serde_json::from_value(json!({ "query": { "query": "sqlite" } })).expect("req"))
        .expect("search");
    let hit = &titled.items[0];
    assert_eq!(hit.session_id, "a");
    assert_eq!(hit.title.as_deref(), Some("Sqlite design review"));
    assert_eq!(hit.cwd.as_deref(), Some("/work/a"));
    assert_eq!(hit.created_at, 1000);
    assert_eq!(hit.r#match.field, SessionSearchField::Title);
    assert_eq!(hit.r#match.seq, Some(2));
    assert_eq!(hit.r#match.snippet, "Sqlite design review");
    assert_eq!(hit.r#match.highlights[0].start, 0);
    assert_eq!(hit.r#match.highlights[0].end, 6);
    assert_eq!(ids(&provider, json!({ "query": "pelican" })), vec!["a"]);
    assert_eq!(ids(&provider, json!({ "query": "walrus" })), vec!["a"]);
    assert_eq!(ids(&provider, json!({ "query": "otter" })), vec!["a"]);
    assert_eq!(
        ids(&provider, json!({ "query": "narwhal" })),
        Vec::<String>::new()
    );
    assert_eq!(ids(&provider, json!({ "query": "zebra" })), vec!["a"]);
    assert_eq!(
        ids(
            &provider,
            json!({ "query": "zebra", "fields": ["response"] })
        ),
        Vec::<String>::new()
    );
    assert_eq!(ids(&provider, json!({ "query": "peli" })), vec!["a"]);
    assert_eq!(
        ids(
            &provider,
            json!({ "query": "pelican", "fields": ["title"] })
        ),
        Vec::<String>::new()
    );
    assert_eq!(
        ids(
            &provider,
            json!({ "query": "walrus", "fields": ["response"] })
        ),
        Vec::<String>::new()
    );
    assert_eq!(
        ids(&provider, json!({ "query": "!!!" })),
        Vec::<String>::new()
    );
}

#[test]
fn matches_cjk_substrings_and_quoted_phrases() {
    let store = Arc::new(FakeStore::default());
    store.put(
        "cjk",
        None,
        1000,
        vec![reply(2, 1002, "会话搜索核心指标 uses foo.bar now", None)],
    );
    let provider = provider(&store, json!({}));
    let result = provider
        .search(&serde_json::from_value(json!({ "query": { "query": "核心" } })).expect("req"))
        .expect("search");
    let hit = &result.items[0];
    let span = hit.r#match.highlights[0];
    let snippet: String = hit
        .r#match
        .snippet
        .encode_utf16()
        .skip(span.start)
        .take(span.end - span.start)
        .map(|unit| {
            char::decode_utf16([unit])
                .next()
                .and_then(Result::ok)
                .unwrap_or('\u{FFFD}')
        })
        .collect();
    assert_eq!(snippet, "核心");
    assert_eq!(ids(&provider, json!({ "query": "搜" })), vec!["cjk"]);
    assert_eq!(
        ids(&provider, json!({ "query": "\"foo.bar\"" })),
        vec!["cjk"]
    );
    assert_eq!(
        ids(&provider, json!({ "query": "foo.bar 指标" })),
        vec!["cjk"]
    );
    assert_eq!(
        ids(&provider, json!({ "query": "核指" })),
        Vec::<String>::new()
    );
}

#[test]
fn indexes_reasoning_and_tool_results_only_when_configured() {
    let store = Arc::new(FakeStore::default());
    store.put(
        "a",
        None,
        1000,
        vec![
            reply(2, 1002, "visible", Some("secretthought")),
            tool_call(3, 1003, "run", "{}"),
            tool_result(4, 1004, &"narwhal ".repeat(10)),
        ],
    );
    let plain = provider(
        &store,
        json!({ "index-thinking": false, "index-path": temp_index("plain") }),
    );
    assert_eq!(
        plain.capabilities().indexed_fields,
        vec![
            SessionSearchField::Title,
            SessionSearchField::Prompt,
            SessionSearchField::Response,
            SessionSearchField::ToolCall,
        ]
    );
    assert_eq!(
        ids(&plain, json!({ "query": "secretthought" })),
        Vec::<String>::new()
    );
    let full = provider(
        &store,
        json!({
            "index-tool-results": true,
            "max-tool-result-bytes": 20,
            "index-path": temp_index("full"),
        }),
    );
    assert_eq!(
        ids(&full, json!({ "query": "narwhal" })),
        Vec::<String>::new()
    );
    assert_eq!(
        ids(
            &full,
            json!({ "query": "narwhal", "fields": ["tool-result"] })
        ),
        vec!["a"]
    );
    let wide = provider(
        &store,
        json!({
            "index-tool-results": true,
            "max-tool-result-bytes": 0,
            "index-path": temp_index("wide"),
        }),
    );
    assert_eq!(
        ids(
            &wide,
            json!({ "query": "narwhal", "fields": ["tool-result"] })
        ),
        vec!["a"]
    );
}

#[test]
fn applies_workspace_archive_creation_and_event_filters() {
    let store = Arc::new(FakeStore::default());
    for (id, cwd, created_at) in [
        ("x", "/w/one", 100),
        ("y", "/w/two", 200),
        ("z", "/w/two", 300),
    ] {
        store.put(
            id,
            Some(cwd),
            created_at,
            vec![
                title(2, created_at, &format!("{id} compass")),
                reply(3, created_at + 5, "compass bearing", None),
            ],
        );
    }
    store.put("nowhere", None, 400, vec![reply(2, 400, "compass", None)]);
    let provider = provider(&store, json!({}));
    let mut all = ids(&provider, json!({ "query": "compass" }));
    all.sort();
    assert_eq!(all, vec!["nowhere", "x", "y", "z"]);
    let mut cwd_only = ids(
        &provider,
        json!({ "query": "compass", "requireCwd": true, "limit": 3 }),
    );
    cwd_only.sort();
    assert_eq!(cwd_only, vec!["x", "y", "z"]);
    let mut scoped = ids(
        &provider,
        json!({ "query": "compass", "scope": { "kind": "workspace", "paths": ["/w/two"] } }),
    );
    scoped.sort();
    assert_eq!(scoped, vec!["y", "z"]);
    assert_eq!(
        ids(
            &provider,
            json!({ "query": "compass", "scope": { "kind": "workspace", "paths": [] } })
        ),
        Vec::<String>::new()
    );
    assert_eq!(
        ids(
            &provider,
            json!({
                "query": "compass",
                "excludeSessionIds": ["x", "y", "nowhere"],
            })
        ),
        vec!["z"]
    );
    assert_eq!(
        ids(
            &provider,
            json!({ "query": "compass", "includeSessionIds": ["y"] })
        ),
        vec!["y"]
    );
    assert_eq!(
        ids(
            &provider,
            json!({ "query": "compass", "includeSessionIds": [] })
        ),
        Vec::<String>::new()
    );
    assert_eq!(
        ids(
            &provider,
            json!({ "query": "compass", "createdAt": { "from": 150, "to": 250 } })
        ),
        vec!["y"]
    );
    assert_eq!(
        ids(
            &provider,
            json!({ "query": "compass", "createdAt": { "from": 300, "to": 100 } })
        ),
        Vec::<String>::new()
    );
}

#[test]
fn applies_event_and_identity_filters() {
    let store = Arc::new(FakeStore::default());
    for (id, cwd, created_at) in [
        ("x", "/w/one", 100),
        ("y", "/w/two", 200),
        ("z", "/w/two", 300),
    ] {
        store.put(
            id,
            Some(cwd),
            created_at,
            vec![
                title(2, created_at, &format!("{id} compass")),
                reply(3, created_at + 5, "compass bearing", None),
            ],
        );
    }
    let provider = provider(&store, json!({}));
    assert_eq!(
        ids(
            &provider,
            json!({ "query": "bearing", "eventTime": { "from": 205, "to": 205 } })
        ),
        vec!["y"]
    );
    assert_eq!(
        ids(
            &provider,
            json!({ "query": "compass", "fields": ["title"], "eventSeq": { "from": 3 } })
        ),
        Vec::<String>::new()
    );
    assert_eq!(
        ids(&provider, json!({ "query": "compass", "origins": [] })),
        Vec::<String>::new()
    );
    assert_eq!(
        ids(
            &provider,
            json!({ "query": "compass", "parentSessions": [] })
        ),
        Vec::<String>::new()
    );
    assert_eq!(
        ids(
            &provider,
            json!({ "query": "compass", "fields": ["tool-result"] })
        ),
        Vec::<String>::new()
    );
}

#[test]
fn streams_ranked_batches_and_reports_more_matches() {
    let store = Arc::new(FakeStore::default());
    for index in 0..5 {
        store.put(
            &format!("s{index}"),
            None,
            1000,
            vec![reply(
                2,
                1002,
                &format!("beacon {}", "beacon ".repeat(index)),
                None,
            )],
        );
    }
    let provider = provider(&store, json!({ "candidate-window": 1 }));
    let request: SessionSearchStreamRequest =
        serde_json::from_value(json!({ "query": { "query": "beacon", "limit": 3 } }))
            .expect("request");
    let reply = provider.stream(&request).expect("stream");
    let kinds: Vec<&str> = reply
        .frames
        .iter()
        .map(|frame| match frame {
            SessionSearchStreamFrame::Matches { .. } => "matches",
            SessionSearchStreamFrame::Done { .. } => "done",
        })
        .collect();
    assert_eq!(kinds, vec!["matches", "done"]);
    assert!(matches!(
        reply.frames.last(),
        Some(SessionSearchStreamFrame::Done {
            has_more: true,
            complete: true,
            progress: None
        })
    ));
    let all = provider
        .search(
            &serde_json::from_value(json!({ "query": { "query": "beacon", "limit": 5 } }))
                .expect("req"),
        )
        .expect("search");
    assert_eq!(
        all.items
            .iter()
            .map(|hit| hit.session_id.as_str())
            .collect::<Vec<_>>(),
        vec!["s4", "s3", "s2", "s0", "s1"]
    );
    assert!(!all.has_more);
    let none = provider
        .stream(
            &serde_json::from_value(json!({ "query": { "query": "beacon", "origins": [] } }))
                .expect("req"),
        )
        .expect("stream");
    assert_eq!(
        none.frames,
        vec![SessionSearchStreamFrame::Done {
            has_more: false,
            complete: true,
            progress: None,
        }]
    );
}

#[test]
fn returns_each_event_in_every_fork_and_nothing_after_the_fork_point() {
    let store = Arc::new(FakeStore::default());
    store.put_with(
        "parent",
        Some("/w/p"),
        1000,
        None,
        None,
        0,
        vec![
            title(0, 1000, "Parent plan"),
            prompt(1, 1001, "ask"),
            reply(2, 1002, "shared lighthouse", None),
        ],
    );
    let provider = provider(&store, json!({}));
    assert_eq!(
        ids(&provider, json!({ "query": "lighthouse" })),
        vec!["parent"]
    );
    store.append("parent", vec![prompt(3, 1003, "later lighthouse")]);
    store.put_with(
        "child",
        Some("/w/p"),
        1000,
        Some("parent"),
        Some("rewind"),
        3,
        vec![
            title(0, 1000, "Parent plan"),
            prompt(1, 1001, "ask"),
            reply(2, 1002, "shared lighthouse", None),
            prompt(4, 1004, "child only lantern"),
        ],
    );
    let mut both = ids(&provider, json!({ "query": "lighthouse" }));
    both.sort();
    assert_eq!(both, vec!["child", "parent"]);
    let child = provider
        .search(
            &serde_json::from_value(
                json!({ "query": { "query": "lighthouse", "origins": ["rewind"] } }),
            )
            .expect("req"),
        )
        .expect("search");
    assert_eq!(child.items[0].session_id, "child");
    assert_eq!(child.items[0].title.as_deref(), Some("Parent plan"));
    assert_eq!(child.items[0].parent_session.as_deref(), Some("parent"));
    assert_eq!(child.items[0].r#match.seq, Some(2));
    assert_eq!(ids(&provider, json!({ "query": "later" })), vec!["parent"]);
    assert_eq!(ids(&provider, json!({ "query": "lantern" })), vec!["child"]);
    assert_eq!(
        ids(&provider, json!({ "query": "plan", "origins": [null] })),
        vec!["parent"]
    );
    assert_eq!(
        ids(
            &provider,
            json!({ "query": "plan", "parentSessions": ["parent"] })
        ),
        vec!["child"]
    );
    assert_eq!(
        ids(
            &provider,
            json!({ "query": "plan", "parentSessions": [null] })
        ),
        vec!["parent"]
    );
}

#[test]
fn searches_within_one_session_and_reports_not_found() {
    let store = Arc::new(FakeStore::default());
    store.put(
        "a",
        Some("/w/a"),
        1000,
        vec![
            reply(2, 1002, "x", None),
            reply(3, 1003, "contextual", None),
        ],
    );
    let provider = provider(&store, json!({}));
    let within = provider
        .search_session(
            &serde_json::from_value(json!({
                "query": { "sessionId": "a", "query": "x" }
            }))
            .expect("req"),
        )
        .expect("within");
    assert_eq!(within.session_id, "a");
    assert_eq!(within.cwd.as_deref(), Some("/w/a"));
    assert_eq!(
        within.items.iter().map(|item| item.seq).collect::<Vec<_>>(),
        vec![Some(2), Some(3)]
    );
    let missing = provider
        .search_session(
            &serde_json::from_value(json!({
                "query": { "sessionId": "absent", "query": "x" }
            }))
            .expect("req"),
        )
        .expect_err("not found");
    assert_eq!(
        missing.code,
        fr_wire::session_search::SessionSearchErrorCode::SessionNotFound
    );
}

#[test]
fn indexes_live_events_and_reindexes_changed_sessions_incrementally() {
    let store = Arc::new(FakeStore::default());
    store.put("live", None, 1000, vec![prompt(0, 1000, "first words")]);
    let provider = provider(&store, json!({}));
    assert_eq!(ids(&provider, json!({ "query": "first" })), vec!["live"]);
    provider.on_event(
        "live",
        IndexedEvent {
            seq: 1,
            event_type: "assistant/message".to_owned(),
            time: 1001,
            data: json!({
                "turn": 1,
                "step": 0,
                "message": {
                    "role": "assistant",
                    "id": "m-1",
                    "content": [{ "type": "text", "text": "freshly appended" }],
                    "source": { "kind": "model", "provider": "p", "model": "m" },
                },
            }),
        },
    );
    assert_eq!(ids(&provider, json!({ "query": "freshly" })), vec!["live"]);
    store.put("cold", None, 1000, vec![prompt(0, 1000, "initial words")]);
    assert_eq!(ids(&provider, json!({ "query": "initial" })), vec!["cold"]);
    store.append("cold", vec![prompt(1, 1001, "durable followup")]);
    assert_eq!(ids(&provider, json!({ "query": "durable" })), vec!["cold"]);
}

#[test]
fn rejects_invalid_queries_and_limits() {
    let store = Arc::new(FakeStore::default());
    let provider = provider(&store, json!({}));
    let blank = provider
        .search(&serde_json::from_value(json!({ "query": { "query": "  " } })).expect("req"))
        .expect_err("blank");
    assert_eq!(
        blank.code,
        fr_wire::session_search::SessionSearchErrorCode::InvalidQuery
    );
    let limit = provider
        .search(
            &serde_json::from_value(json!({ "query": { "query": "x", "limit": 0 } })).expect("req"),
        )
        .expect_err("limit");
    assert_eq!(
        limit.code,
        fr_wire::session_search::SessionSearchErrorCode::InvalidLimit
    );
    let scope: SessionSearchScope =
        serde_json::from_value(json!({ "kind": "global" })).expect("scope");
    assert_eq!(scope, SessionSearchScope::Global);
}

#[test]
fn a_live_event_waits_for_the_missing_stored_prefix() {
    let store = Arc::new(FakeStore::default());
    // The session exists with no stored events yet; a live event with seq 1
    // arrives before the stored log has event 0.
    store.put("gap", None, 1000, vec![]);
    let provider = provider(&store, json!({}));
    provider.on_event(
        "gap",
        IndexedEvent {
            seq: 1,
            event_type: "assistant/message".to_owned(),
            time: 1001,
            data: json!({
                "turn": 1,
                "step": 0,
                "message": {
                    "role": "assistant",
                    "id": "m-1",
                    "content": [{ "type": "text", "text": "freshly appended" }],
                    "source": { "kind": "model", "provider": "p", "model": "m" },
                },
            }),
        },
    );
    // The gap keeps the live event out of the index instead of claiming a
    // contiguous prefix.
    assert_eq!(
        ids(&provider, json!({ "query": "freshly" })),
        Vec::<String>::new()
    );
    // Once persistence holds the missing prefix, the session indexes whole.
    store.append(
        "gap",
        vec![
            prompt(0, 1000, "first words"),
            reply(1, 1001, "freshly appended", None),
        ],
    );
    assert_eq!(ids(&provider, json!({ "query": "freshly" })), vec!["gap"]);
    assert_eq!(ids(&provider, json!({ "query": "first" })), vec!["gap"]);
}

#[test]
fn warmup_indexes_in_the_background_after_its_delay() {
    let store = Arc::new(FakeStore::default());
    store.put(
        "warm",
        Some("/work"),
        1000,
        vec![prompt(0, 1000, "warmup needle")],
    );
    let path = temp_index("warmup");
    let resolved = ResolvedConfig::from_value(&json!({
        "index-path": path,
        "build-sessions": 100,
        "build-slice-ms": 60_000,
        "refresh-interval-ms": 0,
        "active-search-refresh-ms": 0,
        "warmup": true,
        "warmup-delay-ms": 1,
        "background-pause-ms": 1,
        "max-warmup-pause-ms": 5,
        "warmup-cooldown-multiplier": 1.0,
    }))
    .expect("config");
    let provider = Arc::new(SearchProvider::new(
        resolved.clone(),
        Arc::clone(&store) as Arc<dyn PersistenceWire>,
    ));
    let mut worker = WarmupWorker::spawn(Arc::clone(&provider), &resolved).expect("worker");
    let deadline = Instant::now() + Duration::from_secs(5);
    let mut indexed = false;
    while Instant::now() < deadline {
        if let Ok(conn) = rusqlite::Connection::open(&path)
            && let Ok(count) = conn.query_row("SELECT COUNT(*) FROM sessions", [], |row| {
                row.get::<_, i64>(0)
            })
            && count > 0
        {
            indexed = true;
            break;
        }
        thread::park_timeout(Duration::from_millis(10));
    }
    assert!(
        indexed,
        "the warmup worker indexed the session without a query"
    );
    assert!(
        store.lists.load(Ordering::Relaxed) > 0,
        "warmup listed the store"
    );
    worker.shutdown();
    provider.close();
}

#[test]
fn warmup_disabled_spawns_no_worker_and_shutdown_interrupts_the_delay() {
    let store = Arc::new(FakeStore::default());
    let disabled = ResolvedConfig::from_value(&json!({
        "index-path": ":memory:",
        "warmup": false,
    }))
    .expect("config");
    let provider = Arc::new(SearchProvider::new(
        disabled.clone(),
        Arc::clone(&store) as Arc<dyn PersistenceWire>,
    ));
    assert!(
        WarmupWorker::spawn(Arc::clone(&provider), &disabled).is_none(),
        "warmup false spawns no worker"
    );
    provider.close();

    let delayed = ResolvedConfig::from_value(&json!({
        "index-path": ":memory:",
        "warmup": true,
        "warmup-delay-ms": 60_000,
    }))
    .expect("config");
    let provider = Arc::new(SearchProvider::new(
        delayed.clone(),
        Arc::clone(&store) as Arc<dyn PersistenceWire>,
    ));
    let mut worker = WarmupWorker::spawn(Arc::clone(&provider), &delayed).expect("worker");
    let started = Instant::now();
    worker.shutdown();
    assert!(
        started.elapsed() < Duration::from_secs(1),
        "shutdown interrupts the warmup delay instead of waiting it out"
    );
    assert_eq!(
        store.lists.load(Ordering::Relaxed),
        0,
        "the stopped worker never ran a slice"
    );
    provider.close();
}
