use super::{
    DESCRIPTOR, METHOD_DECLARE_EVENT_TYPES, METHOD_DECLARE_EVENT_TYPES_ENSURE, METHOD_DESCRIBE,
    METHOD_PERSISTED_REQUEST_HEADER, METHOD_SESSION_DISPOSE, RowConfig, ShellState,
    baked_sessions_root_from, dispatch, resolve_sessions_root_from,
};
use fr_session::vocabulary::EventVocabulary;
use fr_session_data_persisted::backend::{BackendKind, RecoveryMode};
use fr_session_data_persisted::persist::JsonlCompression;
use serde_json::Value;
use std::path::PathBuf;
use std::sync::Arc;

/// A scratch root that removes itself on drop — panic paths included
/// (temp-dir hygiene is the test's own duty).
struct ShellRoot(std::path::PathBuf);

impl ShellRoot {
    fn path(&self) -> &std::path::Path {
        &self.0
    }
}

impl Drop for ShellRoot {
    fn drop(&mut self) {
        let _ignored = std::fs::remove_dir_all(&self.0);
    }
}

fn shell_state() -> (ShellRoot, ShellState) {
    static COUNTER: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let root = ShellRoot(std::env::temp_dir().join(format!(
        "fr-session-shell-{}-{}",
        std::process::id(),
        COUNTER.fetch_add(1, std::sync::atomic::Ordering::Relaxed),
    )));
    std::fs::create_dir_all(root.path()).expect("test sessions root");
    let clock: Arc<dyn Fn() -> i64 + Send + Sync> = Arc::new(|| 0);
    let warn: Arc<dyn Fn(String) + Send + Sync> = Arc::new(|_| {});
    let service =
        crate::service::SessionService::new(root.path(), EventVocabulary::core(), clock, warn)
            .expect("test service");
    (
        root,
        ShellState::with_parts(EventVocabulary::core(), service),
    )
}

#[test]
fn declare_accepts_new_types_and_refuses_duplicates() {
    let (_root, mut state) = shell_state();
    let payload = serde_json::json!({ "types": ["compaction/start", "compaction/end"] });
    let reply = dispatch(
        METHOD_DECLARE_EVENT_TYPES,
        payload.to_string().as_bytes(),
        &mut state,
    )
    .expect("first declare");
    let reply: Value = serde_json::from_slice(&reply).expect("json");
    assert_eq!(reply, serde_json::json!({ "declared": 2 }));

    let duplicate = serde_json::json!({ "types": ["compaction/start"] });
    let error = dispatch(
        METHOD_DECLARE_EVENT_TYPES,
        duplicate.to_string().as_bytes(),
        &mut state,
    )
    .expect_err("duplicate");
    assert_eq!(
        error,
        "session event type \"compaction/start\" is already declared"
    );
}

/// The idempotent ensure face: already-known types are skipped (the
/// re-activation channel — a redundant activation declare never
/// surfaces as a failed require), unknown types land, and the strict
/// declare's refusal face stays unchanged.
#[test]
fn ensure_declare_skips_known_types_and_lands_fresh_ones() {
    let (_root, mut state) = shell_state();
    let fresh = serde_json::json!({ "types": ["compaction/start"] });
    dispatch(
        METHOD_DECLARE_EVENT_TYPES,
        fresh.to_string().as_bytes(),
        &mut state,
    )
    .expect("strict declare first");

    let again = serde_json::json!({ "types": ["compaction/start", "compaction/end"] });
    let reply = dispatch(
        METHOD_DECLARE_EVENT_TYPES_ENSURE,
        again.to_string().as_bytes(),
        &mut state,
    )
    .expect("ensure skips the known type");
    let reply: Value = serde_json::from_slice(&reply).expect("json");
    assert_eq!(reply, serde_json::json!({ "declared": 1 }));
    assert!(state.vocabulary.knows("compaction/end"));

    let strict_still_refuses = serde_json::json!({ "types": ["compaction/end"] });
    let error = dispatch(
        METHOD_DECLARE_EVENT_TYPES,
        strict_still_refuses.to_string().as_bytes(),
        &mut state,
    )
    .expect_err("the strict face still refuses duplicates");
    assert!(error.contains("already declared"));
}

#[test]
fn describe_reports_the_shell_metadata() {
    let (_root, mut state) = shell_state();
    let reply = dispatch(METHOD_DESCRIBE, b"{}", &mut state).expect("describe");
    let reply: Value = serde_json::from_slice(&reply).expect("json");
    assert_eq!(reply["name"], "session-persistence");
    assert_eq!(reply["formatVersion"], 4);
    // The dsh core vocabulary: the 14 v4 types plus `environment/change`
    // (dsh 0.4.0-rc.1 `known-event-types.ts:39`).
    assert_eq!(reply["knownTypes"], 15);
}

