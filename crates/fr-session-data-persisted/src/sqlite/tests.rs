//! SQLite backend tests: schema, round trip, derived tables, legacy import,
//! fork sharing, cold archive/restore, recovery, locking, export/import,
//! concurrency, and compaction.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use fr_session::EventVocabulary;
use fr_session_data::{
    SessionDataCreateOptions, SessionDataService, SessionForkOptions, build_fork_creation_from_log,
};
use fr_wire::call_config::TokenUsage;
use fr_wire::content::{ContentBlock, KnownContentBlock, RawObject};
use fr_wire::event::{
    AppendOp, AssistantMessageData, SessionEvent, SessionEventData, SessionHeader, StepBoundsData,
    SurfaceOp, ToolCallData, ToolResultData, TurnEndData, TurnEndReason, TurnEndReasonKind,
    TurnStartData,
};
use fr_wire::ids::{MessageId, SessionId, SessionSeq, ToolCallId};
use fr_wire::message::{KnownMessage, KnownMessageSource, Message, MessageSource};
use serde_json::json;

use crate::backend::{BackendConfig, BackendKind, RecoveryMode, SqliteSettings};
use crate::provider::PersistedSessionDataService;

struct TempRoot(PathBuf);

impl TempRoot {
    fn new(tag: &str) -> Self {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |duration| duration.as_nanos());
        let dir = std::env::temp_dir().join(format!(
            "fr-sqlite-backend-{tag}-{nanos}-{}",
            std::process::id()
        ));
        std::fs::create_dir_all(&dir).expect("temp root");
        Self(dir)
    }

    fn path(&self) -> &Path {
        &self.0
    }
}

