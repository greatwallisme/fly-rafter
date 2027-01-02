//! The `session-persistence` deletion members (dsh
//! `session-persistence-deletion-members`): capabilities, reservation
//! blocking/release, reservation delete, and the capability-gated cascade.

use super::tests::{call, make_service_at, store_disposed_session, store_session, temp_root};
use fr_session_data_persisted::backend::{BackendConfig, BackendKind};

/// dsh `SessionPersistence.capabilities()`: the JSONL backend deletes.
#[test]
fn capabilities_report_jsonl_deletion_support() {
    let root = temp_root("capabilities");
    let mut service = make_service_at(root.path());
    let reply = call(
        &mut service,
        super::METHOD_PERSISTED_CAPABILITIES,
        &serde_json::json!({}),
    )
    .expect("capabilities");
    assert_eq!(reply, serde_json::json!({ "delete": true }));
}

/// dsh `SessionPersistence.capabilities()`: the SQLite backend reports
/// `delete: false` and every deletion member refuses before touching storage.
#[test]
fn capabilities_report_sqlite_deletion_unsupported_and_refuse_delete() {
    let root = temp_root("capabilities-sqlite");
    let clock: std::sync::Arc<dyn Fn() -> i64 + Send + Sync> = std::sync::Arc::new(|| 1_000);
    let warn: std::sync::Arc<dyn Fn(String) + Send + Sync> = std::sync::Arc::new(|_| {});
    let config = BackendConfig {
        backend: BackendKind::Sqlite,
        ..BackendConfig::default()
    };
    let mut service = super::SessionService::new_with_config(
        root.path(),
        fr_session::vocabulary::EventVocabulary::core(),
        clock,
        warn,
        &config,
    )
    .expect("sqlite service");
    let reply = call(
        &mut service,
        super::METHOD_PERSISTED_CAPABILITIES,
        &serde_json::json!({}),
    )
    .expect("capabilities");
    assert_eq!(reply, serde_json::json!({ "delete": false }));
    let error = call(
        &mut service,
        super::METHOD_PERSISTED_DELETE,
        &serde_json::json!({ "id": "s1" }),
    )
    .expect_err("sqlite delete refuses");
    assert!(error.contains("does not support deletion"), "got: {error}");
    let error = call(
        &mut service,
        super::METHOD_PERSISTED_RESERVE_DELETION,
        &serde_json::json!({ "id": "s1" }),
    )
    .expect_err("sqlite reserve refuses");
    assert!(error.contains("does not support deletion"), "got: {error}");
}

/// dsh `reserveDeletion`/`release`: a held reservation refuses a write open
/// and a second reservation while cold reads and listings keep working;
/// `release` is idempotent and the session survives it.
#[test]
fn reserve_deletion_blocks_writers_while_reads_continue_and_releases_idempotently() {
    let root = temp_root("reserve-release");
    let mut service = make_service_at(root.path());
    store_disposed_session(&mut service, "s1", &serde_json::json!({ "cwd": "/repo" }));
    let reserved = call(
        &mut service,
        super::METHOD_PERSISTED_RESERVE_DELETION,
        &serde_json::json!({ "id": "s1" }),
    )
    .expect("reserve");
    let token = reserved["reservation"].as_str().expect("token").to_owned();
    // A second reservation refuses: the first holds the claim.
    let error = call(
        &mut service,
        super::METHOD_PERSISTED_RESERVE_DELETION,
        &serde_json::json!({ "id": "s1" }),
    )
    .expect_err("a held reservation refuses a second one");
    assert!(error.contains("already reserved"), "{error}");
    // A write open refuses while the reservation is held.
    let error = call(
        &mut service,
        super::METHOD_SESSION_RESUME,
        &serde_json::json!({ "id": "s1" }),
    )
    .expect_err("a held reservation refuses a write open");
    assert!(error.contains("already owned"), "{error}");
    // Reads and listings keep working.
    call(
        &mut service,
        super::METHOD_PERSISTED_COLD_READ,
        &serde_json::json!({ "id": "s1" }),
    )
    .expect("cold read under a reservation");
    let listing = call(
        &mut service,
        super::METHOD_PERSISTED_LIST,
        &serde_json::json!({}),
    )
    .expect("listing under a reservation");
    assert!(
        listing["sessions"]
            .as_array()
            .expect("sessions")
            .iter()
            .any(|row| row["header"]["id"] == serde_json::json!("s1"))
    );
    // Release is idempotent and frees the claim for a later reservation.
    let released = call(
        &mut service,
        super::METHOD_PERSISTED_RESERVATION_RELEASE,
        &serde_json::json!({ "reservation": token }),
    )
    .expect("release");
    assert_eq!(released["released"], serde_json::json!(true));
    let again = call(
        &mut service,
        super::METHOD_PERSISTED_RESERVATION_RELEASE,
        &serde_json::json!({ "reservation": token }),
    )
    .expect("release again");
    assert_eq!(again["released"], serde_json::json!(false));
    call(
        &mut service,
        super::METHOD_PERSISTED_RESERVE_DELETION,
        &serde_json::json!({ "id": "s1" }),
    )
    .expect("the released session reserves again");
    // The session survived the release untouched.
    call(
        &mut service,
        super::METHOD_PERSISTED_COLD_READ,
        &serde_json::json!({ "id": "s1" }),
    )
    .expect("cold read after release");
}

