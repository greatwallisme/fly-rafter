// Rust guideline compliant 2026-11-10
//! The dylib plugin shell for the runtime MCP mount manager
//! (2026-11-10 Q11A).
//!
//! It carries the descriptor, the `mcp` service dispatch (mount/unmount),
//! the two routing listeners, and the teardown that disposes every
//! session's connections before the copied vtable dies.
//!
//! Unlike the per-server connection plugin (one loader row, one
//! connection), this single instance owns a map of session-scoped
//! connections and routes each hub frame by (server, session).

use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use dougong_abi::{HostExports, STATUS_CAPACITY, STATUS_FAILED, STATUS_OK, write_out};
use fr_mcp_core::config::{
    ResolvedReconnectPolicy, ServerConfig, resolve_reconnect_policy, validate_server_name,
};
use fr_mcp_core::connection::{ConnSeams, Connection};
use fr_mcp_core::wire_seams::WireSeams;
use serde_json::{Value, json};

use crate::wire::{
    LISTEN_ID_RESOURCES_REQUEST, LISTEN_ID_TOOLS_ROUTE, METHOD_DESCRIBE, METHOD_MOUNT,
    METHOD_UNMOUNT, PLUGIN_NAME, SERVICE_NAME,
};

/// The descriptor the loader consumes: the single `mcp` face, the five
/// injected faces the connections consume, and the two routing events.
const DESCRIPTOR: &[u8] = concat!(
    "{\"name\":\"fr-mcp-mount\",\"version\":\"",
    env!("CARGO_PKG_VERSION"),
    "\",\"provide\":[\"mcp\"],\"inject\":[",
    "\"tools\",\"system-prompt\",\"mcp-resources\",\"attachments\",\"llm\"],\"listen\":{",
    "\"mcp-tools/route\":1,",
    "\"mcp-resources/request\":2}}"
)
.as_bytes();

/// The activation-owned state behind the opaque setup handle.
struct ShellState {
    /// The seams every connection shares (the wire vtable in production;
    /// a scripted implementation in tests, which is the only way to reach
    /// a live connection end to end).
    seams: Arc<dyn ConnSeams>,
    /// The live connections per owning session (the mount order).
    sessions: Mutex<HashMap<String, Vec<Arc<Connection>>>>,
    /// The last configuration each surviving connection was mounted with,
    /// keyed by `(session, server name)`. A refused replacement cannot
    /// restore the disposed connection object (disposal joins its
    /// supervisor), so it rebuilds a fresh one from these facts instead of
    /// leaving the session with no tools for a server it had. The key is
    /// per session because two sessions may mount the same server name with
    /// independent configurations, and the entry is dropped with the
    /// session (see `unmount` / `dispose_all`).
    last_mounted: Mutex<HashMap<(String, String), (ServerConfig, ResolvedReconnectPolicy)>>,
}

impl std::fmt::Debug for ShellState {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        let sessions = self.sessions.lock().map_or(0, |sessions| sessions.len());
        f.debug_struct("ShellState")
            .field("sessions", &sessions)
            .finish_non_exhaustive()
    }
}

impl ShellState {
    /// Disposes every connection of every session (teardown and the
    /// session unmount share this order: connections in mount order).
    fn dispose_all(&self) {
        self.last_mounted
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clear();
        let sessions = {
            let mut sessions = self
                .sessions
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            std::mem::take(&mut *sessions)
        };
        for connections in sessions.into_values() {
            for connection in connections {
                connection.dispose();
            }
        }
    }
}

/// Serves one service invocation on the provided `mcp` face.
fn serve(state: &ShellState, method: u32, payload: &[u8]) -> Result<Vec<u8>, String> {
    let request: Value = if payload.is_empty() {
        json!({})
    } else {
        serde_json::from_slice(payload)
            .map_err(|error| format!("mcp-mount payload must be JSON: {error}"))?
    };
    let reply = match method {
        METHOD_DESCRIBE => json!({
            "name": PLUGIN_NAME,
            "service": SERVICE_NAME,
            "abiVersion": dougong_abi::ABI_VERSION,
        }),
        METHOD_MOUNT => mount(state, &request)?,
        METHOD_UNMOUNT => unmount(state, &request)?,
        other => return Err(format!("fr-mcp-mount provides no service method {other}")),
    };
    serde_json::to_vec(&reply).map_err(|error| format!("reply encode failed: {error}"))
}