impl Drop for TempRoot {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn sqlite_config() -> BackendConfig {
    BackendConfig {
        backend: BackendKind::Sqlite,
        ..BackendConfig::default()
    }
}

fn sqlite_config_with(settings: SqliteSettings) -> BackendConfig {
    BackendConfig {
        backend: BackendKind::Sqlite,
        sqlite: settings,
        ..BackendConfig::default()
    }
}

fn provider(root: &Path, config: &BackendConfig) -> Arc<PersistedSessionDataService> {
    let clock: Arc<dyn Fn() -> i64 + Send + Sync> = Arc::new(|| 1_000);
    let warn: Arc<dyn Fn(String) + Send + Sync> = Arc::new(|_| {});
    PersistedSessionDataService::new_with_config(root, EventVocabulary::core(), clock, warn, config)
        .expect("provider")
}

fn header(id: &str) -> SessionHeader {
    SessionHeader {
        version: 4,
        id: SessionId::new(id),
        created_at: 1_000,
        cwd: Some("/workspace".to_owned()),
        parent_session: None,
        is_seeded: false,
        origin: None,
        delegation_depth: None,
        agent_preset: None,
    }
}

fn turn_start(seq: u64, turn: u64) -> SessionEvent {
    SessionEvent {
        seq: SessionSeq::new(seq).expect("seq"),
        time: 1_000 + i64::try_from(seq).expect("seq fits i64"),
        data: SessionEventData::TurnStart(TurnStartData {
            turn,
            extra: RawObject::new(),
        }),
        ignorable: None,
        surface_op: None,
        source_event_seqs: None,
    }
}

fn turn_end(seq: u64, turn: u64) -> SessionEvent {
    SessionEvent {
        seq: SessionSeq::new(seq).expect("seq"),
        time: 1_000 + i64::try_from(seq).expect("seq fits i64"),
        data: SessionEventData::TurnEnd(TurnEndData {
            turn,
            reason: TurnEndReason::Known(TurnEndReasonKind::Completed),
            extra: RawObject::new(),
        }),
        ignorable: None,
        surface_op: None,
        source_event_seqs: None,
    }
}

fn closed_turn() -> Vec<SessionEvent> {
    vec![turn_start(0, 1), turn_end(1, 1)]
}

fn assistant_event(seq: u64, turn: u64, step: u64, call_id: &str) -> SessionEvent {
    SessionEvent {
        seq: SessionSeq::new(seq).expect("seq"),
        time: 1_000 + i64::try_from(seq).expect("seq fits i64"),
        data: SessionEventData::AssistantMessage(AssistantMessageData {
            turn,
            step,
            message: Message::Known(Box::new(KnownMessage::Assistant {
                id: MessageId::new(format!("a-{seq}")),
                content: vec![ContentBlock::Known(KnownContentBlock::ToolCall {
                    id: ToolCallId::new(call_id),
                    name: "bash".to_owned(),
                    arguments: "{}".to_owned(),
                })],
                source: MessageSource::Known(KnownMessageSource::Model {
                    provider: "deepseek-official".to_owned(),
                    model: "deepseek-chat".to_owned(),
                    replay_state: None,
                    extra: RawObject::new(),
                }),
                extra: RawObject::new(),
            })),
            stream: Vec::new(),
            usage: Some(TokenUsage {
                input_tokens: 10,
                output_tokens: 5,
                cache_read_tokens: Some(2),
                ..TokenUsage::default()
            }),
            interrupted: None,
            extra: RawObject::new(),
        }),
        ignorable: None,
        surface_op: Some(SurfaceOp::Append(AppendOp)),
        source_event_seqs: None,
    }
}

fn tool_call_event(seq: u64, turn: u64, step: u64, call_id: &str) -> SessionEvent {
    SessionEvent {
        seq: SessionSeq::new(seq).expect("seq"),
        time: 1_000 + i64::try_from(seq).expect("seq fits i64"),
        data: SessionEventData::ToolCall(ToolCallData {
            turn,
            step,
            call_id: ToolCallId::new(call_id),
            name: "bash".to_owned(),
            arguments: "{}".to_owned(),
            extra: RawObject::new(),
        }),
        ignorable: None,
        surface_op: None,
        source_event_seqs: None,
    }
}

fn tool_result_event(seq: u64, turn: u64, step: u64, call_id: &str, call_seq: u64) -> SessionEvent {
    SessionEvent {
        seq: SessionSeq::new(seq).expect("seq"),
        time: 1_000 + i64::try_from(seq).expect("seq fits i64"),
        data: SessionEventData::ToolResult(ToolResultData {
            turn,
            step,
            message: Message::Known(Box::new(KnownMessage::Tool {
                id: MessageId::new(format!("r-{seq}")),
                content: vec![ContentBlock::Known(KnownContentBlock::Text {
                    text: "ok".to_owned(),
                })],
                source: MessageSource::Known(KnownMessageSource::Tool {
                    call_id: ToolCallId::new(call_id),
                    extra: RawObject::new(),
                }),
                tool_call_id: ToolCallId::new(call_id),
                is_error: None,
                extra: RawObject::new(),
            })),
            error: None,
            meta: None,
            extra: RawObject::new(),
        }),
        ignorable: None,
        surface_op: Some(SurfaceOp::Append(AppendOp)),
        source_event_seqs: Some(vec![SessionSeq::new(call_seq).expect("seq")]),
    }
}

fn step_event(seq: u64, turn: u64, step: u64, end: bool) -> SessionEvent {
    let data = if end {
        SessionEventData::StepEnd(StepBoundsData {
            turn,
            step,
            extra: RawObject::new(),
        })
    } else {
        SessionEventData::StepStart(StepBoundsData {
            turn,
            step,
            extra: RawObject::new(),
        })
    };
    SessionEvent {
        seq: SessionSeq::new(seq).expect("seq"),
        time: 1_000 + i64::try_from(seq).expect("seq fits i64"),
        data,
        ignorable: None,
        surface_op: None,
        source_event_seqs: None,
    }
}

fn tool_lifecycle() -> Vec<SessionEvent> {
    vec![
        turn_start(0, 1),
        step_event(1, 1, 1, false),
        assistant_event(2, 1, 1, "c-1"),
        tool_call_event(3, 1, 1, "c-1"),
        tool_result_event(4, 1, 1, "c-1", 3),
        step_event(5, 1, 1, true),
        turn_end(6, 1),
    ]
}

fn db_path(root: &Path) -> PathBuf {
    root.join(".segments").join("sessions.sqlite")
}

fn query_i64(db: &rusqlite::Connection, sql: &str) -> i64 {
    db.query_row(sql, [], |row| row.get(0)).expect("query")
}

fn query_strings(db: &rusqlite::Connection, sql: &str) -> Vec<String> {
    let mut statement = db.prepare(sql).expect("prepare");
    let rows = statement
        .query_map([], |row| row.get::<_, String>(0))
        .expect("query");
    rows.map(|row| row.expect("row")).collect()
}

#[test]
fn sqlite_backend_creates_schema_and_round_trips_events() {
    let root = TempRoot::new("round-trip");
    let service = provider(root.path(), &sqlite_config());
    let mut data = service
        .create(
            header("s1"),
            SessionDataCreateOptions {
                seed: closed_turn(),
                inherited_event_count: 0,
                parent_source: None,
            },
        )
        .expect("create");
    data.append(&[turn_start(2, 2), turn_end(3, 2)])
        .expect("append");
    data.flush().expect("flush");
    data.close().expect("close");

    let read = service.open_read(&SessionId::new("s1")).expect("open read");
    assert_eq!(read.events().len(), 4);
    assert_eq!(read.header().id.as_str(), "s1");
    assert_eq!(read.inherited_event_count(), 0);

    let db = rusqlite::Connection::open(db_path(root.path())).expect("db");
    assert_eq!(query_i64(&db, "PRAGMA application_id"), 0x4453_5043);
    assert_eq!(query_i64(&db, "PRAGMA user_version"), 3);
    let tables = query_strings(
        &db,
        "SELECT name FROM sqlite_schema WHERE type = 'table' ORDER BY name",
    );
    for expected in [
        "cold_segments",
        "derivations",
        "events",
        "segment_paths",
        "segments",
        "sessions",
    ] {
        assert!(
            tables.iter().any(|name| name == expected),
            "table {expected}"
        );
    }
    let views = query_strings(
        &db,
        "SELECT name FROM sqlite_schema WHERE type = 'view' ORDER BY name",
    );
    for expected in [
        "session_compactions",
        "session_events",
        "session_llm_calls",
        "session_summary",
        "session_tool_calls",
        "session_tool_results",
        "session_tools",
    ] {
        assert!(views.iter().any(|name| name == expected), "view {expected}");
    }
    assert_eq!(
        query_i64(
            &db,
            "SELECT count(*) FROM session_events WHERE session_id = 's1'"
        ),
        4
    );
    assert_eq!(
        query_i64(
            &db,
            "SELECT event_count FROM session_summary WHERE session_id = 's1'"
        ),
        4
    );
}

#[test]
fn sqlite_backend_derives_llm_tool_and_compaction_tables() {
    let root = TempRoot::new("derived");
    let service = provider(root.path(), &sqlite_config());
    let mut data = service
        .create(
            header("s1"),
            SessionDataCreateOptions {
                seed: tool_lifecycle(),
                inherited_event_count: 0,
                parent_source: None,
            },
        )
        .expect("create");
    data.flush().expect("flush");
    data.close().expect("close");

    let db = rusqlite::Connection::open(db_path(root.path())).expect("db");
    assert_eq!(
        query_i64(&db, "SELECT count(*) FROM derivations WHERE cursor IS NULL"),
        4
    );
    let (provider, model, turn, step, input, output, cache_read): (
        String,
        String,
        i64,
        i64,
        i64,
        i64,
        Option<i64>,
    ) = db
        .query_row(
            "SELECT provider, model, turn, step, input_tokens, output_tokens, cache_read_tokens \
             FROM session_llm_calls WHERE session_id = 's1'",
            [],
            |row| {
                Ok((
                    row.get(0)?,
                    row.get(1)?,
                    row.get(2)?,
                    row.get(3)?,
                    row.get(4)?,
                    row.get(5)?,
                    row.get(6)?,
                ))
            },
        )
        .expect("llm call");
    assert_eq!(provider, "deepseek-official");
    assert_eq!(model, "deepseek-chat");
    assert_eq!(
        (turn, step, input, output, cache_read),
        (1, 1, 10, 5, Some(2))
    );
    let (tool, result_seq, is_error, duration): (String, i64, i64, i64) = db
        .query_row(
            "SELECT tool, result_seq, is_error, duration_ms FROM session_tools WHERE session_id = 's1'",
            [],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?)),
        )
        .expect("session tool");
    assert_eq!(tool, "bash");
    assert_eq!(result_seq, 4);
    assert_eq!(is_error, 0);
    assert_eq!(duration, 1);
    assert_eq!(
        query_i64(
            &db,
            "SELECT count(*) FROM session_tool_calls WHERE session_id = 's1'"
        ),
        1
    );
    assert_eq!(
        query_i64(
            &db,
            "SELECT count(*) FROM session_tool_results WHERE session_id = 's1'"
        ),
        1
    );
}