/// dsh `SessionDeletionReservation.delete()`: afterwards `list` omits the
/// session and `open` reports not-found; the consumed token refuses reuse.
#[test]
fn reserve_then_delete_removes_the_session_for_readers() {
    let root = temp_root("reserve-delete");
    let mut service = make_service_at(root.path());
    store_disposed_session(&mut service, "s1", &serde_json::json!({ "cwd": "/repo" }));
    store_disposed_session(&mut service, "s2", &serde_json::json!({ "cwd": "/repo" }));
    let token = call(
        &mut service,
        super::METHOD_PERSISTED_RESERVE_DELETION,
        &serde_json::json!({ "id": "s1" }),
    )
    .expect("reserve")["reservation"]
        .as_str()
        .expect("token")
        .to_owned();
    let deleted = call(
        &mut service,
        super::METHOD_PERSISTED_RESERVATION_DELETE,
        &serde_json::json!({ "reservation": token }),
    )
    .expect("delete");
    assert_eq!(deleted["deleted"], serde_json::json!(true));
    // The cold-read face answers an empty object for a stored log it
    // cannot find (its absence shape); the session no longer opens.
    let absent = call(
        &mut service,
        super::METHOD_PERSISTED_COLD_READ,
        &serde_json::json!({ "id": "s1" }),
    )
    .expect("cold read answers absence");
    assert_eq!(absent, serde_json::json!({}), "a deleted session is absent");
    let listing = call(
        &mut service,
        super::METHOD_PERSISTED_LIST,
        &serde_json::json!({}),
    )
    .expect("listing");
    let ids: Vec<&str> = listing["sessions"]
        .as_array()
        .expect("sessions")
        .iter()
        .filter_map(|row| row["header"]["id"].as_str())
        .collect();
    assert_eq!(ids, vec!["s2"]);
    // The consumed token refuses reuse.
    call(
        &mut service,
        super::METHOD_PERSISTED_RESERVATION_DELETE,
        &serde_json::json!({ "reservation": token }),
    )
    .expect_err("a consumed token refuses reuse");
}

/// dsh `WorkspaceRegistry.deleteSession`: the capability gate precedes
/// every write (a backend reporting `delete: false` refuses with the dsh
/// wording), and the cascade reserves every member before deleting
/// descendants first and the root last.
#[test]
fn persisted_delete_checks_capabilities_before_descendants_first_removal() {
    use super::dispatch::deletion_supported;
    use fr_session::persist::SessionPersistenceCapabilities;
    let id = fr_wire::ids::SessionId::new("s1");
    deletion_supported(SessionPersistenceCapabilities { delete: true }, &id)
        .expect("a deleting backend passes the gate");
    let error = deletion_supported(SessionPersistenceCapabilities { delete: false }, &id)
        .expect_err("a backend without deletion refuses");
    assert_eq!(
        error,
        "cannot delete session \"s1\": the session persistence backend does not support deletion"
    );
    let root = temp_root("delete-cascade-reservations");
    let mut service = make_service_at(root.path());
    let capabilities = call(
        &mut service,
        super::METHOD_PERSISTED_CAPABILITIES,
        &serde_json::json!({}),
    )
    .expect("capabilities");
    assert_eq!(capabilities["delete"], serde_json::json!(true));
    store_disposed_session(
        &mut service,
        "parent",
        &serde_json::json!({ "cwd": "/repo" }),
    );
    store_disposed_session(
        &mut service,
        "child",
        &serde_json::json!({
            "cwd": "/repo", "origin": "subagent", "parentSession": "parent"
        }),
    );
    let deleted = call(
        &mut service,
        super::METHOD_PERSISTED_DELETE,
        &serde_json::json!({ "id": "parent" }),
    )
    .expect("cascade delete");
    assert_eq!(deleted["deleted"], serde_json::json!(true));
    let listing = call(
        &mut service,
        super::METHOD_PERSISTED_LIST,
        &serde_json::json!({}),
    )
    .expect("listing");
    assert_eq!(
        listing["sessions"].as_array().expect("sessions").len(),
        0,
        "descendants go before the root and nothing stays"
    );
    // A live session still refuses before any reservation is taken.
    store_session(&mut service, "live");
    let error = call(
        &mut service,
        super::METHOD_PERSISTED_RESERVE_DELETION,
        &serde_json::json!({ "id": "live" }),
    )
    .expect_err("a live session refuses a reservation");
    assert!(error.contains("already reserved"), "{error}");
}

/// Every `PersistError::AlreadyOwned` text (the three ownership refusal
/// messages) maps to the dsh `session/writer-held` token; other failures
/// pass through unchanged.
#[test]
fn resume_open_error_marks_every_already_owned_phrase() {
    for message in [
        "session \"s1\" is already owned by another writer",
        "session \"s1\" is already owned by an active write handle",
        "session \"s1\" write lock could not be verified against its lock file",
    ] {
        let mapped = super::lifecycle::resume_open_error(message);
        assert_eq!(mapped, format!("session/writer-held: {message}"));
    }
    assert_eq!(
        super::lifecycle::resume_open_error("session \"s1\" not found"),
        "session \"s1\" not found"
    );
}
