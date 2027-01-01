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

use fr_session::vocabulary::EventVocabulary;
use fr_session_data_persisted::backend::{
    BackendConfig, BackendKind, RecoveryMode, SqliteSettings,
};
use fr_session_data_persisted::persist::JsonlCompression;

/// The provided-service name consumers inject (the dsh domain service
/// name; batch 2a renamed it from the crate name — every consumer already
/// required this spelling, and PRD 4.4 lists it). The service-face
/// constants live in the shell-free service module; the re-exports keep
/// this path stable.
pub use crate::service::{
    METHOD_DECLARE_EVENT_TYPES, METHOD_DECLARE_EVENT_TYPES_ENSURE, METHOD_DERIVE_MESSAGES,
    METHOD_DESCRIBE, METHOD_PERSISTED_CAPABILITIES, METHOD_PERSISTED_COLD_APPEND,
    METHOD_PERSISTED_COLD_READ, METHOD_PERSISTED_DELETE, METHOD_PERSISTED_EXPORT_TEXT,
    METHOD_PERSISTED_IDENTITY, METHOD_PERSISTED_LIST, METHOD_PERSISTED_REQUEST_HEADER,
    METHOD_PERSISTED_RESERVATION_DELETE, METHOD_PERSISTED_RESERVATION_RELEASE,
    METHOD_PERSISTED_RESERVE_DELETION, METHOD_PERSISTED_STAT, METHOD_REQUEST_CONTEXT,
    METHOD_REQUEST_HEADER, METHOD_SESSION_APPEND, METHOD_SESSION_CREATE, METHOD_SESSION_DISPOSE,
    METHOD_SESSION_DRAIN, METHOD_SESSION_FLUSH, METHOD_SESSION_FORK, METHOD_SESSION_FORK_SEED,
    METHOD_SESSION_READ, METHOD_SESSION_RESTORE, METHOD_SESSION_RESUME, METHOD_SURFACE_GENERATION,
    METHOD_SYSTEM_NODES, METHOD_TOOL_HISTORY, SERVICE_NAME,
};

/// The descriptor the loader consumes: both provided services over the
/// dynamic channel, no listeners in M1 (the store wiring is a later
/// slice).
const DESCRIPTOR: &[u8] = concat!(
    "{\"name\":\"fr-session-store\",\"version\":\"",
    env!("CARGO_PKG_VERSION"),
    "\",\"provide\":[\"session-persistence\",\"session-data\"],",
    "\"inject\":[],\"listen\":{}}"
)
.as_bytes();

/// The dylib artifact's plugin name.
const PLUGIN_NAME: &str = "fr-session-store";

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
/// explicit session root and the persistence backend selection. Omitted,
/// null, or blank values fall back to the baked environment chain (PRD
/// 19.2 item 40).
struct RowConfig {
    root: Option<String>,
    backend: BackendKind,
    compression: JsonlCompression,
    list_concurrency: usize,
    sqlite: SqliteSettings,
}

impl RowConfig {
    /// Parses the ABI v7 config bytes; absent or JSON `null` yields the
    /// empty row. Unknown keys are ignored (the fr-tools precedent: the
    /// assembly rail owns the closed-object gate).
    fn parse(bytes: &[u8]) -> Result<Self, String> {
        let default = Self {
            root: None,
            backend: BackendKind::Zstd,
            compression: JsonlCompression::Zstd,
            list_concurrency: 3,
            sqlite: SqliteSettings::default(),
        };
        if bytes.is_empty() {
            return Ok(default);
        }
        let value: serde_json::Value =
            serde_json::from_slice(bytes).map_err(|error| format!("fr-session config: {error}"))?;
        if value.is_null() {
            return Ok(default);
        }
        let root = match value.get("root") {
            None | Some(serde_json::Value::Null) => None,
            Some(serde_json::Value::String(root)) => Some(root.clone()),
            Some(_) => return Err("fr-session config: root must be a string".to_owned()),
        };
        let backend = match value.get("backend") {
            None | Some(serde_json::Value::Null) => BackendKind::Zstd,
            Some(serde_json::Value::String(name)) if name == "zstd" => BackendKind::Zstd,
            Some(serde_json::Value::String(name)) if name == "sqlite" => BackendKind::Sqlite,
            Some(_) => {
                return Err("fr-session config: backend must be \"zstd\" or \"sqlite\"".to_owned());
            }
        };
        let compression = parse_compression(value.get("compression"), JsonlCompression::Zstd)?;
        let list_concurrency =
            parse_positive_usize(value.get("list-concurrency"), 3, "list-concurrency")?;
        let mut sqlite = SqliteSettings::default();
        if let Some(sqlite_value) = value.get("sqlite")
            && !sqlite_value.is_null()
        {
            let object = sqlite_value
                .as_object()
                .ok_or_else(|| "fr-session config: sqlite must be an object".to_owned())?;
            if let Some(value) = object.get("busy-timeout-ms") {
                sqlite.busy_timeout_ms =
                    parse_non_negative_u64(value, 5_000, "sqlite.busy-timeout-ms")?;
            }
            if let Some(value) = object.get("recovery") {
                sqlite.recovery = match value {
                    serde_json::Value::Null => RecoveryMode::Replace,
                    serde_json::Value::String(name) if name == "replace" => RecoveryMode::Replace,
                    serde_json::Value::String(name) if name == "report" => RecoveryMode::Report,
                    _ => {
                        return Err(
                            "fr-session config: sqlite.recovery must be \"replace\" or \"report\""
                                .to_owned(),
                        );
                    }
                };
            }
            if let Some(value) = object.get("cold-after-days") {
                let days = parse_non_negative_u64(value, 30, "sqlite.cold-after-days")?;
                sqlite.cold_after_days = u32::try_from(days).map_err(|_error| {
                    "fr-session config: sqlite.cold-after-days must be at most 36500".to_owned()
                })?;
                if sqlite.cold_after_days > 36_500 {
                    return Err(
                        "fr-session config: sqlite.cold-after-days must be at most 36500"
                            .to_owned(),
                    );
                }
            }
            if let Some(value) = object.get("compression") {
                sqlite.compression = parse_compression(Some(value), sqlite.compression)?;
            }
            if let Some(value) = object.get("list-concurrency") {
                sqlite.list_concurrency = parse_positive_usize(
                    Some(value),
                    sqlite.list_concurrency,
                    "sqlite.list-concurrency",
                )?;
            }
        }
        Ok(Self {
            root,
            backend,
            compression,
            list_concurrency,
            sqlite,
        })
    }