#[test]
fn sqlite_backend_imports_legacy_jsonl_on_first_open_and_keeps_source() {
    let root = TempRoot::new("legacy-import");
    let zstd = provider(root.path(), &BackendConfig::default());
    let mut data = zstd
        .create(
            header("legacy"),
            SessionDataCreateOptions {
                seed: closed_turn(),
                inherited_event_count: 0,
                parent_source: None,
            },
        )
        .expect("create");
    data.flush().expect("flush");
    data.close().expect("close");
    zstd.close_all().expect("close all");
    let legacy_files: Vec<PathBuf> = walk(root.path())
        .into_iter()
        .filter(|path| path.extension().is_some_and(|ext| ext == "zstd"))
        .collect();
    assert!(!legacy_files.is_empty(), "legacy JSONL artifact exists");

    let sqlite = provider(root.path(), &sqlite_config());
    let read = sqlite
        .open_read(&SessionId::new("legacy"))
        .expect("imported read");
    assert_eq!(read.events().len(), 2);
    assert!(db_path(root.path()).exists());
    for file in &legacy_files {
        assert!(file.exists(), "legacy source retained: {}", file.display());
    }
    let listed = sqlite.list().expect("list");
    assert_eq!(listed.len(), 1);
    assert_eq!(listed[0].header.id.as_str(), "legacy");
    let stat = sqlite
        .stat(&SessionId::new("legacy"))
        .expect("stat")
        .expect("stored");
    assert_eq!(stat.header.id.as_str(), "legacy");
}

