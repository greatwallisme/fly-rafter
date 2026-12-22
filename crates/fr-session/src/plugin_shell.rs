//! The C-ABI dylib plugin shell (PRD 4.3): fr-session's artifact surface
//! over the dougong dynamic channel.
//!
//! Kernel-family edge: this module is the only `dougong-abi` consumer; the
//! rest of the crate stays a plain rlib. The shell owns the process-wide
//! vocabulary aggregate (PRD 7.1, 2026-10-23 Q34A ruling): plugins declare
//! their durable event types at activation time through the
//! declare-event-types method, and duplicate declarations fail closed as
//! assembly errors.
//!
//! The artifact provides one service (Q105′A): `session-persistence`
//! (selectors 0-1009; the store face's shell wiring is the Phase 18
//! assembler's Q44-B fabric-INIT work). Decision 51 moved the
//! `session-projections` face to its own activation
//! (fr-session-projections): this shell is a pure log plugin — no
//! outbound vtable use, so a null host still activates (the projection
//! relay's fold-call leg lives in the split artifact now). The sessions
//! root carries the baked-config judgment: `FR_SESSIONS_ROOT` wins, else
//! the Fly Rafter home (`FR_HOME`, else the OS home's `.fly-rafter`)
//! plus `sessions`, the dsh `dshHomePath('sessions')` equivalent. An
//! absent root is a fresh deployment (no stored logs), never a failure.
//!
//! The host serializes every foreign call per plugin instance, so the
//! vocabulary and registry need no locking (the same contract the ABI
//! export-table documentation gives `setup`/`call` interleaving).

use std::io::Write;
use std::path::PathBuf;
use std::sync::Arc;

use dougong_abi::{
    ABI_VERSION, HostExports, PluginExports, STATUS_CAPACITY, STATUS_FAILED, STATUS_OK, write_out,
};

use crate::vocabulary::EventVocabulary;

/// The provided-service name consumers inject (the dsh domain service
/// name; batch 2a renamed it from the crate name — every consumer already
/// required this spelling, and PRD 4.4 lists it). The service-face
/// constants live in the shell-free service module; the re-exports keep
/// this path stable.
pub use crate::service::{
    METHOD_DECLARE_EVENT_TYPES, METHOD_DECLARE_EVENT_TYPES_ENSURE, METHOD_DERIVE_MESSAGES,
    METHOD_DESCRIBE, METHOD_PERSISTED_COLD_APPEND, METHOD_PERSISTED_COLD_READ,
    METHOD_PERSISTED_DELETE, METHOD_PERSISTED_EXPORT_TEXT, METHOD_PERSISTED_LIST,
    METHOD_PERSISTED_REQUEST_HEADER, METHOD_REQUEST_CONTEXT, METHOD_REQUEST_HEADER,
    METHOD_SESSION_APPEND, METHOD_SESSION_CREATE, METHOD_SESSION_DISPOSE, METHOD_SESSION_DRAIN,
    METHOD_SESSION_FLUSH, METHOD_SESSION_FORK, METHOD_SESSION_FORK_SEED, METHOD_SESSION_READ,
    METHOD_SESSION_RESTORE, METHOD_SESSION_RESUME, METHOD_SURFACE_GENERATION, METHOD_SYSTEM_NODES,
    METHOD_TOOL_HISTORY, SERVICE_NAME,
};

/// The descriptor the loader consumes: both provided services over the
/// dynamic channel, no listeners in M1 (the store wiring is a later
/// slice).
const DESCRIPTOR: &[u8] = concat!(
    "{\"name\":\"fr-session\",\"version\":\"",
    env!("CARGO_PKG_VERSION"),
    "\",\"provide\":[\"session-persistence\"],",
    "\"inject\":[],\"listen\":{}}"
)
.as_bytes();

/// The dylib artifact's plugin name.
const PLUGIN_NAME: &str = "fr-session";

/// The shell state: the vocabulary aggregate and the persistence
/// service (decision 51: the projections registry moved to its own
/// activation).
pub struct ShellState {
    vocabulary: EventVocabulary,
    service: crate::service::SessionService,
}