/// Removes one session's connection for a server (the idempotent re-mount's
/// displaced connection), leaving the session's other connections in place.
fn take_previous(state: &ShellState, session: &str, name: &str) -> Option<Arc<Connection>> {
    state
        .sessions
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .get_mut(session)
        .and_then(|connections| {
            let position = connections
                .iter()
                .position(|connection| connection.server_name() == name)?;
            Some(connections.remove(position))
        })
}

/// Puts a connection back into a session's table (the refused-replacement
/// recovery): only one connection may carry a server name.
fn install_connection(state: &ShellState, session: &str, connection: Arc<Connection>) {
    let name = connection.server_name().to_owned();
    let mut guard = state
        .sessions
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let connections = guard.entry(session.to_owned()).or_default();
    connections.retain(|existing| existing.server_name() != name);
    connections.push(connection);
    drop(guard);
}

/// Rebuilds the previously mounted connection for one server after a refused
/// replacement (see [`mount`]). The disposed connection object cannot be
/// reused — disposal joins its supervisor — but the session must keep
/// serving a server it had before the failing re-mount, so a fresh
/// connection is started from the facts the last successful mount recorded.
///
/// Answers `true` when a connection was actually reinstalled.
fn restore_previous(state: &ShellState, session: &str, name: &str) -> bool {
    let previous = state
        .last_mounted
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .get(&(session.to_owned(), name.to_owned()))
        .cloned();
    let Some((config, policy)) = previous else {
        return false;
    };
    let connection = Connection::start_scoped(
        config,
        policy,
        Arc::clone(&state.seams),
        Some(session.to_owned()),
    );
    let outcome = connection.startup();
    if outcome.error.is_some() {
        // The old server is down too: the replacement attempt already
        // reported the failure, so the connection is dropped rather than
        // parked on a retry ladder the caller never asked for. The mount
        // failure stands either way.
        connection.dispose();
        return false;
    }
    if !connection.instructions().is_empty()
        && let Err(reason) =
            state
                .seams
                .register_section(name, &connection.instructions(), Some(session))
    {
        // The disposed connection withdrew its section; the rebuilt one must
        // republish it, or the session silently loses the `mcp:<server>`
        // instructions while keeping the tools.
        fr_mcp_core::diagnostics::line(format!(
            "fr: mcp-client({name}): restored connection's instructions section was refused: {reason}"
        ));
    }
    let () = install_connection(state, session, connection);
    true
}

/// Mounts one session's validated MCP server configurations; a refused
/// startup with `fail-on-startup-error` rolls back the partial mounts.
fn mount(state: &ShellState, request: &Value) -> Result<Value, String> {
    let session = request
        .get("sessionId")
        .and_then(Value::as_str)
        .ok_or_else(|| "mcp mount payload requires sessionId".to_owned())?;
    let servers = request
        .get("servers")
        .and_then(Value::as_array)
        .ok_or_else(|| "mcp mount payload requires servers".to_owned())?;
    let mut mounted: Vec<Arc<Connection>> = Vec::with_capacity(servers.len());
    for entry in servers {
        let config: ServerConfig = serde_json::from_value(entry.clone())
            .map_err(|error| format!("mcp mount server config is invalid: {error}"))?;
        // The loader rows run this pattern check inside
        // `parse_server_config`; the mount face is a second entry point
        // into the same connections, so a name that would poison the
        // `mcp:<server>` section and the hub keyspace is refused here too
        // (the two entries must validate identically).
        validate_server_name(config.server_name())?;
        let name = config.server_name().to_owned();
        // Validate the reconnect ladder before touching any live state: a
        // bad policy must refuse the whole request without having already
        // disturbed the session's existing mounts.
        let fail_on_startup_error = config.fail_on_startup_error();
        let policy = resolve_reconnect_policy(config.reconnect(), &name)?;
        // Idempotent re-mount: a session that already mounts this server
        // replaces it. The hub reserves the server name until the old
        // connection is disposed, so the old one must be released before the
        // fresh attempt announces the same name. Disposal joins the old
        // supervisor, so the old connection object can never be "restored";
        // the swap instead records the last successful configuration and
        // rebuilds from it when the replacement fails (see
        // [`restore_previous`]) — a failing re-mount must not leave the
        // session with no tools for a server it was serving.
        let previous = take_previous(state, session, &name);
        let replaced = previous.is_some();
        if let Some(previous) = previous {
            // The hub reserves the server name until the old connection is
            // disposed, so a fresh connection cannot announce the same name
            // while the old one is live. Release it first; the fresh attempt
            // then owns the name. Disposal joins the old supervisor, so the
            // old OBJECT can never come back — a failed replacement rebuilds
            // a fresh connection from the recorded configuration instead
            // (see [`restore_previous`]).
            previous.dispose();
        }
        // A server repeated inside this one request would stack a second
        // connection under a name the previous iteration just mounted (or
        // is about to); the per-request dedupe keeps the last config.
        mounted.retain(|previous| previous.server_name() != name);
        let config_for_record = config.clone();
        let connection = Connection::start_scoped(
            config,
            policy,
            Arc::clone(&state.seams),
            Some(session.to_owned()),
        );
        // A refused first attempt fails the mount only under
        // fail-on-startup-error; otherwise the connection is kept so the
        // reconnect supervisor keeps trying, and it reports every failed
        // attempt on the diagnostic sink (so a fail-soft mount is never a
        // silent zero-tool session).
        let outcome = connection.startup();
        if outcome.error.is_some() && fail_on_startup_error {
            connection.dispose();
            for previous in &mounted {
                previous.dispose();
            }
            if replaced && restore_previous(state, session, &name) {
                fr_mcp_core::diagnostics::line(format!(
                    "fr: mcp-client({name}): the re-mount failed; the previously mounted server \
                     was restarted from its recorded configuration"
                ));
            }
            return Err(format!(
                "mcp-client({name}): initial connection or tool synchronization failed"
            ));
        }
        // Record the facts a future refused replacement rebuilds from. A
        // fail-soft connection on its retry ladder records its desired
        // configuration: the recovery would start the same target.
        let () = state
            .last_mounted
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .insert(
                (session.to_owned(), name.clone()),
                (config_for_record, policy),
            )
            .map_or((), |_previous| ());
        if !connection.instructions().is_empty() {
            // Advisory like the per-server shell: a refusal keeps the
            // connection serving, but the operator must see why its
            // `mcp:<server>` section is missing.
            if let Err(reason) =
                state
                    .seams
                    .register_section(&name, &connection.instructions(), Some(session))
            {
                fr_mcp_core::diagnostics::line(format!(
                    "fr: mcp-client({name}): instructions section registration was refused: {reason}"
                ));
            }
        }
        mounted.push(connection);
    }
    {
        let mut sessions = state
            .sessions
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        sessions
            .entry(session.to_owned())
            .or_default()
            .extend(mounted);
    }
    Ok(json!({}))
}