#[test]
fn sqlite_backend_fork_shares_parent_segment_and_reads_full_history() {
    let root = TempRoot::new("fork");
    let service = provider(root.path(), &sqlite_config());
    let mut parent = service
        .create(
            header("parent"),
            SessionDataCreateOptions {
                seed: closed_turn(),
                inherited_event_count: 0,
                parent_source: None,
            },
        )
        .expect("create parent");
    parent
        .append(&[turn_start(2, 2), turn_end(3, 2)])
        .expect("append parent");
    parent.flush().expect("flush parent");
    parent.close().expect("close parent");
    let parent_events = service
        .open_read(&SessionId::new("parent"))
        .expect("read parent")
        .events()
        .to_vec();
    let creation = build_fork_creation_from_log(
        &header("parent"),
        &parent_events,
        None,
        SessionId::new("child"),
        SessionForkOptions {
            at: 1,
            meta: None,
            created_at: 2_000,
        },
    )
    .expect("fork creation");
    let mut child = service
        .create(creation.header, creation.options)
        .expect("create child");
    child.flush().expect("flush child");
    child.close().expect("close child");

    let child_read = service
        .open_read(&SessionId::new("child"))
        .expect("read child");
    assert_eq!(child_read.inherited_event_count(), 2);
    assert_eq!(child_read.events()[0], parent_events[0]);
    assert_eq!(child_read.events()[1], parent_events[1]);
    assert!(child_read.events().len() >= 2);

    let db = rusqlite::Connection::open(db_path(root.path())).expect("db");
    assert_eq!(
        query_i64(
            &db,
            "SELECT count(*) FROM segments WHERE parent_id IS NOT NULL"
        ),
        1
    );
    assert_eq!(
        query_i64(
            &db,
            "SELECT inherited_count FROM session_summary WHERE session_id = 'child'"
        ),
        2
    );
    assert_eq!(
        query_i64(
            &db,
            "SELECT count(*) FROM session_events WHERE session_id = 'child'"
        ),
        i64::try_from(child_read.events().len()).expect("len")
    );
    assert!(!service.capabilities().delete);
    let refusal = service
        .reserve_deletion(&SessionId::new("child"))
        .expect_err("no deletion");
    assert!(refusal.to_string().contains("does not support deletion"));
}

#[test]
fn sqlite_backend_cold_archive_evicts_and_restores_payloads() {
    let root = TempRoot::new("cold");
    let config = sqlite_config_with(SqliteSettings {
        cold_after_days: 1,
        ..SqliteSettings::default()
    });
    let service = provider(root.path(), &config);
    let mut data = service
        .create(
            header("cold"),
            SessionDataCreateOptions {
                seed: closed_turn(),
                inherited_event_count: 0,
                parent_source: None,
            },
        )
        .expect("create");
    data.flush().expect("flush");
    data.close().expect("close");
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |elapsed| {
            i64::try_from(elapsed.as_millis()).unwrap_or(i64::MAX)
        });
    service
        .backend()
        .run_archive_pass(now + 2 * 86_400_000)
        .expect("archive pass");
    let db = rusqlite::Connection::open(db_path(root.path())).expect("db");
    assert_eq!(query_i64(&db, "SELECT count(*) FROM cold_segments"), 1);
    assert_eq!(
        query_i64(&db, "SELECT count(*) FROM events WHERE codec = 254"),
        2
    );
    let archive_dir = root.path().join(".segments").join("sessions.sqlite.cold");
    let archives: Vec<PathBuf> = std::fs::read_dir(&archive_dir)
        .expect("archive dir")
        .filter_map(Result::ok)
        .map(|entry| entry.path())
        .collect();
    assert_eq!(archives.len(), 1);

    let read = service
        .open_read(&SessionId::new("cold"))
        .expect("restore read");
    assert_eq!(read.events().len(), 2);
    assert_eq!(query_i64(&db, "SELECT count(*) FROM cold_segments"), 0);
    assert_eq!(
        query_i64(&db, "SELECT count(*) FROM events WHERE codec = 254"),
        0
    );
    assert!(!archives[0].exists(), "archive removed after restore");
}

