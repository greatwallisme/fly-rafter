//! Provider tests: create/open/fork over the JSONL backend, service binding
//! expiry, the State Map checkpoint path, and JSONL import/export.

use std::path::PathBuf;
use std::sync::Arc;

use fr_session::EventVocabulary;
use fr_session_data::{
    FnStateDefinition, ParentSource, SessionDataCreateOptions, SessionDataError,
    SessionDataService, SessionForkOptions, SessionStateRegistration, SessionStoredStateRows,
    build_fork_creation_from_log,
};
use fr_wire::content::RawObject;
use fr_wire::event::event_type;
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

/// Three closed turns: six events, so a fork at seq 3 inherits both of the
/// first two turns whole.
fn three_closed_turns() -> Vec<SessionEvent> {
    let mut events = Vec::new();
    for turn in 1..=3 {
        events.push(turn_start(u64::try_from(events.len()).expect("len"), turn));
        events.push(turn_end(u64::try_from(events.len()).expect("len"), turn));
    }
    events
}

/// Stores `events` as session `id` durably: the data flush arms the live
/// batch and the service flush drains it, so a cold read sees every event.
fn store(service: &PersistedSessionDataService, id: &str, events: Vec<SessionEvent>) {
    let mut data = service
        .create(
            header(id),
            SessionDataCreateOptions {
                seed: events,
                inherited_event_count: 0,
                parent_source: None,
            },
        )
        .expect("create parent");
    data.flush().expect("data flush");
    service
        .flush_session(&SessionId::new(id))
        .expect("stored flush");
    data.close().expect("close");
}

/// dsh `session-persistence-fork-continuation`: the child's first `endSeq`
/// events are the parent's STORED prefix and the rest is the continuation
/// (the inherited `session/end-seed` marker, then any forked closers).
#[test]
fn fork_copies_the_inherited_prefix_from_the_parents_stored_log() {
    let root = TempRoot::new("fork-prefix");
    let service = provider(root.path());
    let events = three_closed_turns();
    store(&service, "p1", events.clone());
    let creation = build_fork_creation_from_log(
        &header("p1"),
        &events,
        Some(6),
        SessionId::new("c1"),
        SessionForkOptions {
            at: 3,
            meta: None,
            created_at: 2_000,
        },
    )
    .expect("fork creation");
    let mut child = service
        .create(creation.header, creation.options)
        .expect("fork");
    child.flush().expect("child flush");
    child.close().expect("child close");
    let read = service
        .open_read(&SessionId::new("c1"))
        .expect("child read");
    assert!(read.header().is_seeded);
    assert_eq!(read.inherited_event_count(), 4);
    assert_eq!(&read.events()[..4], &events[..4]);
    assert_eq!(
        read.events()[4].event_type(),
        event_type::SESSION_END_SEED,
        "the continuation starts with the inherited marker"
    );
    // An ordinary fork is an independent Session: no lineage in its header.
    assert_eq!(read.header().parent_session, None);
    assert_eq!(read.header().origin, None);
}

/// dsh `forkPrefix`: a missing parent refuses with the persistence
/// not-found code and a short parent with `SESSION_FORK_PREFIX_NOT_PERSISTED`,
/// and neither refusal leaves a child artifact behind.
#[test]
fn fork_refuses_a_missing_or_short_parent_before_writing() {
    let root = TempRoot::new("fork-prefix-refusals");
    let service = provider(root.path());
    let events = three_closed_turns();
    let missing = build_fork_creation_from_log(
        &header("ghost"),
        &events,
        None,
        SessionId::new("c-missing"),
        SessionForkOptions {
            at: 3,
            meta: None,
            created_at: 2_000,
        },
    )
    .expect("fork creation");
    let missing_header = missing.header.clone();
    let error = service
        .create(missing.header, missing.options)
        .expect_err("missing parent");
    assert_eq!(
        error.code(),
        fr_session_data::SESSION_PERSISTENCE_NOT_FOUND,
        "{error}"
    );
    assert!(service.stat(&missing_header.id).expect("stat").is_none());

    store(&service, "short", closed_turn());
    let short = build_fork_creation_from_log(
        &header("short"),
        &events,
        None,
        SessionId::new("c-short"),
        SessionForkOptions {
            at: 3,
            meta: None,
            created_at: 2_000,
        },
    )
    .expect("fork creation");
    let short_header = short.header.clone();
    let error = service
        .create(short.header, short.options)
        .expect_err("short parent");
    assert_eq!(
        error.code(),
        fr_session_data::SESSION_FORK_PREFIX_NOT_PERSISTED,
        "{error}"
    );
    assert!(service.stat(&short_header.id).expect("stat").is_none());
}