impl std::fmt::Debug for ShellState {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ShellState")
            .field("vocabulary", &self.vocabulary)
            .finish_non_exhaustive()
    }
}

/// The parsed row config (the fr-session rail vocabulary): the optional
/// explicit session root. Omitted, null, or blank values fall back to
/// the baked environment chain (PRD 19.2 item 40).
struct RowConfig {
    root: Option<String>,
}

impl RowConfig {
    /// Parses the ABI v7 config bytes; absent or JSON `null` yields the
    /// empty row. Unknown keys are ignored (the fr-tools precedent: the
    /// assembly rail owns the closed-object gate).
    fn parse(bytes: &[u8]) -> Result<Self, String> {
        if bytes.is_empty() {
            return Ok(Self { root: None });
        }
        let value: serde_json::Value =
            serde_json::from_slice(bytes).map_err(|error| format!("fr-session config: {error}"))?;
        if value.is_null() {
            return Ok(Self { root: None });
        }
        let root = match value.get("root") {
            None | Some(serde_json::Value::Null) => None,
            Some(serde_json::Value::String(root)) => Some(root.clone()),
            Some(_) => return Err("fr-session config: root must be a string".to_owned()),
        };
        Ok(Self { root })
    }
}

impl ShellState {
    /// Assembles the state over the vocabulary and the persistence
    /// service; the baked environment chain resolves the sessions root.
    /// The shell makes no outbound calls (decision 51: pure log plugin),
    /// so there is no host vtable to copy and nothing to decline on.
    #[must_use]
    pub fn try_new() -> Option<Self> {
        Self::try_new_with_root(None)
    }

    /// Assembles the state over an explicit root override (the row
    /// `root` key); an absent or blank value keeps the baked chain.
    #[must_use]
    pub fn try_new_with_root(explicit_root: Option<&str>) -> Option<Self> {
        let vocabulary = EventVocabulary::core();
        // The session-persistence band rides the same assembled runtime the
        // rlib face tests drive: resolved root, core vocabulary, the wall
        // clock, and a stderr warn hook (2026-11-04 co-load wiring ruling).
        let clock: Arc<dyn Fn() -> i64 + Send + Sync> = Arc::new(|| {
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map_or(0, |elapsed| {
                    i64::try_from(elapsed.as_millis()).unwrap_or(i64::MAX)
                })
        });
        let warn: Arc<dyn Fn(String) + Send + Sync> = Arc::new(|message: String| {
            // The deployment warning sink: one diagnostic line per
            // refusal, never a control-flow path.
            let _ = writeln!(std::io::stderr(), "fr: session: {message}");
        });
        let root = resolve_sessions_root(explicit_root);
        let service =
            crate::service::SessionService::new(&root, vocabulary.clone(), clock, warn).ok()?;
        Some(Self {
            vocabulary,
            service,
        })
    }

    /// Assembles the state over explicit pieces (the vocabulary-face
    /// tests drive the shell without a host).
    ///
    /// # Panics
    ///
    /// Never in this constructor; the assembled runtime only fails later
    /// at its own calls.
    #[must_use]
    pub const fn with_parts(
        vocabulary: EventVocabulary,
        service: crate::service::SessionService,
    ) -> Self {
        Self {
            vocabulary,
            service,
        }
    }

    /// The service face behind the shell state (the teardown arm's
    /// aggregate dispose entry).
    pub const fn service_mut(&mut self) -> &mut crate::service::SessionService {
        &mut self.service
    }
}

/// Resolves the sessions root: an explicit row value wins, otherwise the
/// baked environment chain applies (PRD 19.2 item 40).
fn resolve_sessions_root(explicit_root: Option<&str>) -> PathBuf {
    resolve_sessions_root_from(
        explicit_root,
        fr_config::process::var("FR_SESSIONS_ROOT").ok().as_deref(),
        fr_config::process::var("FR_HOME").ok().as_deref(),
        fr_config::process::var("HOME").ok().as_deref(),
    )
}