#[test]
fn sqlite_backend_recovery_replace_moves_damaged_database_aside() {
    let root = TempRoot::new("recovery-replace");
    let service = provider(root.path(), &sqlite_config());
    let mut data = service
        .create(
            header("s1"),
            SessionDataCreateOptions {
                seed: closed_turn(),
                inherited_event_count: 0,
                parent_source: None,
            },
        )
        .expect("create");
    data.flush().expect("flush");
    data.close().expect("close");
    service.close_all().expect("close all");
    let path = db_path(root.path());
    std::fs::write(&path, b"not a sqlite database").expect("corrupt");
    let _ = std::fs::remove_file(format!("{}-wal", path.display()));
    let _ = std::fs::remove_file(format!("{}-shm", path.display()));

    let replaced = provider(root.path(), &sqlite_config());
    let error = replaced
        .open_read(&SessionId::new("s1"))
        .expect_err("damaged database replaced");
    assert!(error.to_string().contains("not found"), "got: {error}");
    let aside: Vec<PathBuf> = std::fs::read_dir(root.path().join(".segments"))
        .expect("segments dir")
        .filter_map(Result::ok)
        .map(|entry| entry.path())
        .filter(|path| {
            path.file_name()
                .and_then(|name| name.to_str())
                .is_some_and(|name| name.contains(".unreadable-"))
        })
        .collect();
    assert!(!aside.is_empty(), "damaged database moved aside");
    assert!(path.exists(), "a new database replaces it");
}

#[test]
fn sqlite_backend_recovery_report_refuses_damaged_database() {
    let root = TempRoot::new("recovery-report");
    let service = provider(root.path(), &sqlite_config());
    let mut data = service
        .create(
            header("s1"),
            SessionDataCreateOptions {
                seed: closed_turn(),
                inherited_event_count: 0,
                parent_source: None,
            },
        )
        .expect("create");
    data.flush().expect("flush");
    data.close().expect("close");
    service.close_all().expect("close all");
    let path = db_path(root.path());
    std::fs::write(&path, b"not a sqlite database").expect("corrupt");
    let _ = std::fs::remove_file(format!("{}-wal", path.display()));
    let _ = std::fs::remove_file(format!("{}-shm", path.display()));

    let config = sqlite_config_with(SqliteSettings {
        recovery: RecoveryMode::Report,
        ..SqliteSettings::default()
    });
    let reported = provider(root.path(), &config);
    let error = reported
        .open_read(&SessionId::new("s1"))
        .expect_err("report refuses");
    assert!(
        error.to_string().to_lowercase().contains("corrupt")
            || error.to_string().to_lowercase().contains("database"),
        "got: {error}"
    );
    assert_eq!(
        std::fs::read(&path).expect("file kept"),
        b"not a sqlite database"
    );
}

#[test]
fn sqlite_backend_locked_database_reports_locked_and_does_not_replace() {
    let root = TempRoot::new("locked");
    let service = provider(root.path(), &sqlite_config());
    let mut data = service
        .create(
            header("s1"),
            SessionDataCreateOptions {
                seed: closed_turn(),
                inherited_event_count: 0,
                parent_source: None,
            },
        )
        .expect("create");
    data.flush().expect("flush");
    data.close().expect("close");
    service.close_all().expect("close all");

    let holder = rusqlite::Connection::open(db_path(root.path())).expect("holder");
    holder.execute_batch("BEGIN IMMEDIATE").expect("lock");
    let config = sqlite_config_with(SqliteSettings {
        busy_timeout_ms: 50,
        ..SqliteSettings::default()
    });
    let blocked = provider(root.path(), &config);
    let error = blocked
        .open_read(&SessionId::new("s1"))
        .expect_err("locked");
    let text = error.to_string().to_lowercase();
    assert!(
        text.contains("locked") || text.contains("busy"),
        "got: {error}"
    );
    assert!(db_path(root.path()).exists());
    let aside: Vec<PathBuf> = std::fs::read_dir(root.path().join(".segments"))
        .expect("segments dir")
        .filter_map(Result::ok)
        .map(|entry| entry.path())
        .filter(|path| {
            path.file_name()
                .and_then(|name| name.to_str())
                .is_some_and(|name| name.contains(".unreadable-"))
        })
        .collect();
    assert!(aside.is_empty(), "a lock is never damage");
    holder.execute_batch("ROLLBACK").expect("unlock");
    let read = blocked
        .open_read(&SessionId::new("s1"))
        .expect("open after unlock");
    assert_eq!(read.events().len(), 2);
}

