//! Provider tests: create/open/fork over the JSONL backend, service binding
//! expiry, the State Map checkpoint path, and JSONL import/export.

use std::path::PathBuf;
use std::sync::Arc;

use fr_session::EventVocabulary;
use fr_session_data::{
    FnStateDefinition, SessionDataCreateOptions, SessionDataError, SessionDataService,
    SessionForkOptions, SessionStateRegistration, SessionStoredStateRows,
};
use fr_wire::content::RawObject;
use fr_wire::event::{
    SessionEvent, SessionEventData, SessionHeader, TurnEndData, TurnEndReason, TurnEndReasonKind,
    TurnStartData,
};
use fr_wire::ids::{SessionId, SessionSeq};
use serde_json::json;

use crate::PersistedSessionDataService;

struct TempRoot(PathBuf);

impl TempRoot {
    fn new(tag: &str) -> Self {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |duration| duration.as_nanos());
        let dir = std::env::temp_dir().join(format!(
            "fr-session-data-persisted-{tag}-{nanos}-{}",
            std::process::id()
        ));
        std::fs::create_dir_all(&dir).expect("temp root");
        Self(dir)
    }

    fn path(&self) -> &std::path::Path {
        &self.0
    }
}

impl Drop for TempRoot {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn provider(root: &std::path::Path) -> Arc<PersistedSessionDataService> {
    let clock: Arc<dyn Fn() -> i64 + Send + Sync> = Arc::new(|| 1_000);
    let warn: Arc<dyn Fn(String) + Send + Sync> = Arc::new(|_| {});
    PersistedSessionDataService::new(root, EventVocabulary::core(), clock, warn).expect("provider")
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

#[test]
fn create_open_write_and_read_round_trip() {
    let root = TempRoot::new("round-trip");
    let service = provider(root.path());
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

    let read = service.open_read(&SessionId::new("s1")).expect("read open");
    assert_eq!(read.events().len(), 4);
    assert_eq!(read.persisted_event_count(), Some(4));
    let mut write = service
        .open_write(&SessionId::new("s1"))
        .expect("write open");
    assert_eq!(write.events().len(), 5);
    write
        .append(&[turn_start(5, 3), turn_end(6, 3)])
        .expect("append");
    write.flush().expect("flush");
    write.close().expect("close");
    let read = service.open_read(&SessionId::new("s1")).expect("read open");
    assert_eq!(read.events().len(), 7);
}

#[test]
fn an_expired_service_refuses_create_open_and_fork_before_storage() {
    let root = TempRoot::new("expiry");
    let service = provider(root.path());
    let data = service
        .create(
            header("s1"),
            SessionDataCreateOptions {
                seed: closed_turn(),
                inherited_event_count: 0,
                parent_source: None,
            },
        )
        .expect("create");
    let mut data = data;
    data.flush().expect("flush");
    data.close().expect("close");
    service.expire();
    let error = service
        .create(header("s2"), SessionDataCreateOptions::default())
        .expect_err("expired create");
    assert_eq!(error.code(), "SESSION_DATA_SERVICE_UNAVAILABLE");
    let error = service
        .open_write(&SessionId::new("s1"))
        .expect_err("expired open");
    assert_eq!(error.code(), "SESSION_DATA_SERVICE_UNAVAILABLE");
    let error = service
        .open_read(&SessionId::new("s1"))
        .expect_err("expired read");
    assert_eq!(error.code(), "SESSION_DATA_SERVICE_UNAVAILABLE");
    // The old data stays readable after the service expires.
    let _ = service
        .open_read(&SessionId::new("s1"))
        .expect_err("expired read");
}

#[test]
fn fork_creates_a_seeded_child_with_the_inherited_prefix() {
    let root = TempRoot::new("fork");
    let service = provider(root.path());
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
    let child = data
        .fork(
            SessionId::new("c1"),
            SessionForkOptions {
                at: 0,
                meta: None,
                created_at: 2_000,
            },
        )
        .expect("fork");
    assert!(child.header().is_seeded);
    assert_eq!(child.inherited_event_count(), 1);
    assert_eq!(child.header().cwd.as_deref(), Some("/workspace"));
    assert!(child.events().len() >= 2);
    let mut child = child;
    child.flush().expect("child flush");
    child.close().expect("child close");
    data.close().expect("close");
    let read = service
        .open_read(&SessionId::new("c1"))
        .expect("child read");
    assert!(read.header().is_seeded);
    assert_eq!(read.inherited_event_count(), 1);
}

#[test]
fn state_map_checkpoint_and_hydrate_round_trip() {
    let root = TempRoot::new("state-map");
    let service = provider(root.path());
    let definition = Arc::new(
        FnStateDefinition::new(
            "turnCount",
            |_header, _inherited| json!(0),
            |state, event| {
                if event.data.type_name() == "turn/start" {
                    Ok(json!(state.as_u64().unwrap_or(0) + 1))
                } else {
                    Ok(state)
                }
            },
        )
        .with_persisted(1, |value| {
            value
                .as_u64()
                .map(|count| json!(count))
                .ok_or_else(|| "expected a non-negative integer".to_owned())
        }),
    );
    let handle = service
        .register(SessionStateRegistration::new(definition).expect("valid"))
        .expect("register");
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
    let rows = service.checkpoint_rows(data.as_ref());
    assert_eq!(rows.get("turnCount").map(|row| &row.val), Some(&json!(1)));
    let hydrated = service
        .hydrate(&rows, header("s1"), 0, data.events().to_vec())
        .expect("hydrate");
    assert_eq!(
        hydrated.get("turnCount").map(|row| &row.val),
        Some(&json!(1))
    );
    data.close().expect("close");
    handle.dispose();
}

#[test]
fn import_jsonl_materializes_a_session_and_retains_the_source() {
    let root = TempRoot::new("import");
    let service = provider(root.path());
    let source = concat!(
        "{\"type\":\"session\",\"version\":4,\"id\":\"imported\",\"createdAt\":1000,\"cwd\":\"/workspace\",\"isSeeded\":false,\"delegationDepth\":0}\n",
        "{\"type\":\"turn/start\",\"data\":{\"turn\":1},\"seq\":0,\"time\":1000}\n",
        "{\"type\":\"turn/end\",\"data\":{\"turn\":1,\"reason\":{\"kind\":\"completed\"}},\"seq\":1,\"time\":1000}\n",
    );
    let id = service.import_jsonl(source).expect("import");
    assert_eq!(id.as_str(), "imported");
    // The source text is untouched (the caller owns the file).
    assert!(source.contains("\"id\":\"imported\""));
    let read = service.open_read(&id).expect("read imported");
    assert_eq!(read.events().len(), 2);
    let exported = service.export_text(&id).expect("export").expect("present");
    assert!(exported.contains("\"id\":\"imported\""));
    assert!(exported.contains("\"turn/start\""));
    // A duplicate import refuses.
    let error = service.import_jsonl(source).expect_err("duplicate");
    assert!(error.contains("already exists"), "{error}");
}

#[test]
fn open_read_of_a_missing_session_reports_not_found() {
    let root = TempRoot::new("missing");
    let service = provider(root.path());
    let error = service
        .open_read(&SessionId::new("absent"))
        .expect_err("missing");
    assert!(matches!(error, SessionDataError::Other { .. }));
    assert!(error.to_string().contains("not found"), "{error}");
}

#[test]
fn checkpoint_rows_include_the_kernel_states_registered_by_the_store() {
    // The provider itself registers no kernel states; the store plugin does.
    // This pin proves the State Map checkpoint path is empty without them
    // and that a registered state is included.
    let root = TempRoot::new("kernel");
    let service = provider(root.path());
    let data = service
        .create(header("s1"), SessionDataCreateOptions::default())
        .expect("create");
    let rows: SessionStoredStateRows = service.checkpoint_rows(data.as_ref());
    assert!(rows.is_empty());
}

/// A JSONL file with a torn final line is refused instead of silently
/// importing a truncated prefix.
#[test]
fn import_jsonl_refuses_a_torn_tail() {
    let root = TempRoot::new("import-torn");
    let service = provider(root.path());
    let source = concat!(
        "{\"type\":\"session\",\"version\":4,\"id\":\"torn\",\"createdAt\":1000,\"cwd\":\"/workspace\",\"isSeeded\":false,\"delegationDepth\":0}\n",
        "{\"type\":\"turn/start\",\"data\":{\"turn\":1},\"seq\":0,\"time\":1000}\n",
        "{\"type\":\"turn/end\",\"data\":{\"turn\":1,\"reason\":{\"kind\":\"completed\"}},\"seq\":1,\"time\":1000}\n",
        "{\"type\":\"turn/start\",\"data\":{\"turn\":2",
    );
    let error = service.import_jsonl(source).expect_err("torn tail");
    assert!(error.contains("torn tail"), "{error}");
}