/// The pure form of the root resolution: a blank explicit value counts
/// as absent (the `FR_HOME` blank-unset judgment), then `FR_SESSIONS_ROOT`
/// wins, else the Fly Rafter home plus `sessions`.
fn resolve_sessions_root_from(
    explicit_root: Option<&str>,
    sessions_root: Option<&str>,
    home: Option<&str>,
    os_home: Option<&str>,
) -> PathBuf {
    if let Some(root) = explicit_root.filter(|root| !root.trim().is_empty()) {
        return PathBuf::from(root);
    }
    baked_sessions_root_from(sessions_root, home, os_home)
}

/// The pure form of the baked root (dsh `dshHomePath('sessions')`: the
/// configured home plus the `sessions` segment; an unresolvable home
/// degrades to the relative default, whose reads find no logs).
#[must_use]
pub fn baked_sessions_root_from(
    sessions_root: Option<&str>,
    home: Option<&str>,
    os_home: Option<&str>,
) -> PathBuf {
    if let Some(root) = sessions_root {
        return PathBuf::from(root);
    }
    let base = match (home, os_home) {
        (Some(home), _) => PathBuf::from(home),
        (None, Some(os_home)) => PathBuf::from(os_home).join(".fly-rafter"),
        (None, None) => PathBuf::from(".fly-rafter"),
    };
    base.join("sessions")
}

/// Serves one method invocation against the shell state: a pure
/// (JSON-in, JSON-out) function so the shell surface stays testable.
///
/// # Errors
///
/// Returns the failure text the host surfaces as `STATUS_FAILED`.
pub fn dispatch(method: u32, payload: &[u8], state: &mut ShellState) -> Result<Vec<u8>, String> {
    match method {
        METHOD_DECLARE_EVENT_TYPES => {
            let request: serde_json::Value = serde_json::from_slice(payload)
                .map_err(|error| format!("declare payload must be JSON: {error}"))?;
            let types: Vec<String> = serde_json::from_value(
                request
                    .get("types")
                    .cloned()
                    .ok_or_else(|| "declare payload requires a types array".to_owned())?,
            )
            .map_err(|error| format!("declare types must be an array of strings: {error}"))?;
            // The read-path gate consumes the service's shared vocabulary
            // (the backend's decode admission), so the declaration must
            // land there — the shell's own aggregate view is updated in
            // lockstep and stays the test-visible face.
            state.service.declare_types(&types)?;
            state
                .vocabulary
                .declare(&types)
                .map_err(|error| error.to_string())?;
            Ok(
                serde_json::to_vec(&serde_json::json!({ "declared": types.len() }))
                    .unwrap_or_default(),
            )
        }
        METHOD_DECLARE_EVENT_TYPES_ENSURE => {
            let request: serde_json::Value = serde_json::from_slice(payload)
                .map_err(|error| format!("declare payload must be JSON: {error}"))?;
            let types: Vec<String> = serde_json::from_value(
                request
                    .get("types")
                    .cloned()
                    .ok_or_else(|| "declare payload requires a types array".to_owned())?,
            )
            .map_err(|error| format!("declare types must be an array of strings: {error}"))?;
            // The idempotent re-activation face: known names are skipped on
            // both the service backend and the shell's aggregate view, so a
            // redundant activation declare never surfaces as a failed
            // require (the fiber-realm parent/child pair is the consumer).
            let fresh: Vec<String> = types
                .iter()
                .filter(|name| !state.vocabulary.knows(name))
                .cloned()
                .collect();
            state.service.ensure_event_types(&types)?;
            state
                .vocabulary
                .declare(&fresh)
                .map_err(|error| error.to_string())?;
            Ok(
                serde_json::to_vec(&serde_json::json!({ "declared": fresh.len() }))
                    .unwrap_or_default(),
            )
        }
        METHOD_DESCRIBE => Ok(serde_json::to_vec(&serde_json::json!({
            "name": SERVICE_NAME,
            "formatVersion": crate::persist::SESSION_FORMAT_VERSION,
            "knownTypes": state.vocabulary.known_count(),
        }))
        .unwrap_or_default()),
        // The session-persistence band (create/append/flush/fork/resume/
        // restore/dispose/drain/read/request-header + the persisted
        // list/cold read faces) routes to the assembled service runtime.
        // This list is the dylib's own admission gate: a selector absent
        // here never reaches the service dispatch, however the service
        // implements it.
        METHOD_SESSION_CREATE
        | METHOD_SESSION_APPEND
        | METHOD_SESSION_FLUSH
        | METHOD_SESSION_FORK
        | METHOD_SESSION_FORK_SEED
        | METHOD_SESSION_RESUME
        | METHOD_SESSION_RESTORE
        | METHOD_SESSION_DISPOSE
        | METHOD_SESSION_DRAIN
        | METHOD_SESSION_READ
        | METHOD_REQUEST_HEADER
        | METHOD_TOOL_HISTORY
        | METHOD_SURFACE_GENERATION
        | METHOD_DERIVE_MESSAGES
        | METHOD_REQUEST_CONTEXT
        | METHOD_SYSTEM_NODES
        | METHOD_PERSISTED_LIST
        | METHOD_PERSISTED_DELETE
        | METHOD_PERSISTED_COLD_READ
        | METHOD_PERSISTED_COLD_APPEND
        | METHOD_PERSISTED_REQUEST_HEADER
        | METHOD_PERSISTED_EXPORT_TEXT => {
            crate::service::dispatch(method, payload, &mut state.service)
        }
        // Decision 51: the 1000+ projections band moved to the
        // fr-session-projections artifact; every selector this artifact
        // does not serve is a persistence-band refusal.
        other => Err(format!("unknown session-persistence method {other}")),
    }
}