#[test]
fn sqlite_backend_refuses_foreign_or_newer_schema() {
    let root = TempRoot::new("schema-refusal");
    let path = db_path(root.path());
    std::fs::create_dir_all(path.parent().expect("parent")).expect("dir");
    {
        let db = rusqlite::Connection::open(&path).expect("db");
        db.execute_batch(
            "CREATE TABLE unrelated (id INTEGER PRIMARY KEY); \
             PRAGMA application_id = 123; PRAGMA user_version = 1;",
        )
        .expect("foreign schema");
    }
    let service = provider(root.path(), &sqlite_config());
    let error = service
        .open_read(&SessionId::new("s1"))
        .expect_err("foreign schema");
    assert!(
        error.to_string().contains("another application"),
        "got: {error}"
    );

    let newer_root = TempRoot::new("schema-newer");
    let newer = provider(newer_root.path(), &sqlite_config());
    let mut data = newer
        .create(
            header("s1"),
            SessionDataCreateOptions {
                seed: closed_turn(),
                inherited_event_count: 0,
                parent_source: None,
            },
        )
        .expect("create");
    data.flush().expect("flush");
    data.close().expect("close");
    newer.close_all().expect("close all");
    {
        let db = rusqlite::Connection::open(db_path(newer_root.path())).expect("db");
        db.execute_batch("PRAGMA user_version = 4").expect("newer");
    }
    let reopened = provider(newer_root.path(), &sqlite_config());
    let error = reopened
        .open_read(&SessionId::new("s1"))
        .expect_err("newer schema");
    assert!(
        error.to_string().contains("newer than version 3"),
        "got: {error}"
    );
}

#[test]
fn sqlite_backend_export_and_import_round_trip() {
    let root = TempRoot::new("export");
    let service = provider(root.path(), &sqlite_config());
    let mut data = service
        .create(
            header("s1"),
            SessionDataCreateOptions {
                seed: closed_turn(),
                inherited_event_count: 0,
                parent_source: None,
            },
        )
        .expect("create");
    data.append(&[turn_start(2, 2), turn_end(3, 2)])
        .expect("append");
    data.flush().expect("flush");
    data.close().expect("close");
    let exported = service
        .export_text(&SessionId::new("s1"))
        .expect("export")
        .expect("present");

    let fresh = TempRoot::new("import");
    let imported = provider(fresh.path(), &sqlite_config());
    let id = imported.import_jsonl(&exported).expect("import");
    assert_eq!(id.as_str(), "s1");
    let re_exported = imported
        .export_text(&id)
        .expect("re-export")
        .expect("present");
    assert_eq!(re_exported, exported);
    let read = imported.open_read(&id).expect("read imported");
    assert_eq!(read.events().len(), 4);
}

#[test]
fn sqlite_backend_multi_connection_writers_serialize() {
    let root = TempRoot::new("concurrent");
    let first = provider(root.path(), &sqlite_config());
    let second = provider(root.path(), &sqlite_config());
    let first_thread = {
        let first = Arc::clone(&first);
        std::thread::spawn(move || {
            let mut data = first
                .create(
                    header("a"),
                    SessionDataCreateOptions {
                        seed: closed_turn(),
                        inherited_event_count: 0,
                        parent_source: None,
                    },
                )
                .expect("create a");
            data.flush().expect("flush a");
            data.close().expect("close a");
        })
    };
    let second_thread = {
        let second = Arc::clone(&second);
        std::thread::spawn(move || {
            let mut data = second
                .create(
                    header("b"),
                    SessionDataCreateOptions {
                        seed: closed_turn(),
                        inherited_event_count: 0,
                        parent_source: None,
                    },
                )
                .expect("create b");
            data.flush().expect("flush b");
            data.close().expect("close b");
        })
    };
    first_thread.join().expect("first thread");
    second_thread.join().expect("second thread");
    let listed = first.list().expect("list");
    let ids: Vec<&str> = listed
        .iter()
        .map(|entry| entry.header.id.as_str())
        .collect();
    assert!(ids.contains(&"a"), "ids: {ids:?}");
    assert!(ids.contains(&"b"), "ids: {ids:?}");
}

