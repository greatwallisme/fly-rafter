//! Data-layer unit tests: the State Map, array data, service binding, and
//! fork creation.

use std::sync::Arc;

use fr_wire::content::RawObject;
use fr_wire::event::{Origin, SessionEvent, SessionEventData, SessionHeader, TurnStartData};
use fr_wire::ids::{SessionId, SessionSeq};
use serde_json::{Value, json};

use crate::array::{ArraySessionData, ReadonlyArraySessionData};
use crate::data::{
    FnStateDefinition, ReadonlySessionData, SessionData, SessionDataCreateOptions,
    SessionDataService, SessionForkMeta, SessionForkOptions, build_fork_creation,
};
use crate::error::{
    SESSION_DATA_READONLY, SESSION_DATA_SERVICE_UNAVAILABLE, SESSION_STATE_INVALID_PERSISTED_FORM,
    SESSION_STATE_VERSION_CONFLICT, SessionDataError,
};
use crate::service::SessionDataServiceCore;
use crate::state::{SessionStateRegistration, SessionStoredStateRows, StoredStateRow};
use fr_session::SessionLog;

fn header(id: &str) -> SessionHeader {
    SessionHeader {
        version: 4,
        id: SessionId::new(id),
        created_at: 1_700,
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

fn turn_count_definition() -> Arc<FnStateDefinition> {
    Arc::new(FnStateDefinition::new(
        "turnCount",
        |_header, _inherited| json!(0),
        |state, event| {
            if event.data.type_name() == "turn/start" {
                Ok(json!(state.as_u64().unwrap_or(0) + 1))
            } else {
                Ok(state)
            }
        },
    ))
}

#[test]
fn state_map_advances_and_reads_registered_state() {
    let core = Arc::new(SessionDataServiceCore::new());
    let registration =
        SessionStateRegistration::new(turn_count_definition()).expect("valid registration");
    let handle = core.register(&registration).expect("register");
    let data = ArraySessionData::new(
        header("s1"),
        vec![turn_start(0, 1), turn_start(1, 2)],
        0,
        Arc::clone(&core),
    );
    let entry = data.get_state("turnCount").expect("registered state");
    assert_eq!(entry.value, json!(2));
    assert_eq!(entry.meta.seq, 1);
    assert!(entry.meta.registered);
    assert!(!entry.meta.error);
    assert_eq!(handle.state_of(&data).expect("handle read"), json!(2));
    let snapshot = data.get_states(None);
    assert_eq!(snapshot.as_of_seq, 1);
    assert_eq!(snapshot.states.get("turnCount"), Some(&json!(2)));
    handle.dispose();
}

#[test]
fn state_map_stops_a_failing_unit_at_its_accepted_prefix() {
    let core = Arc::new(SessionDataServiceCore::new());
    let failing = Arc::new(FnStateDefinition::new(
        "failing",
        |_header, _inherited| json!(0),
        |state, event| {
            if event.seq.get() == 1 {
                Err("boom".to_owned())
            } else {
                Ok(json!(state.as_u64().unwrap_or(0) + 1))
            }
        },
    ));
    let healthy = turn_count_definition();
    let failing_handle = core
        .register(&SessionStateRegistration::new(failing).expect("valid"))
        .expect("register failing");
    let healthy_handle = core
        .register(&SessionStateRegistration::new(healthy).expect("valid"))
        .expect("register healthy");
    let data = ArraySessionData::new(
        header("s1"),
        vec![turn_start(0, 1), turn_start(1, 2), turn_start(2, 3)],
        0,
        Arc::clone(&core),
    );
    let entry = data.get_state("failing").expect("failing state");
    assert_eq!(entry.value, json!(1));
    assert_eq!(entry.meta.seq, 0);
    assert!(entry.meta.error);
    assert_eq!(entry.error.as_deref(), Some("boom"));
    let _ = failing_handle.state_of(&data).expect_err("stopped");
    // The other unit keeps advancing.
    let healthy_entry = data.get_state("turnCount").expect("healthy state");
    assert_eq!(healthy_entry.value, json!(3));
    assert_eq!(healthy_entry.meta.seq, 2);
    assert!(!healthy_entry.meta.error);
    assert_eq!(healthy_handle.state_of(&data).expect("healthy"), json!(3));
    failing_handle.dispose();
    healthy_handle.dispose();
}

struct SchemaOnly;
impl crate::state::SessionStateDefinition for SchemaOnly {
    fn key(&self) -> &'static str {
        "bad"
    }
    fn init(&self, _header: &SessionHeader, _inherited: u64) -> Value {
        json!(0)
    }
    fn apply(&self, state: Value, _event: &SessionEvent) -> Result<Value, String> {
        Ok(state)
    }
    fn state_schema(&self) -> Option<crate::state::StateSchemaFn> {
        Some(Arc::new(|value| Ok(value.clone())))
    }
}

#[test]
fn state_map_refuses_version_conflicts_and_invalid_persisted_forms() {
    let core = Arc::new(SessionDataServiceCore::new());
    let v1 = Arc::new(
        FnStateDefinition::new(
            "persisted",
            |_header, _inherited| json!(0),
            |state, _event| Ok(state),
        )
        .with_persisted(1, |value| Ok(value.clone())),
    );
    let v2 = Arc::new(
        FnStateDefinition::new(
            "persisted",
            |_header, _inherited| json!(0),
            |state, _event| Ok(state),
        )
        .with_persisted(2, |value| Ok(value.clone())),
    );
    let handle = core
        .register(&SessionStateRegistration::new(v1).expect("valid"))
        .expect("register v1");
    let error = core
        .register(&SessionStateRegistration::new(v2).expect("valid"))
        .expect_err("version conflict");
    assert_eq!(error.code(), SESSION_STATE_VERSION_CONFLICT);
    handle.dispose();

    let error =
        SessionStateRegistration::new(Arc::new(SchemaOnly)).expect_err("schema without version");
    assert_eq!(error.code(), SESSION_STATE_INVALID_PERSISTED_FORM);
}

#[test]
fn state_map_decodes_and_restores_checkpoint_rows() {
    let core = Arc::new(SessionDataServiceCore::new());
    let definition = Arc::new(
        FnStateDefinition::new(
            "persisted",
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
    let handle = core
        .register(&SessionStateRegistration::new(definition).expect("valid"))
        .expect("register");
    let mut rows = SessionStoredStateRows::new();
    rows.insert(
        "persisted".to_owned(),
        StoredStateRow {
            ver: 1,
            seq: 0,
            val: json!(1),
        },
    );
    let decoded = core.decode_checkpoint(&rows, None).expect("decoded");
    assert_eq!(decoded.as_of_seq, 0);
    assert_eq!(decoded.states.get("persisted"), Some(&json!(1)));

    let data = ArraySessionData::new(
        header("s1"),
        vec![turn_start(0, 1), turn_start(1, 2)],
        0,
        Arc::clone(&core),
    );
    core.restore_from_checkpoint(&data, &rows);
    let entry = data.get_state("persisted").expect("restored state");
    assert_eq!(entry.value, json!(2));
    assert_eq!(entry.meta.seq, 1);

    let checkpoint = core.checkpoint_rows(&data);
    assert_eq!(
        checkpoint.get("persisted").map(|row| &row.val),
        Some(&json!(2))
    );
    handle.dispose();
}

#[test]
fn read_only_array_data_refuses_append_and_array_fork() {
    let core = Arc::new(SessionDataServiceCore::new());
    let mut data = ReadonlyArraySessionData::new(header("s1"), Vec::new(), 0, Arc::clone(&core));
    let error = data
        .append_checked(&[turn_start(0, 1)])
        .expect_err("read-only");
    assert_eq!(error.code(), SESSION_DATA_READONLY);
    assert!(data.append(&[turn_start(0, 1)]).is_err());
    let error = data
        .fork(
            SessionId::new("c1"),
            SessionForkOptions {
                at: 0,
                meta: None,
                created_at: 1,
            },
        )
        .expect_err("array data does not fork");
    assert_eq!(error.code(), SESSION_DATA_SERVICE_UNAVAILABLE);
}

#[test]
fn service_lifetime_expires_and_refuses_before_storage() {
    let core = Arc::new(SessionDataServiceCore::new());
    let id = SessionId::new("s1");
    core.assert_live(&id).expect("live");
    core.expire();
    assert!(core.is_expired());
    let error = core.assert_live(&id).expect_err("expired");
    assert_eq!(error.code(), SESSION_DATA_SERVICE_UNAVAILABLE);
    assert!(error.message().contains("session \"s1\" data needs a live"));
}

#[test]
fn fork_creation_validates_the_boundary_and_builds_the_child() {
    let core = Arc::new(SessionDataServiceCore::new());
    let source = ArraySessionData::new(
        header("s1"),
        vec![turn_start(0, 1), turn_start(1, 2)],
        0,
        Arc::clone(&core),
    );
    let error = build_fork_creation(
        &source,
        SessionId::new("c1"),
        SessionForkOptions {
            at: 5,
            meta: None,
            created_at: 2_000,
        },
    )
    .expect_err("boundary beyond");
    assert_eq!(error.code(), "INVALID_BOUNDARY");
    let creation = build_fork_creation(
        &source,
        SessionId::new("c1"),
        SessionForkOptions {
            at: 0,
            meta: None,
            created_at: 2_000,
        },
    )
    .expect("fork creation");
    assert!(creation.header.is_seeded);
    assert_eq!(creation.header.cwd.as_deref(), Some("/workspace"));
    assert_eq!(creation.options.inherited_event_count, 1);
    assert_eq!(
        creation
            .options
            .parent_source
            .as_ref()
            .map(|source| source.end_seq),
        Some(1)
    );
    assert!(creation.options.seed.len() >= 2);
    assert!(matches!(
        &creation.options.seed[1].data,
        fr_wire::event::SessionEventData::SessionEndSeed(data) if data.inherited.is_some()
    ));
}

/// dsh `buildForkCreation`: a normal fork passes no meta, so its header
/// carries neither `origin` nor `parentSession` (an independent Session);
/// a classified child (`subagent`, `side`, `rewind`) records both from the
/// caller's meta.
#[test]
fn fork_header_records_parent_session_only_for_a_classified_child() {
    let core = Arc::new(SessionDataServiceCore::new());
    let source = ArraySessionData::new(
        header("s1"),
        vec![turn_start(0, 1), turn_start(1, 2)],
        0,
        Arc::clone(&core),
    );
    let options = |meta: Option<SessionForkMeta>| SessionForkOptions {
        at: 0,
        meta,
        created_at: 2_000,
    };
    let ordinary =
        build_fork_creation(&source, SessionId::new("c-plain"), options(None)).expect("ordinary");
    assert!(ordinary.header.is_seeded);
    assert_eq!(ordinary.header.parent_session, None);
    assert_eq!(ordinary.header.origin, None);
    for (id, origin) in [
        ("c-sub", Origin::Subagent),
        ("c-side", Origin::Side),
        ("c-rewind", Origin::Rewind),
    ] {
        let child = build_fork_creation(
            &source,
            SessionId::new(id),
            options(Some(SessionForkMeta {
                parent_session: Some(SessionId::new("s1")),
                origin: Some(origin),
                ..SessionForkMeta::default()
            })),
        )
        .expect("classified fork");
        assert!(child.header.is_seeded);
        assert_eq!(
            child.header.parent_session.as_ref().map(SessionId::as_str),
            Some("s1")
        );
        assert_eq!(child.header.origin, Some(origin));
    }
}

/// A minimal in-memory service used to prove the service-binding contract:
/// data created by an expired instance refuses `create`/`open`/`fork` before
/// any storage access.
struct TestService {
    core: Arc<SessionDataServiceCore>,
}

impl SessionDataService for TestService {
    fn create(
        &self,
        header: SessionHeader,
        options: SessionDataCreateOptions,
    ) -> Result<Box<dyn SessionData>, SessionDataError> {
        self.core.assert_live(&header.id)?;
        Ok(Box::new(ArraySessionData::new(
            header,
            options.seed,
            options.inherited_event_count,
            Arc::clone(&self.core),
        )))
    }

    fn open_write(&self, id: &SessionId) -> Result<Box<dyn SessionData>, SessionDataError> {
        self.core.assert_live(id)?;
        Err(SessionDataError::Other {
            message: "not found".to_owned(),
        })
    }

    fn open_read(&self, id: &SessionId) -> Result<Box<dyn ReadonlySessionData>, SessionDataError> {
        self.core.assert_live(id)?;
        Err(SessionDataError::Other {
            message: "not found".to_owned(),
        })
    }

    fn register(
        &self,
        registration: SessionStateRegistration,
    ) -> Result<crate::state::SessionStateHandle, SessionDataError> {
        self.core.register(&registration)
    }

    fn get_state(
        &self,
        data: &dyn ReadonlySessionData,
        key: &str,
    ) -> Option<crate::state::SessionStateEntry> {
        self.core.get_state(data, key)
    }

    fn get_states(
        &self,
        data: &dyn ReadonlySessionData,
        keys: Option<&[String]>,
    ) -> crate::state::SessionStateSnapshot {
        self.core.get_states(data, keys)
    }

    fn decode_checkpoint(
        &self,
        rows: &SessionStoredStateRows,
        keys: Option<&[String]>,
    ) -> Option<crate::state::SessionStateSnapshot> {
        self.core.decode_checkpoint(rows, keys)
    }

    fn restore_from_checkpoint(
        &self,
        data: &dyn ReadonlySessionData,
        rows: &SessionStoredStateRows,
    ) {
        self.core.restore_from_checkpoint(data, rows);
    }

    fn checkpoint_rows(&self, data: &dyn ReadonlySessionData) -> SessionStoredStateRows {
        self.core.checkpoint_rows(data)
    }

    fn expire(&self) {
        self.core.expire();
    }

    fn is_expired(&self) -> bool {
        self.core.is_expired()
    }
}

#[test]
fn data_binds_its_service_and_an_expired_instance_refuses_create_open_and_fork() {
    let service = TestService {
        core: Arc::new(SessionDataServiceCore::new()),
    };
    let data = service
        .create(header("s1"), SessionDataCreateOptions::default())
        .expect("create");
    let mut data = data;
    data.append(&[turn_start(0, 1)]).expect("append");
    let fork = data
        .fork(
            SessionId::new("c1"),
            SessionForkOptions {
                at: 0,
                meta: None,
                created_at: 2,
            },
        )
        .expect_err("array data does not fork");
    assert_eq!(fork.code(), SESSION_DATA_SERVICE_UNAVAILABLE);

    service.expire();
    let error = service
        .create(header("s2"), SessionDataCreateOptions::default())
        .expect_err("expired create");
    assert_eq!(error.code(), SESSION_DATA_SERVICE_UNAVAILABLE);
    let error = service
        .open_write(&SessionId::new("s1"))
        .expect_err("expired open");
    assert_eq!(error.code(), SESSION_DATA_SERVICE_UNAVAILABLE);
    // The old data stays readable after the service expires.
    assert_eq!(data.seq(), 1);
    let _: Value = data.get_states(None).as_of_seq.into();
}

/// A seeded cut at the log end still needs the tagged inherited marker
/// (dsh `needsInheritedSeedMarker` checks `events[cut]`).
#[test]
fn a_seeded_cut_at_the_log_end_needs_the_inherited_marker() {
    let mut seeded = header("s1");
    seeded.is_seeded = true;
    assert!(crate::array::needs_inherited_seed_marker(&seeded, &[], 0));
    let mut events = vec![turn_start(0, 1)];
    assert!(crate::array::needs_inherited_seed_marker(
        &seeded, &events, 1
    ));
    crate::array::append_inherited_seed_marker(&seeded, &mut events, 1);
    assert!(!crate::array::needs_inherited_seed_marker(
        &seeded, &events, 1
    ));
}

/// `advance` catches a lazily built cell up through the intermediate events
/// before applying the supplied event.
#[test]
fn advance_catches_up_intermediate_events() {
    let core = Arc::new(SessionDataServiceCore::new());
    let handle = core
        .register(&SessionStateRegistration::new(turn_count_definition()).expect("valid"))
        .expect("register");
    let events = vec![turn_start(0, 1), turn_start(1, 2), turn_start(2, 3)];
    let header = header("s1");
    let id = crate::data::SessionDataId::next();
    let first = crate::array::DataView::new(id, &header, 0, &events[..1], Arc::clone(&core));
    let all = crate::array::DataView::new(id, &header, 0, &events, Arc::clone(&core));
    let entry = core.get_state(&first, "turnCount").expect("cell at seq 0");
    assert_eq!(entry.value, json!(1));
    let failures = core.advance(&all, &events[2]);
    assert_eq!(failures.len(), 0);
    let entry = core.get_state(&all, "turnCount").expect("caught-up cell");
    assert_eq!(entry.value, json!(3));
    assert_eq!(entry.meta.seq, 2);
    handle.dispose();
}

/// A push cell exists only for the session whose registrant pushed it; an
/// unrelated session never gets a fabricated null cell.
#[test]
fn push_cells_do_not_fabricate_for_unrelated_sessions() {
    let core = Arc::new(SessionDataServiceCore::new());
    let a = ArraySessionData::new(header("a"), Vec::new(), 0, Arc::clone(&core));
    let b = ArraySessionData::new(header("b"), Vec::new(), 0, Arc::clone(&core));
    core.push_state(&a, "todos", json!([1]), 0, 1)
        .expect("push");
    assert_eq!(
        a.get_state("todos").map(|entry| entry.value),
        Some(json!([1]))
    );
    assert!(b.get_state("todos").is_none());
    assert!(!core.checkpoint_rows(&b).contains_key("todos"));
}

/// A failed append on read-only data leaves the surface fold untouched.
#[test]
fn a_read_only_append_leaves_the_surface_fold_untouched() {
    let core = Arc::new(SessionDataServiceCore::new());
    let data = ReadonlyArraySessionData::new(header("s1"), Vec::new(), 0, Arc::clone(&core));
    let mut session = fr_session::Session::from_data(Box::new(data)).expect("session");
    let error = session
        .append_log_only(1, turn_start(0, 1).data)
        .expect_err("read-only append");
    assert!(
        error.to_string().contains("SESSION_DATA_READONLY"),
        "{error}"
    );
    assert_eq!(session.events().len(), 0);
    assert_eq!(session.surface_nodes().len(), 0);
}
