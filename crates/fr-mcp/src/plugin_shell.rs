// Rust guideline compliant 2026-11-07
//! The dylib plugin shell for one MCP server connection (dsh
//! `mcp-client` 1:1): the descriptor, the config-driven activation, the
//! two waterfall routing listeners, and the teardown.
//!
//! The shell declares no provided services (the multi-instance routing
//! judgment: same-artifact connection slots cannot offer per-instance
//! services in one realm, so the hub owns the single `mcp-resources`
//! service and routes each request to the owning connection over the
//! documented waterfall continuation). It injects `tools`,
//! `system-prompt`, and `mcp-resources`, and listens to the two routing
//! events.
//!
//! The activation parses the loader row config (ABI v7 config channel,
//! D34), starts the supervised connection, blocks on the first attempt
//! the dsh `connection.ready` way, and fails the activation when the
//! server refuses and `fail-on-startup-error` is set. The
//! `mcp:<server>` prompt section publishes the attributed instructions
//! (dsh `server-context.ts` shape, order `MCP_SERVERS` = 3100).
//!
//! The shell is the crate's only `dougong-abi` consumer. Teardown
//! disposes the connection (joining the supervisor thread before the
//! copied vtable dies) and removes the prompt section.

use std::sync::Arc;

use dougong_abi::{HostExports, STATUS_CAPACITY, STATUS_FAILED, STATUS_OK, write_out};
use serde_json::Value;

use fr_mcp_core::config::{parse_server_config, resolve_reconnect_policy};
use fr_mcp_core::connection::{ConnSeams, Connection, StartupOutcome};
use fr_mcp_core::protocol::ResourceOp;
use fr_mcp_core::wire_seams::WireSeams;

/// The plugin name the loader diagnostics carry.
const PLUGIN_NAME: &str = "fr-mcp";
/// The tool-routing event listen id (descriptor `listen` map).
const LISTEN_ID_TOOLS_ROUTE: u32 = 1;
/// The resource-routing event listen id.
const LISTEN_ID_RESOURCES_REQUEST: u32 = 2;

/// The descriptor the loader consumes: no provides, three injected
/// faces, the two routing events (ids pinned to [`crate::wire`].
const DESCRIPTOR: &[u8] = concat!(
    "{\"name\":\"fr-mcp\",\"version\":\"",
    env!("CARGO_PKG_VERSION"),
    "\",\"provide\":[],\"inject\":[",
    "\"tools\",\"system-prompt\",\"mcp-resources\",\"attachments\",\"llm\"],\"listen\":{",
    "\"mcp-tools/route\":1,",
    "\"mcp-resources/request\":2}}"
)
.as_bytes();

/// The activation-owned state behind the opaque setup handle.
struct ShellState {
    /// The supervised connection (its supervisor thread is joined by
    /// `Connection::dispose` before this state drops).
    connection: Arc<Connection>,
}

impl std::fmt::Debug for ShellState {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        f.debug_struct("ShellState").finish_non_exhaustive()
    }
}