#[test]
fn sqlite_backend_compaction_keeps_store_readable() {
    let root = TempRoot::new("compact");
    let service = provider(root.path(), &sqlite_config());
    let mut data = service
        .create(
            header("s1"),
            SessionDataCreateOptions {
                seed: closed_turn(),
                inherited_event_count: 0,
                parent_source: None,
            },
        )
        .expect("create");
    data.flush().expect("flush");
    data.close().expect("close");
    service.backend().compact_storage().expect("compact");
    let read = service
        .open_read(&SessionId::new("s1"))
        .expect("read after compact");
    assert_eq!(read.events().len(), 2);
}

#[test]
fn sqlite_backend_large_session_round_trip_stays_within_budget() {
    let root = TempRoot::new("large");
    let service = provider(root.path(), &sqlite_config());
    let mut seed = Vec::new();
    for turn in 1..=1_000_u64 {
        let base = (turn - 1) * 2;
        seed.push(turn_start(base, turn));
        seed.push(turn_end(base + 1, turn));
    }
    let started = std::time::Instant::now();
    let mut data = service
        .create(
            header("large"),
            SessionDataCreateOptions {
                seed,
                inherited_event_count: 0,
                parent_source: None,
            },
        )
        .expect("create");
    data.flush().expect("flush");
    data.close().expect("close");
    let read = service.open_read(&SessionId::new("large")).expect("read");
    assert_eq!(read.events().len(), 2_000);
    let elapsed = started.elapsed();
    assert!(
        elapsed < std::time::Duration::from_secs(60),
        "large session round trip took {elapsed:?}"
    );
}

fn walk(root: &Path) -> Vec<PathBuf> {
    let mut files = Vec::new();
    let mut stack = vec![root.to_path_buf()];
    while let Some(dir) = stack.pop() {
        let Ok(entries) = std::fs::read_dir(&dir) else {
            continue;
        };
        for entry in entries.filter_map(Result::ok) {
            let path = entry.path();
            if path.is_dir() {
                stack.push(path);
            } else {
                files.push(path);
            }
        }
    }
    files
}

#[test]
fn sqlite_backend_closed_unmaterialized_create_leaves_no_pending_session() {
    let root = TempRoot::new("discard-pending");
    let service = provider(root.path(), &sqlite_config());
    let mut data = service
        .create(
            header("pending"),
            SessionDataCreateOptions {
                seed: Vec::new(),
                inherited_event_count: 0,
                parent_source: None,
            },
        )
        .expect("create");
    data.close().expect("close without flush");
    assert!(
        service
            .stat(&SessionId::new("pending"))
            .expect("stat")
            .is_none(),
        "the unmaterialized create is discarded"
    );
    let mut again = service
        .create(
            header("pending"),
            SessionDataCreateOptions {
                seed: closed_turn(),
                inherited_event_count: 0,
                parent_source: None,
            },
        )
        .expect("recreate");
    again.flush().expect("flush");
    again.close().expect("close");
    assert_eq!(
        service
            .open_read(&SessionId::new("pending"))
            .expect("read")
            .events()
            .len(),
        2
    );
}

#[test]
fn sqlite_backend_closing_a_pending_read_handle_keeps_the_pending_create() {
    let root = TempRoot::new("pending-read");
    let service = provider(root.path(), &sqlite_config());
    let mut data = service
        .create(
            header("pending"),
            SessionDataCreateOptions {
                seed: Vec::new(),
                inherited_event_count: 0,
                parent_source: None,
            },
        )
        .expect("create");
    let read = service
        .open_read(&SessionId::new("pending"))
        .expect("read pending");
    assert_eq!(read.events(), []);
    drop(read);
    assert!(
        service
            .stat(&SessionId::new("pending"))
            .expect("stat")
            .is_some(),
        "the pending create survives a read handle close"
    );
    service
        .flush_session(&SessionId::new("pending"))
        .expect("flush");
    data.close().expect("close");
    assert!(
        service
            .stat(&SessionId::new("pending"))
            .expect("stat")
            .is_some()
    );
}