/// Disposes every connection one session mounted (the close drain).
fn unmount(state: &ShellState, request: &Value) -> Result<Value, String> {
    let session = request
        .get("sessionId")
        .and_then(Value::as_str)
        .ok_or_else(|| "mcp unmount payload requires sessionId".to_owned())?;
    let connections = {
        let mut sessions = state
            .sessions
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        sessions.remove(session).unwrap_or_default()
    };
    for connection in connections {
        connection.dispose();
    }
    // The recorded mount facts die with the session, like the connections
    // (a long-lived process must not accumulate one row per session ever
    // seen).
    state
        .last_mounted
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .retain(|(owner, _server), _facts| owner != session);
    Ok(json!({}))
}

/// Serves one listened routing event: non-owners echo the payload
/// untouched (the identity continuation); the owning connection rewrites
/// the chain value with its reply.
fn route(state: &ShellState, event: u32, payload: &[u8]) -> Vec<u8> {
    let Ok(frame) = serde_json::from_slice::<Value>(payload) else {
        return payload.to_vec();
    };
    let server = frame.get("server").and_then(Value::as_str);
    let session = frame.get("session").and_then(Value::as_str);
    let (Some(server), Some(session)) = (server, session) else {
        return payload.to_vec();
    };
    let connection = {
        let sessions = state
            .sessions
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        sessions.get(session).and_then(|connections| {
            connections
                .iter()
                .find(|connection| connection.server_name() == server)
                .cloned()
        })
    };
    let Some(connection) = connection else {
        return payload.to_vec();
    };
    let reply = match event {
        LISTEN_ID_TOOLS_ROUTE => {
            // The hub forwards the endpoint payload verbatim: the body
            // endpoint receives `{"call": WireExecution}`, the render
            // endpoint `{"args", "value"}`, and the projection endpoint
            // `{"call", "result"}`. Classification lives in the shared
            // core so both connection shells refuse an unrecognized kind
            // identically.
            let inner = frame.get("frame").cloned().unwrap_or(Value::Null);
            connection.route_tool_frame(frame.get("kind").and_then(Value::as_str), &inner)
        }
        LISTEN_ID_RESOURCES_REQUEST => {
            let op = frame.get("op").cloned().unwrap_or(Value::Null);
            connection.route_resources_frame(&op)
        }
        _ => return payload.to_vec(),
    };
    match serde_json::to_vec(&reply) {
        Ok(bytes) => bytes,
        Err(error) => {
            fr_mcp_core::diagnostics::line(format!(
                "fr: mcp-client: reply encode failed for event {event}: {error}"
            ));
            serde_json::to_vec(&fr_wire::mcp::body_error(
                "mcp-client: the routing reply could not be encoded",
            ))
            .unwrap_or_default()
        }
    }
}