unsafe extern "C" fn plugin_name(out: *mut u8, cap: usize, len: *mut usize) -> i32 {
    // SAFETY: the host guarantees a `cap`-sized out-buffer and a writable
    // `len` slot (export-table contract).
    if unsafe { write_out(PLUGIN_NAME.as_bytes(), out, cap, len) } {
        STATUS_OK
    } else {
        STATUS_CAPACITY
    }
}

unsafe extern "C" fn descriptor(out: *mut u8, cap: usize, len: *mut usize) -> i32 {
    // SAFETY: same host buffer contract as `plugin_name`.
    if unsafe { write_out(DESCRIPTOR, out, cap, len) } {
        STATUS_OK
    } else {
        STATUS_CAPACITY
    }
}

// The host hands the outbound `HostExports` vtable at `setup`; this shell
// makes no outbound calls (decision 51: pure log plugin), so the pointer
// is neither copied nor dereferenced.
unsafe extern "C" fn setup(
    _host: *const HostExports,
    config: *const u8,
    config_len: usize,
) -> *mut std::os::raw::c_void {
    let config_bytes: &[u8] = if config.is_null() {
        b"null"
    } else {
        // SAFETY: the activation contract keeps `config` readable for
        // this call; absent config arrives as null (the fr-ptc judgment).
        unsafe { fr_host_link::read_host_slice(config, config_len) }
    };
    let Ok(config_value) = serde_json::from_slice::<serde_json::Value>(config_bytes) else {
        return std::ptr::null_mut();
    };
    if fr_schema::validate_plugin_config("fr-session", &config_value).is_err() {
        return std::ptr::null_mut();
    }
    let Ok(row) = RowConfig::parse(config_bytes) else {
        // A malformed row config declines activation fail-closed.
        return std::ptr::null_mut();
    };
    let Some(state) = ShellState::try_new_with_root(row.root.as_deref()) else {
        return std::ptr::null_mut();
    };
    Box::into_raw(Box::new(state)).cast::<std::ffi::c_void>()
}