#[test]
fn sqlite_handle_retains_live_events_when_the_store_is_closed() {
    let root = TempRoot::new("retain-live");
    let backend = crate::sqlite::SqliteBackend::new(
        root.path(),
        Arc::new(std::sync::Mutex::new(EventVocabulary::core())),
        Arc::new(|_| {}),
        SqliteSettings::default(),
        fr_session::persist::JsonlCompression::Zstd,
    )
    .expect("backend");
    crate::backend::PersistedBackend::close_all(backend.as_ref()).expect("close");
    let inner = crate::sqlite::handle::SqliteHandleInner::new(
        Arc::clone(&backend),
        header("s1"),
        fr_session::persist::SessionAccess::Write,
        0,
        true,
        0,
        None,
    );
    assert!(!inner.enqueue_live(&turn_start(0, 1)));
    let error = inner.drain_live().expect_err("closed store refuses");
    assert!(
        error.to_string().contains("closing") || error.to_string().contains("closed"),
        "got: {error}"
    );
    let state = inner.state.lock().expect("state");
    assert_eq!(state.live.len(), 1, "the buffered event is retained");
}

#[test]
fn sqlite_backend_config_defaults_to_zstd_and_selects_sqlite() {
    let config = BackendConfig::default();
    assert_eq!(config.backend, BackendKind::Zstd);
    assert_eq!(config.sqlite.busy_timeout_ms, 5_000);
    assert_eq!(config.sqlite.recovery, RecoveryMode::Replace);
    assert_eq!(config.sqlite.cold_after_days, 30);
    let sqlite = sqlite_config();
    assert_eq!(sqlite.backend, BackendKind::Sqlite);
    let _ = json!({});
}

#[test]
fn sqlite_parse_header_accepts_an_integral_float_version() {
    let id = SessionId::new("s1");
    let mut stored = fr_session::persist::header_line::logical_header_value(&header("s1"));
    stored["version"] = json!(4.0);
    let parsed = crate::sqlite::store::parse_header(&id, &stored.to_string())
        .expect("4.0 is an integral version (dsh Number.isSafeInteger)");
    assert_eq!(parsed.version, 4);
    stored["version"] = json!(4.5);
    let error = crate::sqlite::store::parse_header(&id, &stored.to_string())
        .expect_err("a fractional version is corruption");
    assert!(
        error.to_string().contains("no valid version"),
        "got: {error}"
    );
}

#[test]
fn sqlite_archive_pass_skips_a_session_with_an_open_buffering_writer() {
    let root = TempRoot::new("archive-open-writer");
    let config = sqlite_config_with(SqliteSettings {
        cold_after_days: 1,
        ..SqliteSettings::default()
    });
    let service = provider(root.path(), &config);
    let mut data = service
        .create(
            header("live"),
            SessionDataCreateOptions {
                seed: closed_turn(),
                inherited_event_count: 0,
                parent_source: None,
            },
        )
        .expect("create");
    data.flush().expect("flush");
    // Buffered (unflushed) events while the write handle stays open.
    data.append(&[turn_start(2, 2), turn_end(3, 2)])
        .expect("append buffered");
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |elapsed| {
            i64::try_from(elapsed.as_millis()).unwrap_or(i64::MAX)
        });
    service
        .backend()
        .run_archive_pass(now + 2 * 86_400_000)
        .expect("archive pass");
    let db = rusqlite::Connection::open(db_path(root.path())).expect("db");
    assert_eq!(
        query_i64(&db, "SELECT count(*) FROM cold_segments"),
        0,
        "a registered writer keeps its session out of the archive"
    );
    data.flush().expect("flush buffered");
    data.close().expect("close");
    service
        .backend()
        .run_archive_pass(now + 2 * 86_400_000)
        .expect("archive pass after close");
    assert_eq!(query_i64(&db, "SELECT count(*) FROM cold_segments"), 1);
}

#[test]
fn sqlite_archive_pass_before_any_open_does_not_reenter_the_writers_lock() {
    // A fresh provider over an existing database: the pass must open the store
    // first, not take the writers lock and re-enter it through the open path.
    let root = TempRoot::new("archive-cold-open");
    let config = sqlite_config_with(SqliteSettings {
        cold_after_days: 1,
        ..SqliteSettings::default()
    });
    let service = provider(root.path(), &config);
    let mut data = service
        .create(
            header("cold"),
            SessionDataCreateOptions {
                seed: closed_turn(),
                inherited_event_count: 0,
                parent_source: None,
            },
        )
        .expect("create");
    data.flush().expect("flush");
    data.close().expect("close");
    drop(service);
    let reopened = provider(root.path(), &config);
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |elapsed| {
            i64::try_from(elapsed.as_millis()).unwrap_or(i64::MAX)
        });
    reopened
        .backend()
        .run_archive_pass(now + 2 * 86_400_000)
        .expect("archive pass before any open");
    let db = rusqlite::Connection::open(db_path(root.path())).expect("db");
    assert_eq!(query_i64(&db, "SELECT count(*) FROM cold_segments"), 1);
}