// ---- The C-ABI export implementations (the PluginExports contract) ----

/// Writes the plugin display name.
///
/// # Safety
///
/// The buffer contract is the host's export protocol.
pub(crate) unsafe extern "C" fn name(out: *mut u8, cap: usize, len: *mut usize) -> i32 {
    // SAFETY: the host buffer contract.
    if unsafe { write_out(PLUGIN_NAME.as_bytes(), out, cap, len) } {
        STATUS_OK
    } else {
        STATUS_CAPACITY
    }
}

/// Writes the static descriptor.
///
/// # Safety
///
/// The buffer contract is the host's export protocol.
pub(crate) unsafe extern "C" fn descriptor(out: *mut u8, cap: usize, len: *mut usize) -> i32 {
    // SAFETY: the host buffer contract.
    if unsafe { write_out(DESCRIPTOR, out, cap, len) } {
        STATUS_OK
    } else {
        STATUS_CAPACITY
    }
}

/// The activation entry: builds the seam copy and the empty session map;
/// the service methods arrive later (no connection blocks activation).
///
/// # Safety
///
/// The vtable pointer is the host's setup contract, valid for the call.
pub(crate) unsafe extern "C" fn setup(
    host: *const HostExports,
    _config: *const u8,
    _config_len: usize,
) -> *mut std::ffi::c_void {
    if host.is_null() {
        return std::ptr::null_mut();
    }
    // SAFETY: the host exports pointer is valid for the duration of
    // setup; the vtable is copied by value (the v3 contract).
    let vtable = unsafe { *host };
    Box::into_raw(Box::new(ShellState {
        seams: Arc::new(WireSeams::new(vtable)),
        sessions: Mutex::new(HashMap::new()),
        last_mounted: Mutex::new(HashMap::new()),
    }))
    .cast::<std::ffi::c_void>()
}

/// The service call entry.
///
/// # Safety
///
/// The buffer contract is the host's export protocol.
pub(crate) unsafe extern "C" fn call(
    handle: *mut std::ffi::c_void,
    method: u32,
    payload: *const u8,
    payload_len: usize,
    out: *mut u8,
    cap: usize,
    len: *mut usize,
) -> i32 {
    if handle.is_null() {
        return STATUS_FAILED;
    }
    // SAFETY: the handle came from this plugin's setup and outlives the
    // call; the payload slice borrows the caller's bytes for the call.
    let state = unsafe { &*(handle.cast::<ShellState>()) };
    let bytes = if payload.is_null() {
        &[]
    } else {
        // SAFETY: the caller contract keeps the payload readable.
        unsafe { std::slice::from_raw_parts(payload, payload_len) }
    };
    let reply = match serve(state, method, bytes) {
        Ok(reply) => reply,
        Err(text) => {
            let body = json!({ "error": text }).to_string();
            // SAFETY: the host buffer contract.
            // The error body obeys the same out-buffer contract as a
            // success body: a too-small caller buffer is `STATUS_CAPACITY`
            // (grow and retry), never a silent truncation reported as a
            // plain failure.
            return if unsafe { write_out(body.as_bytes(), out, cap, len) } {
                STATUS_FAILED
            } else {
                STATUS_CAPACITY
            };
        }
    };
    // SAFETY: the host buffer contract.
    if unsafe { write_out(&reply, out, cap, len) } {
        STATUS_OK
    } else {
        STATUS_CAPACITY
    }
}

/// The event entry: the two routing listeners.
///
/// # Safety
///
/// The buffer contract is the host's export protocol.
pub(crate) unsafe extern "C" fn on_event(
    handle: *mut std::ffi::c_void,
    event: u32,
    mode: u32,
    payload: *const u8,
    payload_len: usize,
    _next_available: u32,
    out: *mut u8,
    cap: usize,
    len: *mut usize,
) -> i32 {
    if handle.is_null() {
        return STATUS_FAILED;
    }
    // SAFETY: the handle came from this plugin's setup and outlives the
    // call; the payload slice borrows the caller's bytes for the call.
    let state = unsafe { &*(handle.cast::<ShellState>()) };
    let bytes = if payload.is_null() {
        &[]
    } else {
        // SAFETY: the caller contract keeps the payload readable.
        unsafe { std::slice::from_raw_parts(payload, payload_len) }
    };
    if mode != dougong_abi::MODE_WATERFALL {
        return STATUS_OK;
    }
    let reply = route(state, event, bytes);
    // SAFETY: the host buffer contract.
    if unsafe { write_out(&reply, out, cap, len) } {
        STATUS_OK
    } else {
        STATUS_CAPACITY
    }
}