#[test]
fn descriptor_declares_the_persistence_service_only() {
    let parsed: Value = serde_json::from_slice(DESCRIPTOR).expect("descriptor is JSON");
    assert_eq!(
        parsed["provide"],
        serde_json::json!(["session-persistence", "session-data"])
    );
    assert_eq!(parsed["inject"], serde_json::json!([]));
}

/// The M3 resume face routes through the dylib shell: the selector sits
/// in the persistence band (1009) and must reach the assembled service
/// runtime instead of the projections fallback (the 2026-11-10
/// fr-acp wiring finding).
#[test]
fn the_persisted_request_header_face_routes_through_the_shell() {
    let (_root, mut state) = shell_state();
    let reply = dispatch(
        METHOD_PERSISTED_REQUEST_HEADER,
        br#"{"id":"absent"}"#,
        &mut state,
    )
    .expect("the resume route face routes");
    let reply: Value = serde_json::from_slice(&reply).expect("json");
    assert_eq!(reply, serde_json::json!({}));
}

/// The dispose face routes through the dylib shell: the selector sits
/// in the persistence band and must reach the assembled service
/// runtime. The dylib keeps its own admission list, so a selector the
/// service implements but the shell omits never becomes reachable — the
/// 2026-11-16 ACP `session/close` finding.
#[test]
fn the_dispose_face_routes_through_the_shell() {
    let (_root, mut state) = shell_state();
    let reply = dispatch(METHOD_SESSION_DISPOSE, br#"{"id":"absent"}"#, &mut state)
        .expect("the dispose route face routes");
    let reply: Value = serde_json::from_slice(&reply).expect("json");
    assert_eq!(
        reply,
        serde_json::json!({ "disposed": false }),
        "an unknown id answers the no-op shape instead of the unknown-method refusal"
    );
}

#[test]
fn unknown_methods_fail_per_band() {
    let (_root, mut state) = shell_state();
    assert_eq!(
        dispatch(99, b"{}", &mut state).expect_err("persistence band"),
        "unknown session-persistence method 99"
    );
    assert_eq!(
        dispatch(1501, b"{}", &mut state).expect_err("retired projections band"),
        "unknown session-persistence method 1501"
    );
}

#[test]
fn baked_root_follows_the_home_expression() {
    assert_eq!(
        baked_sessions_root_from(Some("/srv/sessions"), None, None),
        PathBuf::from("/srv/sessions")
    );
    assert_eq!(
        baked_sessions_root_from(None, Some("/x/fr-home"), None),
        PathBuf::from("/x/fr-home/sessions")
    );
    assert_eq!(
        baked_sessions_root_from(None, None, Some("/u/home")),
        PathBuf::from("/u/home/.fly-rafter/sessions")
    );
    assert_eq!(
        baked_sessions_root_from(None, None, None),
        PathBuf::from(".fly-rafter/sessions")
    );
}

#[test]
fn sessions_root_prefers_explicit_and_falls_back() {
    assert_eq!(
        resolve_sessions_root_from(
            Some("/srv/explicit"),
            Some("/srv/env"),
            Some("/x/home"),
            Some("/u")
        ),
        PathBuf::from("/srv/explicit")
    );
    assert_eq!(
        resolve_sessions_root_from(Some("   "), Some("/srv/env"), None, None),
        PathBuf::from("/srv/env"),
        "a blank explicit value counts as absent"
    );
    assert_eq!(
        resolve_sessions_root_from(None, None, Some("/x/fr-home"), Some("/u")),
        PathBuf::from("/x/fr-home/sessions")
    );
}

#[test]
fn session_row_config_parses_root() {
    for bytes in [b"".as_slice(), b"null".as_slice(), b"{}".as_slice()] {
        assert_eq!(RowConfig::parse(bytes).expect("absent root").root, None);
    }
    let row = RowConfig::parse(br#"{"root":"/srv/sessions"}"#).expect("explicit root");
    assert_eq!(row.root.as_deref(), Some("/srv/sessions"));
    assert!(
        RowConfig::parse(br#"{"root":7}"#).is_err(),
        "non-string roots refuse"
    );
    // Unknown keys ride the assembly rail's closed-object gate.
    assert_eq!(
        RowConfig::parse(br#"{"list-concurrency":4}"#)
            .expect("unknown key")
            .root,
        None
    );
}

#[test]
fn session_row_config_parses_backend_and_sqlite_settings() {
    let defaults = RowConfig::parse(b"{}").expect("defaults");
    assert_eq!(defaults.backend, BackendKind::Zstd);
    assert_eq!(defaults.compression, JsonlCompression::Zstd);
    assert_eq!(defaults.list_concurrency, 3);
    assert_eq!(defaults.sqlite.busy_timeout_ms, 5_000);
    assert_eq!(defaults.sqlite.recovery, RecoveryMode::Replace);
    assert_eq!(defaults.sqlite.cold_after_days, 30);
    assert_eq!(defaults.sqlite.compression, JsonlCompression::Zstd);
    assert_eq!(defaults.sqlite.list_concurrency, 3);

    let row = RowConfig::parse(
        br#"{"backend":"sqlite","compression":"none","list-concurrency":2,"sqlite":{"busy-timeout-ms":1000,"recovery":"report","cold-after-days":0,"compression":"zstd","list-concurrency":4}}"#,
    )
    .expect("sqlite row");
    assert_eq!(row.backend, BackendKind::Sqlite);
    assert_eq!(row.compression, JsonlCompression::None);
    assert_eq!(row.list_concurrency, 2);
    assert_eq!(row.sqlite.busy_timeout_ms, 1_000);
    assert_eq!(row.sqlite.recovery, RecoveryMode::Report);
    assert_eq!(row.sqlite.cold_after_days, 0);
    assert_eq!(row.sqlite.compression, JsonlCompression::Zstd);
    assert_eq!(row.sqlite.list_concurrency, 4);
    let config = row.backend_config();
    assert_eq!(config.backend, BackendKind::Sqlite);
    assert_eq!(config.sqlite.recovery, RecoveryMode::Report);

    // Omitted sqlite encoding/concurrency keep their own defaults.
    let independent = RowConfig::parse(
        br#"{"backend":"sqlite","compression":"none","list-concurrency":5,"sqlite":{}}"#,
    )
    .expect("independent sqlite");
    assert_eq!(independent.sqlite.compression, JsonlCompression::Zstd);
    assert_eq!(independent.sqlite.list_concurrency, 3);

    for invalid in [
        br#"{"backend":"turso"}"#.as_slice(),
        br#"{"compression":"gzip"}"#.as_slice(),
        br#"{"list-concurrency":0}"#.as_slice(),
        br#"{"sqlite":7}"#.as_slice(),
        br#"{"sqlite":{"busy-timeout-ms":-1}}"#.as_slice(),
        br#"{"sqlite":{"recovery":"ignore"}}"#.as_slice(),
        br#"{"sqlite":{"cold-after-days":40000}}"#.as_slice(),
        br#"{"sqlite":{"compression":"gzip"}}"#.as_slice(),
        br#"{"sqlite":{"list-concurrency":0}}"#.as_slice(),
    ] {
        assert!(
            RowConfig::parse(invalid).is_err(),
            "invalid config accepted: {}",
            String::from_utf8_lossy(invalid)
        );
    }
}

/// One temp directory removed on drop (the backend-test pattern).
struct TempRoot(PathBuf);

impl TempRoot {
    fn new(tag: &str) -> Self {
        let dir = std::env::temp_dir().join(format!(
            "fr-session-shell-{tag}-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map_or(0, |duration| duration.as_nanos())
        ));
        let _ignored = std::fs::remove_dir_all(&dir);
        Self(dir)
    }

    fn path(&self) -> &std::path::Path {
        &self.0
    }
}

impl Drop for TempRoot {
    fn drop(&mut self) {
        let _ignored = std::fs::remove_dir_all(&self.0);
    }
}

/// The activation body re-validates the row against the linked
/// fr-schema copy (PRD 6.3 dual-side validation): a foreign key the
/// plugin's own reader ignores still declines the activation. The
/// shell makes no outbound calls (decision 51), so a null host is
/// enough to drive `setup`.
#[test]
fn activation_revalidation_refuses_foreign_keys() {
    let foreign = br#"{"root":"/srv","foreign":1}"#;
    // SAFETY: setup reads only the config bytes for this call.
    let state = unsafe { super::setup(std::ptr::null(), foreign.as_ptr(), foreign.len()) };
    assert!(
        state.is_null(),
        "the linked rail refuses the foreign key before activation"
    );

    let root = TempRoot::new("activation");
    let valid = serde_json::json!({"root": root.path().to_string_lossy()});
    let bytes = serde_json::to_vec(&valid).expect("config bytes");
    // SAFETY: setup reads only the config bytes for this call.
    let state = unsafe { super::setup(std::ptr::null(), bytes.as_ptr(), bytes.len()) };
    assert!(!state.is_null(), "the valid row activates");
    // SAFETY: the handle came from the setup call above and is
    // torn down exactly once.
    unsafe { super::teardown(state) };
}

#[test]
fn a_null_host_still_activates_the_pure_log_plugin() {
    assert!(
        ShellState::try_new().is_some(),
        "decision 51: the shell makes no outbound calls, so no vtable is needed"
    );
}

#[test]
fn malformed_declare_payloads_fail_with_text() {
    let (_root, mut state) = shell_state();
    assert!(
        dispatch(METHOD_DECLARE_EVENT_TYPES, b"not json", &mut state)
            .expect_err("bad json")
            .contains("declare payload must be JSON")
    );
}
