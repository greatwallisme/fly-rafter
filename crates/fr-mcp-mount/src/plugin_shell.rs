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
use fr_mcp_core::config::{ServerConfig, resolve_reconnect_policy, validate_server_name};
use fr_mcp_core::connection::{ConnSeams, Connection};
use fr_mcp_core::wire_seams::WireSeams;
use serde_json::{Value, json};

use crate::wire::{
    LISTEN_ID_RESOURCES_REQUEST, LISTEN_ID_TOOLS_ROUTE, METHOD_DESCRIBE, METHOD_MOUNT,
    METHOD_UNMOUNT, PLUGIN_NAME, SERVICE_NAME,
};

/// The ABI version the artifact was built against (the host refuses a
/// mismatched artifact outright).
pub(crate) const ABI_VERSION: u32 = dougong_abi::ABI_VERSION;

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
    /// The copied vtable seams every connection shares.
    seams: WireSeams,
    /// The live connections per owning session (the mount order).
    sessions: Mutex<HashMap<String, Vec<Arc<Connection>>>>,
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
        let fail_on_startup_error = config.fail_on_startup_error();
        let policy = resolve_reconnect_policy(config.reconnect(), &name)?;
        let connection = Connection::start_scoped(
            config,
            policy,
            Arc::new(state.seams),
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
            return Err(format!(
                "mcp-client({name}): initial connection or tool synchronization failed"
            ));
        }
        if !connection.instructions().is_empty() {
            let () = state
                .seams
                .register_section(&name, &connection.instructions(), Some(session))
                .unwrap_or(());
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
    serde_json::to_vec(&reply).unwrap_or_else(|_| payload.to_vec())
}

// ---- The C-ABI export implementations (the PluginExports contract) ----

/// Writes the plugin display name.
///
/// # Safety
///
/// The buffer contract is the host's export protocol.
pub(crate) unsafe extern "C" fn plugin_name(out: *mut u8, cap: usize, len: *mut usize) -> i32 {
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
        seams: WireSeams::new(vtable),
        sessions: Mutex::new(HashMap::new()),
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
            let _ = unsafe { write_out(body.as_bytes(), out, cap, len) };
            return STATUS_FAILED;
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
    use std::sync::Mutex;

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
            seams: WireSeams::new(host),
            sessions: Mutex::new(HashMap::new()),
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