/// The deferred-continuation entry: unused (the listeners answer
/// synchronously and never defer).
///
/// # Safety
///
/// The buffer contract is the host's export protocol.
pub(crate) const unsafe extern "C" fn on_next(
    _handle: *mut std::ffi::c_void,
    _event: u32,
    _chain_status: i32,
    _data: *const u8,
    _len: usize,
    _out: *mut u8,
    _cap: usize,
    _len_out: *mut usize,
) -> i32 {
    STATUS_OK
}

/// The teardown entry: disposes every session's connections (joining the
/// supervisor threads before the copied vtable dies).
///
/// # Safety
///
/// The handle is this plugin's own setup product, taken back exactly
/// once here.
pub(crate) unsafe extern "C" fn teardown(handle: *mut std::ffi::c_void) {
    if handle.is_null() {
        return;
    }
    // SAFETY: the handle came from this plugin's setup and is consumed
    // exactly once here.
    let state = unsafe { Box::from_raw(handle.cast::<ShellState>()) };
    state.dispose_all();
}

/// The descriptor bytes (the export test's pinned shape).
#[must_use]
pub const fn descriptor_bytes() -> &'static [u8] {
    DESCRIPTOR
}

#[cfg(test)]
mod tests {
    use super::{ShellState, descriptor_bytes, serve};
    use crate::wire::{METHOD_MOUNT, METHOD_UNMOUNT, PLUGIN_NAME};
    use fr_mcp_core::wire_seams::WireSeams;
    use serde_json::{Value, json};
    use std::collections::HashMap;
    use std::sync::{Arc, Mutex};

    fn state() -> ShellState {
        let host = dougong_abi::HostExports {
            grant: frob_grant,
            dispatch: frob_dispatch,
            host_handle: std::ptr::null_mut(),
            require: frob_require,
            emit: frob_emit,
            realm_spawn: frob_realm_spawn,
            realm_retire: frob_realm_retire,
            realm_require: frob_realm_require,
            ..fr_wire::vtable::inert_host_exports()
        };
        ShellState {
            seams: Arc::new(WireSeams::new(host)) as Arc<dyn fr_mcp_core::connection::ConnSeams>,
            sessions: Mutex::new(HashMap::new()),
            last_mounted: Mutex::new(HashMap::new()),
        }
    }

    const unsafe extern "C" fn frob_grant(
        _host: *mut std::ffi::c_void,
        _target: *const u8,
        _target_len: usize,
        _service: *const u8,
        _service_len: usize,
    ) -> i32 {
        dougong_abi::STATUS_FAILED
    }
    const unsafe extern "C" fn frob_dispatch(
        _host: *mut std::ffi::c_void,
        _event: *const u8,
        _event_len: usize,
        _mode: u32,
        _payload: *const u8,
        _payload_len: usize,
        _out: *mut u8,
        _cap: usize,
        _out_len: *mut usize,
    ) -> i32 {
        dougong_abi::STATUS_FAILED
    }
    const unsafe extern "C" fn frob_require(
        _host: *mut std::ffi::c_void,
        _service: *const u8,
        _service_len: usize,
        _method: u32,
        _payload: *const u8,
        _payload_len: usize,
        _out: *mut u8,
        _cap: usize,
        _out_len: *mut usize,
    ) -> i32 {
        dougong_abi::STATUS_FAILED
    }
    const unsafe extern "C" fn frob_emit(
        _host: *mut std::ffi::c_void,
        _event: *const u8,
        _event_len: usize,
        _payload: *const u8,
        _payload_len: usize,
    ) -> i32 {
        dougong_abi::STATUS_FAILED
    }
    const unsafe extern "C" fn frob_realm_spawn(
        _host: *mut std::ffi::c_void,
        _realm: u64,
        _path: *const u8,
        _path_len: usize,
        _out: *mut u8,
        _cap: usize,
        _out_len: *mut usize,
    ) -> i32 {
        dougong_abi::STATUS_FAILED
    }
    const unsafe extern "C" fn frob_realm_retire(_host: *mut std::ffi::c_void, _child: u64) -> i32 {
        dougong_abi::STATUS_FAILED
    }
    const unsafe extern "C" fn frob_realm_require(
        _host: *mut std::ffi::c_void,
        _realm: u64,
        _service: *const u8,
        _service_len: usize,
        _method: u32,
        _payload: *const u8,
        _payload_len: usize,
        _out: *mut u8,
        _cap: usize,
        _out_len: *mut usize,
    ) -> i32 {
        dougong_abi::STATUS_FAILED
    }