unsafe extern "C" fn call(
    handle: *mut std::os::raw::c_void,
    method: u32,
    in_data: *const u8,
    in_len: usize,
    out: *mut u8,
    cap: usize,
    out_len: *mut usize,
) -> i32 {
    if handle.is_null() {
        return STATUS_FAILED;
    }
    // SAFETY: the host passes back a handle previously returned by `setup`
    // and not yet released via `teardown`.
    let state = unsafe { &mut *(handle.cast::<ShellState>()) };
    // The host contract delivers `in_data` valid for `in_len` readable
    // bytes; an empty payload arrives as null/0 and never dereferences the
    // pointer, which `from_raw_parts` requires non-null even for a
    // zero-length slice.
    let payload: &[u8] = if in_len == 0 || in_data.is_null() {
        &[]
    } else {
        // SAFETY: `in_len` is nonzero and `in_data` non-null here, valid for
        // `in_len` readable bytes per the host contract.
        unsafe { fr_host_link::read_host_slice(in_data, in_len) }
    };
    let reply = match dispatch(method, payload, state) {
        Ok(reply) => reply,
        Err(message) => {
            let body = serde_json::json!({ "error": message }).to_string();
            // SAFETY: host buffer contract.
            let _ = unsafe { write_out(body.as_bytes(), out, cap, out_len) };
            return STATUS_FAILED;
        }
    };
    // SAFETY: host buffer contract.
    if unsafe { write_out(&reply, out, cap, out_len) } {
        STATUS_OK
    } else {
        STATUS_CAPACITY
    }
}

const unsafe extern "C" fn on_event(
    _handle: *mut std::os::raw::c_void,
    _event: u32,
    _mode: u32,
    _in_data: *const u8,
    _in_len: usize,
    _next_available: u32,
    _out: *mut u8,
    _cap: usize,
    _out_len: *mut usize,
) -> i32 {
    // No listeners are declared in M1; the descriptor's listen map stays
    // empty, so the host never routes events here.
    STATUS_FAILED
}

const unsafe extern "C" fn on_next(
    _handle: *mut std::os::raw::c_void,
    _event: u32,
    _chain_status: i32,
    _data: *const u8,
    _len: usize,
    _out: *mut u8,
    _cap: usize,
    _out_len: *mut usize,
) -> i32 {
    STATUS_FAILED
}

unsafe extern "C" fn teardown(handle: *mut std::os::raw::c_void) {
    if handle.is_null() {
        return;
    }
    // SAFETY: the handle was produced by `setup` and torn down exactly once.
    let mut state = unsafe { Box::from_raw(handle.cast::<ShellState>()) };
    // Retire every live session before the state drops: the store entries
    // and their write leases otherwise die with the process, and a close
    // failure would lose the aggregate report the dsh install teardown
    // collects. A failure has no live consumer left at this point; the
    // warn sink carries it.
    if let Err(error) = state.service_mut().dispose_all() {
        let _ = writeln!(std::io::stderr(), "fr: session: teardown: {error}");
    }
    drop(state);
}

/// Export table for the fr-session dylib artifact; the host resolves this
/// symbol by name at load time.
#[unsafe(no_mangle)]
pub static DOUGONG_PLUGIN_EXPORTS: PluginExports = PluginExports {
    abi_version: ABI_VERSION,
    name: plugin_name,
    descriptor,
    setup,
    call,
    on_event,
    on_next,
    teardown,
};

#[cfg(test)]
mod tests {
    use super::{
        DESCRIPTOR, METHOD_DECLARE_EVENT_TYPES, METHOD_DECLARE_EVENT_TYPES_ENSURE, METHOD_DESCRIBE,
        METHOD_PERSISTED_REQUEST_HEADER, METHOD_SESSION_DISPOSE, RowConfig, ShellState,
        baked_sessions_root_from, dispatch, resolve_sessions_root_from,
    };
    use crate::vocabulary::EventVocabulary;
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
        assert_eq!(reply["knownTypes"], 14);
    }

    #[test]
    fn descriptor_declares_the_persistence_service_only() {
        let parsed: Value = serde_json::from_slice(DESCRIPTOR).expect("descriptor is JSON");
        assert_eq!(
            parsed["provide"],
            serde_json::json!(["session-persistence"])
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
}

// Rust guideline compliant 2026-10-29