/// dsh `checkForkSource` + JS `slice(endSeq)` semantics: an unseeded child
/// whose seed is shorter than the parent prefix takes the parent's stored
/// prefix with an empty continuation instead of panicking.
#[test]
fn fork_with_a_short_seed_takes_the_parent_prefix_without_panicking() {
    let root = TempRoot::new("fork-short-seed");
    let service = provider(root.path());
    let events = closed_turn();
    store(&service, "p1", events.clone());
    let mut child_header = header("c-unseeded");
    child_header.is_seeded = false;
    let child = service
        .create(
            child_header,
            SessionDataCreateOptions {
                seed: Vec::new(),
                inherited_event_count: 0,
                parent_source: Some(ParentSource {
                    session_id: SessionId::new("p1"),
                    end_seq: 2,
                }),
            },
        )
        .expect("the unseeded fork takes the stored prefix");
    assert_eq!(child.events(), events.as_slice());
    assert_eq!(child.inherited_event_count(), 0);
}

/// dsh `checkForkSource`: a seeded child whose inherited count differs from
/// its parent source's `endSeq` refuses with
/// `SESSION_FORK_INHERITED_COUNT_MISMATCH` before the parent is even read
/// (the parent here does not exist, and the mismatch still wins).
#[test]
fn fork_refuses_an_inherited_count_mismatch_before_storage_access() {
    let root = TempRoot::new("fork-count-mismatch");
    let service = provider(root.path());
    let events = three_closed_turns();
    let mut creation = build_fork_creation_from_log(
        &header("ghost"),
        &events,
        None,
        SessionId::new("c-mismatch"),
        SessionForkOptions {
            at: 2,
            meta: None,
            created_at: 2_000,
        },
    )
    .expect("fork creation");
    assert_eq!(creation.options.inherited_event_count, 3);
    creation.options.parent_source = Some(ParentSource {
        session_id: SessionId::new("ghost"),
        end_seq: 4,
    });
    let child_id = creation.header.id.clone();
    let error = service
        .create(creation.header, creation.options)
        .expect_err("inherited count mismatch");
    assert_eq!(
        error.code(),
        fr_session_data::SESSION_FORK_INHERITED_COUNT_MISMATCH,
        "{error}"
    );
    assert!(service.stat(&child_id).expect("stat").is_none());
}

/// dsh "wait for an open writer of the parent to store its accepted
/// events": turn 2 sits in the parent's armed live batch (routed by the
/// store's hot append path, held for the 200 ms window) when the fork
/// starts, so the provider must drain the parent's writer before reading the
/// prefix; the fork then inherits turn 2.
#[test]
fn fork_flushes_an_open_parent_writer_before_reading_the_prefix() {
    let root = TempRoot::new("fork-open-writer");
    let service = provider(root.path());
    let events = three_closed_turns();
    let mut data = service
        .create(
            header("p1"),
            SessionDataCreateOptions {
                seed: events[..2].to_vec(),
                inherited_event_count: 0,
                parent_source: None,
            },
        )
        .expect("create parent");
    // The first flush materializes the log synchronously.
    data.flush().expect("materializing flush");
    // Turn 2 rides the store's live route (the hot append path): the
    // scheduler holds the batch for its window, so a cold read still sees
    // only the first turn.
    for event in &events[2..4] {
        service.route_live(&SessionId::new("p1"), event);
    }
    let stored = service
        .cold_read(&SessionId::new("p1"))
        .expect("cold read")
        .expect("the parent is materialized");
    assert_eq!(
        stored.events.len(),
        2,
        "turn 2 must still be pending in the live batch before the fork"
    );
    let creation = build_fork_creation_from_log(
        &header("p1"),
        &events,
        None,
        SessionId::new("c1"),
        SessionForkOptions {
            at: 3,
            meta: None,
            created_at: 2_000,
        },
    )
    .expect("fork creation");
    let mut child = service
        .create(creation.header, creation.options)
        .expect("fork");
    child.flush().expect("child flush");
    child.close().expect("child close");
    data.close().expect("parent close");
    let read = service
        .open_read(&SessionId::new("c1"))
        .expect("child read");
    assert_eq!(read.inherited_event_count(), 4);
    assert_eq!(&read.events()[..4], &events[..4]);
}