    #[test]
    fn descriptor_pins_the_single_mount_face_and_listeners() {
        let parsed: Value = serde_json::from_slice(descriptor_bytes()).expect("descriptor");
        assert_eq!(parsed["name"], PLUGIN_NAME);
        assert_eq!(parsed["provide"], json!(["mcp"]));
        assert_eq!(parsed["listen"]["mcp-tools/route"], 1);
        assert_eq!(parsed["listen"]["mcp-resources/request"], 2);
    }

    #[test]
    fn malformed_mounts_refuse_before_any_connection() {
        let state = state();
        let error = serve(
            &state,
            METHOD_MOUNT,
            br#"{"sessionId":"s1","servers":[{"transport":"stdio"}]}"#,
        )
        .expect_err("a missing server-name refuses");
        assert!(error.contains("server config is invalid"), "{error}");
        let error = serve(&state, METHOD_MOUNT, br#"{"servers":[]}"#)
            .expect_err("a missing session id refuses");
        assert!(error.contains("requires sessionId"), "{error}");
        serve(&state, METHOD_UNMOUNT, br#"{"sessionId":"ghost"}"#)
            .expect("unknown sessions are no-ops");
    }

    #[test]
    fn remounting_the_same_session_and_server_replaces_it() {
        // A session that re-mounts a server it already mounts must not
        // stack a second connection under the same name: the hub refuses
        // the duplicate, so the new mount replaces the old one. The
        // fail-soft probe connection stays mounted (no live server), so
        // the check is purely the per-session server count.
        let state = state();
        let payload = json!({
            "sessionId": "s1",
            "servers": [{
                "transport": "stdio",
                "server-name": "dupe",
                "command": "/nonexistent/fr-mcp-mount-remount-probe",
                "reconnect": { "max-attempts": 1 },
            }],
        })
        .to_string();
        serve(&state, METHOD_MOUNT, payload.as_bytes()).expect("the first mount succeeds");
        serve(&state, METHOD_MOUNT, payload.as_bytes()).expect("the re-mount succeeds");
        let count = state
            .sessions
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .get("s1")
            .map_or(0, Vec::len);
        assert_eq!(count, 1, "the re-mount replaces, it does not stack");
        state.dispose_all();
    }

    /// A scripted seams bundle: answers a live handshake + tool sync over an
    /// in-memory transport, and mirrors the real hub's name reservation so a
    /// second announcement of a live name is refused. This is the only way
    /// to drive `mount` to a live connection (the production vtable is the
    /// host's, unreachable from a test).
    struct ScriptedSeams {
        live: std::sync::Mutex<std::collections::BTreeSet<String>>,
        /// Servers whose spawn must fail (the refused-replacement fixture).
        dead: std::sync::Mutex<std::collections::BTreeSet<String>>,
        spawn_label: std::sync::Mutex<Option<String>>,
    }

    impl ScriptedSeams {
        fn new(dead: &[&str]) -> Arc<Self> {
            Arc::new(Self {
                live: std::sync::Mutex::new(std::collections::BTreeSet::new()),
                dead: std::sync::Mutex::new(dead.iter().map(|name| (*name).to_owned()).collect()),
                spawn_label: std::sync::Mutex::new(None),
            })
        }
    }

    impl fr_mcp_core::connection::ConnSeams for ScriptedSeams {
        fn register_tool(
            &self,
            _registration: &Value,
            _scope: Option<&str>,
        ) -> Result<String, String> {
            Ok("registered".to_owned())
        }

        fn unregister_tool(&self, _id: &str) -> Result<(), String> {
            Ok(())
        }

        fn hub_register(
            &self,
            server: &str,
            _scope: Option<&str>,
        ) -> Result<(u32, u32, u32), String> {
            if !self
                .live
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .insert(server.to_owned())
            {
                return Err(format!(
                    "mcp-client: serverName \"{server}\" is already in use by another mcp-client instance"
                ));
            }
            Ok((100, 101, 102))
        }

        fn hub_unregister(&self, server: &str, _scope: Option<&str>) -> Result<(), String> {
            self.live
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .remove(server);
            Ok(())
        }

        fn register_section(
            &self,
            _server: &str,
            _text: &str,
            _scope: Option<&str>,
        ) -> Result<(), String> {
            Ok(())
        }

        fn unregister_section(&self, _server: &str, _scope: Option<&str>) -> Result<(), String> {
            Ok(())
        }

        fn spawn_stdio(
            &self,
            command: &str,
            _args: &[String],
            _env: &std::collections::HashMap<String, String>,
            _cwd: Option<&str>,
            label: &str,
        ) -> Result<Arc<dyn fr_mcp_core::protocol::Transport>, String> {
            *self
                .spawn_label
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner) = Some(label.to_owned());
            if self
                .dead
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .contains(command)
            {
                return Err("spawn refused (scripted)".to_owned());
            }
            Ok(Arc::new(ScriptedTransport))
        }

        fn open_http(
            &self,
            _url: &str,
            _headers: &std::collections::BTreeMap<String, String>,
        ) -> Result<Arc<dyn fr_mcp_core::protocol::Transport>, String> {
            Ok(Arc::new(ScriptedTransport))
        }

        fn save_image(&self, _input: &Value) -> Result<Value, String> {
            Err("save-image not scripted".to_owned())
        }

        fn resolve_model_info(&self, _provider: &str, _model: &str) -> Result<Value, String> {
            Err("resolve-model-info not scripted".to_owned())
        }

        fn abort_state(&self, _token: u64) -> (bool, Option<String>) {
            (false, None)
        }
    }

    /// The in-memory transport behind [`ScriptedSeams`].
    struct ScriptedTransport;

    impl fr_mcp_core::protocol::Transport for ScriptedTransport {
        fn request(
            &self,
            method: &str,
            _params: Value,
            _timeout: std::time::Duration,
            _canceled: &Arc<std::sync::atomic::AtomicBool>,
        ) -> Result<Value, fr_mcp_core::protocol::ProtocolError> {
            match method {
                "initialize" => Ok(json!({
                    "protocolVersion": fr_mcp_core::protocol::PROTOCOL_VERSION,
                    "capabilities": {},
                    "serverInfo": { "name": "scripted", "version": "1" },
                })),
                _ => Ok(json!({})),
            }
        }

        fn notify(
            &self,
            _method: &str,
            _params: Value,
        ) -> Result<(), fr_mcp_core::protocol::ProtocolError> {
            Ok(())
        }

        fn set_listener(&self, _listener: fr_mcp_core::protocol::NotificationListener) {}

        fn set_down_hook(&self, _hook: Box<dyn FnOnce() + Send>) {}

        fn close(&self) {}

        fn is_closed(&self) -> bool {
            false
        }
    }

    /// A refused re-mount must not leave the session with no tools for a
    /// server it was serving. Disposal joins the old supervisor, so the old
    /// connection object cannot be restored; the mount records each
    /// successful mount's facts and rebuilds from them when the replacement
    /// fails.
    #[test]
    fn a_refused_strict_remount_restores_a_connection_for_the_server() {
        let seams = ScriptedSeams::new(&["break-now-cli"]);
        let state = ShellState {
            seams: Arc::clone(&seams) as Arc<dyn fr_mcp_core::connection::ConnSeams>,
            sessions: Mutex::new(HashMap::new()),
            last_mounted: Mutex::new(HashMap::new()),
        };
        let working = json!({
            "sessionId": "s1",
            "servers": [{
                "transport": "stdio",
                "server-name": "keep",
                "command": "/bin/true",
                "reconnect": { "max-attempts": 1 },
            }],
        })
        .to_string();
        serve(&state, METHOD_MOUNT, working.as_bytes()).expect("the initial live mount");
        assert_eq!(connection_count(&state, "s1"), 1);
        // A strict re-mount whose spawn refuses: the mount fails, but the
        // session must keep a served connection for the same name.
        let broken = json!({
            "sessionId": "s1",
            "servers": [{
                "transport": "stdio",
                "server-name": "keep",
                "command": "break-now-cli",
                "fail-on-startup-error": true,
                "reconnect": { "max-attempts": 1 },
            }],
        })
        .to_string();
        serve(&state, METHOD_MOUNT, broken.as_bytes()).expect_err("the strict replacement refuses");
        assert_eq!(
            connection_count(&state, "s1"),
            1,
            "the refused re-mount restored a live connection for the server"
        );
        state.dispose_all();
    }

    /// The session's connection count for one server name (the swap pins).
    fn connection_count(state: &super::ShellState, session: &str) -> usize {
        state
            .sessions
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .get(session)
            .map_or(0, |connections| {
                connections
                    .iter()
                    .filter(|connection| connection.server_name() == "keep")
                    .count()
            })
    }

    /// The recorded mount facts are per (session, server) and die with the
    /// session: two sessions mounting the same server name keep independent
    /// entries, and unmounting one leaves the other's intact (a global key
    /// would let one session's configuration drive the other's recovery).
    #[test]
    fn mount_facts_are_per_session_and_released_on_unmount() {
        let seams = ScriptedSeams::new(&[]);
        let state = ShellState {
            seams: Arc::clone(&seams) as Arc<dyn fr_mcp_core::connection::ConnSeams>,
            sessions: Mutex::new(HashMap::new()),
            last_mounted: Mutex::new(HashMap::new()),
        };
        for (session, command) in [("s1", "/bin/one"), ("s2", "/bin/two")] {
            let payload = json!({
                "sessionId": session,
                "servers": [{
                    "transport": "stdio",
                    "server-name": "shared",
                    "command": command,
                    "reconnect": { "max-attempts": 1 },
                }],
            })
            .to_string();
            serve(&state, METHOD_MOUNT, payload.as_bytes()).expect("each session mounts");
        }
        let depth = |state: &ShellState| {
            state
                .last_mounted
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .len()
        };
        assert_eq!(depth(&state), 2, "one entry per session");
        let recorded = |state: &ShellState, session: &str| {
            state
                .last_mounted
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .get(&(session.to_owned(), "shared".to_owned()))
                .map(|(config, _)| match config {
                    fr_mcp_core::config::ServerConfig::Stdio { command, .. } => command.clone(),
                    fr_mcp_core::config::ServerConfig::StreamableHttp { .. } => String::new(),
                })
        };
        assert_eq!(recorded(&state, "s1").as_deref(), Some("/bin/one"));
        assert_eq!(recorded(&state, "s2").as_deref(), Some("/bin/two"));
        serve(&state, METHOD_UNMOUNT, br#"{"sessionId":"s1"}"#).expect("unmount s1");
        assert_eq!(depth(&state), 1, "the session's facts left with it");
        assert_eq!(recorded(&state, "s2").as_deref(), Some("/bin/two"));
        state.dispose_all();
        assert_eq!(depth(&state), 0, "teardown clears the table");
    }

    #[test]
    fn mount_refuses_names_the_loader_row_would_refuse() {
        // The loader rows run the same pattern check inside
        // `parse_server_config`; the mount face is the second entry point
        // into the same connections, so a poisoned name must be refused
        // before any connection starts (otherwise `mcp:<server>` section
        // keys and hub namespaces would carry it).
        let state = state();
        for name in ["a b", "dot.name", "slash/name"] {
            let payload = json!({
                "sessionId": "s1",
                "servers": [{
                    "transport": "stdio",
                    "server-name": name,
                    "command": "/bin/true",
                }],
            })
            .to_string();
            let error = serve(&state, METHOD_MOUNT, payload.as_bytes())
                .expect_err("a poisoned name refuses the mount");
            assert!(
                error.contains("must match [A-Za-z0-9_-]{1,32}"),
                "{name}: {error}"
            );
        }
        let long = "x".repeat(33);
        let payload = json!({
            "sessionId": "s1",
            "servers": [{
                "transport": "stdio",
                "server-name": long,
                "command": "/bin/true",
            }],
        })
        .to_string();
        let error = serve(&state, METHOD_MOUNT, payload.as_bytes())
            .expect_err("an over-long name refuses the mount");
        assert!(error.contains("must match [A-Za-z0-9_-]{1,32}"), "{error}");
    }

    #[test]
    fn a_fail_soft_mount_reports_every_failed_attempt() {
        // fail-on-startup-error default false: the connection stays
        // mounted and keeps retrying, so the reason for a zero-tool
        // session must reach the diagnostic sink (the ACP caller only
        // sees a successful mount).
        let state = state();
        fr_mcp_core::diagnostics::capture::start();
        let payload = json!({
            "sessionId": "s1",
            "servers": [{
                "transport": "stdio",
                "server-name": "failsoft",
                "command": "/nonexistent/fr-mcp-mount-probe",
                "reconnect": { "max-attempts": 1 },
            }],
        })
        .to_string();
        let reply = serve(&state, METHOD_MOUNT, payload.as_bytes())
            .expect("a fail-soft mount still succeeds");
        assert_eq!(
            serde_json::from_slice::<Value>(&reply).expect("the reply is JSON"),
            json!({})
        );
        let lines = fr_mcp_core::diagnostics::capture::lines();
        assert!(
            lines
                .iter()
                .any(|line| line
                    .starts_with("fr: mcp-client(failsoft): connection attempt failed: ")),
            "the failed attempt must be reported: {lines:?}"
        );
        state.dispose_all();
    }
}