/// Serves one listened routing event: non-owners echo the payload
/// untouched (the identity continuation), the owner rewrites the chain
/// value with its reply (the waterfall `STATUS_OK` veto semantics).
fn route(state: &ShellState, event: u32, payload: &[u8]) -> Vec<u8> {
    let Ok(frame) = serde_json::from_slice::<Value>(payload) else {
        return payload.to_vec();
    };
    let server = frame
        .get("server")
        .and_then(Value::as_str)
        .unwrap_or_default();
    let session = frame.get("session").and_then(Value::as_str);
    if server != state.connection.server_name() || session.is_some() {
        return payload.to_vec();
    }
    let reply = match event {
        LISTEN_ID_TOOLS_ROUTE => {
            // The hub forwards the endpoint payload verbatim: the body
            // endpoint receives `{"call": WireExecution}` and the render
            // endpoint `{"args", "value"}` (the fr-tools call_body /
            // call_render wire shapes); the projection endpoint receives
            // `{"call", "result"}`.
            let inner = frame.get("frame").cloned().unwrap_or(Value::Null);
            if frame.get("kind").and_then(Value::as_str) == Some("render") {
                state.connection.render_tool(&inner)
            } else if frame.get("kind").and_then(Value::as_str) == Some("project-content") {
                state.connection.project_content_route(&inner)
            } else {
                let call = inner.get("call").cloned().unwrap_or(inner);
                state.connection.execute_tool(&call)
            }
        }
        LISTEN_ID_RESOURCES_REQUEST => {
            let op = frame.get("op").cloned().unwrap_or(Value::Null);
            let operation = match op.get("method").and_then(Value::as_str) {
                Some("resources/list") => ResourceOp::List,
                Some("resources/templates/list") => ResourceOp::Templates,
                Some("resources/read") => ResourceOp::Read,
                _ => {
                    return serde_json::to_vec(&crate::wire::body_error(
                        "mcp-client: unknown resource operation",
                    ))
                    .unwrap_or_else(|_| payload.to_vec());
                }
            };
            let cursor = op.get("cursor").and_then(Value::as_str);
            let uri = op.get("uri").and_then(Value::as_str);
            state.connection.resource_answer(operation, cursor, uri)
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
pub(crate) unsafe extern "C" fn name(out: *mut u8, cap: usize, len: *mut usize) -> i32 {
    // SAFETY: the host buffer contract provides `cap` writable bytes at
    // `out` and a writable `len` slot.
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
    // SAFETY: the host buffer contract provides `cap` writable bytes at
    // `out` and a writable `len` slot.
    if unsafe { write_out(DESCRIPTOR, out, cap, len) } {
        STATUS_OK
    } else {
        STATUS_CAPACITY
    }
}

/// The activation entry: parses the loader row config (the ABI v7
/// config channel), starts the supervised connection, blocks on the
/// first attempt, publishes the instructions section, and answers the
/// state (null signals initialization failure, the `setup` contract).
///
/// # Safety
///
/// The vtable pointer is the host's setup contract, valid for the call;
/// `config` names `config_len` readable bytes (null when absent).
pub(crate) unsafe extern "C" fn setup(
    host: *const HostExports,
    config: *const u8,
    config_len: usize,
) -> *mut std::ffi::c_void {
    if host.is_null() {
        return std::ptr::null_mut();
    }
    // SAFETY: the host exports pointer is valid for the duration of
    // setup; the vtable is copied by value (the v3 contract).
    let vtable = unsafe { *host };
    let config_bytes: &[u8] = if config.is_null() {
        // The kernel serializes an absent config as the JSON text
        // `null`; a null pointer is the defensive ABI signal.
        b"null"
    } else {
        // SAFETY: the setup contract keeps `config` readable for the
        // duration of the call.
        unsafe { std::slice::from_raw_parts(config, config_len) }
    };
    // The refusal text reaches the operator through the host's
    // activation-failure diagnostic (no stderr face in the ABI).
    let Ok(config) = parse_server_config(config_bytes) else {
        return std::ptr::null_mut();
    };
    let Ok(policy) = resolve_reconnect_policy(config.reconnect(), config.server_name()) else {
        return std::ptr::null_mut();
    };
    let server = config.server_name().to_owned();
    let fail_on_startup_error = config.fail_on_startup_error();
    let connection = Connection::start(config, policy, Arc::new(WireSeams::new(vtable)));
    // dsh `apply` blocks on `connection.ready`; a refused first attempt
    // fails the activation only when fail-on-startup-error is set (the
    // default), otherwise the reconnect policy keeps running. The
    // verbatim refusal reaches the operator through the diagnostic
    // line; the null handle signals the activation failure (the ABI
    // carries no refusal-text channel).
    let StartupOutcome { error } = connection.startup();
    if error.is_some() && fail_on_startup_error {
        fr_mcp_core::diagnostics::line(format!(
            "mcp-client({server}): initial connection or tool synchronization failed"
        ));
        connection.dispose();
        return std::ptr::null_mut();
    }
    if !connection.instructions().is_empty() {
        // The section registration is advisory: a refusal leaves the
        // connection serving without its instructions section (the
        // unregister at dispose is idempotent).
        let () = WireSeams::new(vtable)
            .register_section(&server, &connection.instructions(), None)
            .unwrap_or(());
    }
    Box::into_raw(Box::new(ShellState { connection })).cast()
}

/// The service call entry: the connection provides no services.
///
/// # Safety
///
/// The buffer contract is the host's export protocol.
pub(crate) const unsafe extern "C" fn call(
    _handle: *mut std::ffi::c_void,
    _method: u32,
    _payload: *const u8,
    _payload_len: usize,
    _out: *mut u8,
    _cap: usize,
    _len: *mut usize,
) -> i32 {
    STATUS_FAILED
}

/// The event entry: the two routing listeners. Non-owners echo the
/// payload untouched (the identity continuation, keeping the chain
/// value byte-identical for the hub's no-answer fail-closed check);
/// the owner writes its reply as the chain value.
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
    let state = unsafe { &*(handle as *const ShellState) };
    let payload = if payload.is_null() {
        &[]
    } else {
        // SAFETY: the caller contract keeps the payload readable.
        unsafe { std::slice::from_raw_parts(payload, payload_len) }
    };
    if mode != dougong_abi::MODE_WATERFALL {
        // The routing contract is waterfall-only; other modes leave the
        // chain alone.
        return STATUS_OK;
    }
    let reply = route(state, event, payload);
    // SAFETY: the host buffer contract provides `cap` writable bytes at
    // `out` and a writable `len` slot.
    if unsafe { write_out(&reply, out, cap, len) } {
        STATUS_OK
    } else {
        STATUS_CAPACITY
    }
}

/// The deferred-continuation entry: unused (the routing listeners
/// answer synchronously and never defer).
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

/// The teardown entry: disposes the connection (joining the supervisor
/// thread, which answers in-flight routing events before the vtable
/// dies) and removes the instructions section.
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
    // `dispose` withdraws the hub announcement, detaches the tools, and
    // removes the prompt section (idempotent, the dsh disposer order),
    // joining the supervisor thread before the copied vtable dies.
    state.connection.dispose();
}

/// The plugin name the loader diagnostics carry.
#[must_use]
pub const fn plugin_name() -> &'static str {
    PLUGIN_NAME
}

/// The descriptor bytes (the export test's pinned shape).
#[must_use]
pub const fn descriptor_bytes() -> &'static [u8] {
    DESCRIPTOR
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn descriptor_pins_the_routing_listen_ids() {
        let parsed: Value = serde_json::from_slice(descriptor_bytes())
            .unwrap_or_else(|error| panic!("descriptor must parse: {error}"));
        assert_eq!(
            parsed.get("name").and_then(Value::as_str),
            Some(PLUGIN_NAME)
        );
        assert!(
            parsed
                .get("provide")
                .and_then(Value::as_array)
                .is_some_and(Vec::is_empty)
        );
        let listen = parsed
            .get("listen")
            .and_then(Value::as_object)
            .unwrap_or_else(|| panic!("descriptor carries a listen map"));
        assert_eq!(
            listen.get("mcp-tools/route").and_then(Value::as_u64),
            Some(u64::from(LISTEN_ID_TOOLS_ROUTE))
        );
        assert_eq!(
            listen.get("mcp-resources/request").and_then(Value::as_u64),
            Some(u64::from(LISTEN_ID_RESOURCES_REQUEST))
        );
    }
}