    const fn backend_config(&self) -> BackendConfig {
        BackendConfig {
            backend: self.backend,
            compression: self.compression,
            list_concurrency: self.list_concurrency,
            sqlite: self.sqlite,
        }
    }
}

fn parse_compression(
    value: Option<&serde_json::Value>,
    default: JsonlCompression,
) -> Result<JsonlCompression, String> {
    match value {
        None | Some(serde_json::Value::Null) => Ok(default),
        Some(serde_json::Value::String(name)) if name == "zstd" => Ok(JsonlCompression::Zstd),
        Some(serde_json::Value::String(name)) if name == "none" => Ok(JsonlCompression::None),
        Some(_) => Err("fr-session config: compression must be \"zstd\" or \"none\"".to_owned()),
    }
}

fn parse_positive_usize(
    value: Option<&serde_json::Value>,
    default: usize,
    name: &str,
) -> Result<usize, String> {
    match value {
        None | Some(serde_json::Value::Null) => Ok(default),
        Some(serde_json::Value::Number(number)) => {
            let value = number
                .as_u64()
                .filter(|value| *value >= 1)
                .ok_or_else(|| format!("fr-session config: {name} must be a positive integer"))?;
            usize::try_from(value)
                .map_err(|_error| format!("fr-session config: {name} is out of range"))
        }
        Some(_) => Err(format!(
            "fr-session config: {name} must be a positive integer"
        )),
    }
}

fn parse_non_negative_u64(
    value: &serde_json::Value,
    default: u64,
    name: &str,
) -> Result<u64, String> {
    match value {
        serde_json::Value::Null => Ok(default),
        serde_json::Value::Number(number) => number
            .as_u64()
            .ok_or_else(|| format!("fr-session config: {name} must be a non-negative integer")),
        _ => Err(format!(
            "fr-session config: {name} must be a non-negative integer"
        )),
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
        Self::try_new_with_config(explicit_root, &BackendConfig::default())
    }

    /// Assembles the state over an explicit root and backend config.
    #[must_use]
    pub fn try_new_with_config(
        explicit_root: Option<&str>,
        config: &BackendConfig,
    ) -> Option<Self> {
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
        let service = crate::service::SessionService::new_with_config(
            &root,
            vocabulary.clone(),
            clock,
            warn,
            config,
        )
        .ok()?;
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
            "formatVersion": fr_session_data_persisted::persist::SESSION_FORMAT_VERSION,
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
        | METHOD_PERSISTED_STAT
        | METHOD_PERSISTED_IDENTITY
        | METHOD_PERSISTED_DELETE
        | METHOD_PERSISTED_CAPABILITIES
        | METHOD_PERSISTED_RESERVE_DELETION
        | METHOD_PERSISTED_RESERVATION_DELETE
        | METHOD_PERSISTED_RESERVATION_RELEASE
        | METHOD_PERSISTED_COLD_READ
        | METHOD_PERSISTED_COLD_APPEND
        | METHOD_PERSISTED_REQUEST_HEADER
        | METHOD_PERSISTED_EXPORT_TEXT => {
            crate::service::dispatch(method, payload, &mut state.service)
        }
        // The `session-data` service face (the disjoint 2000+ band): the
        // State Map and data service methods.
        2000..=2009 => state.service.dispatch_data(method, payload),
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
    if fr_schema::validate_plugin_config("fr-session-store", &config_value).is_err() {
        return std::ptr::null_mut();
    }
    let Ok(row) = RowConfig::parse(config_bytes) else {
        // A malformed row config declines activation fail-closed.
        return std::ptr::null_mut();
    };
    let Some(state) = ShellState::try_new_with_config(row.root.as_deref(), &row.backend_config())
    else {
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
mod tests;

// Rust guideline compliant 2026-10-29
