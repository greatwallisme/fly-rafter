// Rust guideline compliant 2026-11-07
//! The dylib plugin shell: the descriptor, the activation-time
//! registration, and the service dispatch.
//!
//! The descriptor provides `mcp-resources`, injects the two consumed
//! faces (`tools`, `system-prompt`), and declares no listeners (the hub
//! publishes the routing event; the connections listen). The
//! activation-time registration covers the `mcp-resource-servers`
//! prompt section; the three shared resource tools attach lazily on the
//! realm's first server announcement and detach on its last withdrawal
//! (the dsh first/last provider semantics).
//!
//! The shell is the crate's only `dougong-abi` consumer. Teardown stops
//! the routing worker (joining the plugin-owned thread before the
//! copied vtable dies), detaches the shared tools, removes the prompt
//! section, and releases the state.

use dougong_abi::{HostExports, STATUS_CAPACITY, STATUS_FAILED, STATUS_OK, write_out};
use serde_json::{Value, json};
use std::io::Write as _;

use crate::core::ResourceHub;
use crate::outbound::{self, Outbound};
use crate::wire::{
    METHOD_DESCRIBE, METHOD_LIST_SERVERS, METHOD_REGISTER, METHOD_RENDER, METHOD_REQUEST,
    METHOD_SECTION_TEXT, METHOD_TOOL_ROUTE_BASE, METHOD_UNREGISTER, PLUGIN_NAME, SERVICE_NAME,
};

/// The descriptor the loader consumes: one provided service, two
/// injected faces, no listeners.
const DESCRIPTOR: &[u8] = concat!(
    "{\"name\":\"fr-mcp-resources\",\"version\":\"",
    env!("CARGO_PKG_VERSION"),
    "\",\"provide\":[\"mcp-resources\"],\"inject\":[",
    "\"tools\",\"system-prompt\"],\"listen\":{}}"
)
.as_bytes();

/// The shell state: the owned hub domain, the vtable copy for teardown
/// unwinding, and the activation outcome.
struct ShellState {
    /// The copied vtable (lives until teardown returns; unwinds the
    /// section at teardown).
    outbound: Outbound,
    /// The owned resource hub.
    hub: ResourceHub,
    /// Whether the activation registered the prompt section.
    section_registered: bool,
}

impl std::fmt::Debug for ShellState {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        f.debug_struct("ShellState").finish_non_exhaustive()
    }
}

/// Serves one method invocation on the provided service.
fn serve(state: &ShellState, method: u32, payload: &[u8]) -> Result<Vec<u8>, String> {
    let request: Value = if payload.is_empty() {
        json!({})
    } else {
        serde_json::from_slice(payload)
            .map_err(|error| format!("mcp-resources payload must be JSON: {error}"))?
    };
    let reply = match method {
        METHOD_DESCRIBE => json!({
            "name": PLUGIN_NAME,
            "service": SERVICE_NAME,
            "abiVersion": dougong_abi::ABI_VERSION,
        }),
        METHOD_REGISTER => {
            let server = word(&request, "server")?;
            let session = request.get("sessionId").and_then(Value::as_str);
            let route = state
                .hub
                .register_scoped(crate::core::GLOBAL_REALM, session, server)?;
            json!({
                "registered": true,
                "executeMethod": route.execute_method,
                "renderMethod": route.render_method,
                "projectMethod": route.project_method,
            })
        }
        METHOD_UNREGISTER => {
            // The register path validates the server through `word()`;
            // withdrawal must fail the same way on a blank or absent
            // name instead of silently reporting success for a no-op.
            let server = word(&request, "server")?;
            let session = request.get("sessionId").and_then(Value::as_str);
            state
                .hub
                .unregister_scoped(crate::core::GLOBAL_REALM, session, server);
            json!({ "unregistered": true })
        }
        METHOD_REQUEST => state.hub.request(&request),
        METHOD_RENDER => state.hub.render(&request),
        METHOD_SECTION_TEXT => {
            let session = request.get("sessionId").and_then(Value::as_str);
            Value::String(
                state
                    .hub
                    .section_text_scoped(crate::core::GLOBAL_REALM, session),
            )
        }
        METHOD_LIST_SERVERS => {
            let session = request.get("sessionId").and_then(Value::as_str);
            json!({
                "servers": state
                    .hub
                    .servers_of_scoped(crate::core::GLOBAL_REALM, session),
            })
        }
        method if method >= METHOD_TOOL_ROUTE_BASE => state.hub.route_tool(method, &request),
        other => {
            return Err(format!(
                "fr-mcp-resources provides no service method {other}"
            ));
        }
    };
    serde_json::to_vec(&reply).map_err(|error| format!("reply encode failed: {error}"))
}

/// The activation-failure diagnostic sink (one stderr line, the
/// fr-subagent `report_setup_failure` judgment): the loader reports only
/// "setup returned null", so the refusal reason is written here first.
fn report_setup_failure(message: &str) {
    let _ = writeln!(std::io::stderr(), "fr: mcp-resources: {message}");
}

/// Reads one required string field (the wire request contract).
fn word<'a>(request: &'a Value, field: &'a str) -> Result<&'a str, String> {
    request
        .get(field)
        .and_then(Value::as_str)
        .filter(|value| !value.is_empty())
        .ok_or_else(|| format!("mcp-resources payload requires a non-empty `{field}`"))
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

/// The activation entry: builds the hub, registers the prompt section
/// (a refusal declines the activation, the fr-tools-builtin judgment;
/// the host's activation-failure diagnostic carries the refusal), and
/// answers the state (null signals initialization failure).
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
    let outbound = Outbound::new(vtable);
    // Both callback rights ride runtime grants (the fr-approval setup
    // judgment): the system-prompt provider calls the section-text
    // endpoint, the tools provider calls the tool body/render
    // endpoints. Declaring them in the descriptor instead closes the
    // declaration cycle the kernel can never order.
    for target in ["system-prompt", "tools"] {
        if let Err(reason) = outbound::grant(&outbound, target, SERVICE_NAME) {
            // The loader reports only "setup returned null"; the reason
            // would be lost without this line.
            report_setup_failure(&format!("grant to {target} was refused: {reason}"));
            return std::ptr::null_mut();
        }
    }
    let section_registered = match outbound::register_section(&outbound) {
        Ok(()) => true,
        // The loader reports only "setup returned null"; the refusal
        // text (a decoder error, a scope refusal) would be lost without
        // this line.
        Err(reason) => {
            report_setup_failure(&format!(
                "prompt section registration was refused: {reason}"
            ));
            return std::ptr::null_mut();
        }
    };
    Box::into_raw(Box::new(ShellState {
        hub: ResourceHub::over(outbound),
        outbound,
        section_registered,
    }))
    .cast()
}

/// The service call entry.
///
/// # Safety
///
/// The handle is this plugin's own setup product; the buffer contract is
/// the host's export protocol.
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
    let state = unsafe { &*handle.cast::<ShellState>() };
    let payload = if payload.is_null() {
        &[]
    } else {
        // SAFETY: the caller contract keeps `payload_len` bytes readable
        // at `payload` for the duration of the call.
        unsafe { fr_host_link::read_host_slice(payload, payload_len) }
    };
    match serve(state, method, payload) {
        // SAFETY: the host buffer contract provides `cap` writable bytes
        // at `out` and a writable `len` slot.
        Ok(bytes) if unsafe { write_out(&bytes, out, cap, len) } => STATUS_OK,
        Ok(_) => STATUS_CAPACITY,
        Err(error) => {
            let detail = serde_json::to_vec(&json!({ "error": error })).unwrap_or_default();
            // SAFETY: the host buffer contract provides `cap` writable
            // bytes at `out` and a writable `len` slot.
            if unsafe { write_out(&detail, out, cap, len) } {
                STATUS_FAILED
            } else {
                STATUS_CAPACITY
            }
        }
    }
}

/// The event entry: the hub listens to nothing.
///
/// # Safety
///
/// The buffer contract is the host's export protocol.
pub(crate) const unsafe extern "C" fn on_event(
    _handle: *mut std::ffi::c_void,
    _event: u32,
    _mode: u32,
    _payload: *const u8,
    _payload_len: usize,
    _next_available: u32,
    _out: *mut u8,
    _cap: usize,
    _len: *mut usize,
) -> i32 {
    STATUS_OK
}

/// The deferred-continuation entry: unused (no listened events).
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

/// The teardown entry: stops the routing worker (joining the
/// plugin-owned thread), detaches the shared tools, removes the prompt
/// section, and releases the state.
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
    state.hub.shutdown();
    if state.section_registered {
        let () = outbound::unregister_section(&state.outbound).unwrap_or(());
    }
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
    use super::{ShellState, descriptor_bytes, serve};
    use crate::core::{GLOBAL_REALM, HubSeams, ResourceHub};
    use crate::outbound::Outbound;
    use crate::wire::{
        METHOD_DESCRIBE, METHOD_LIST_SERVERS, METHOD_TOOL_ROUTE_BASE, METHOD_UNREGISTER,
        PLUGIN_NAME,
    };
    use serde_json::{Value, json};
    use std::sync::Arc;

    /// A shell over the inert vtable (no live seams: the hub's tool
    /// registration and routing legs are never exercised here).
    fn state() -> ShellState {
        let outbound = Outbound::new(fr_wire::vtable::inert_host_exports());
        ShellState {
            hub: ResourceHub::over(outbound),
            outbound,
            section_registered: false,
        }
    }

    /// The list-servers seam set: tool registration succeeds (the first
    /// announcement attaches the shared tools), while both routing legs
    /// fail closed because listing never routes.
    struct ListSeams;

    impl HubSeams for ListSeams {
        fn register_tool(&self, _registration: &Value) -> Result<(), String> {
            Ok(())
        }

        fn unregister_tool(&self, _name: &str) -> Result<(), String> {
            Ok(())
        }

        fn route_resources_request(&self, _payload: &[u8]) -> Result<Vec<u8>, String> {
            Err("list-servers does not route resources".to_owned())
        }

        fn route_tool_call(&self, _payload: &[u8]) -> Result<Vec<u8>, String> {
            Err("list-servers does not route tools".to_owned())
        }
    }

    /// A shell over the list-servers seams.
    fn state_over(seams: Arc<ListSeams>) -> ShellState {
        ShellState {
            hub: ResourceHub::new(seams),
            outbound: Outbound::new(fr_wire::vtable::inert_host_exports()),
            section_registered: false,
        }
    }

    #[test]
    fn descriptor_pins_the_service_face() {
        let parsed: Value = serde_json::from_slice(descriptor_bytes())
            .unwrap_or_else(|error| panic!("descriptor must parse: {error}"));
        assert_eq!(parsed["name"], PLUGIN_NAME);
        assert_eq!(parsed["provide"], json!(["mcp-resources"]));
    }

    #[test]
    fn unregister_refuses_a_blank_server_like_register() {
        // `register` validates the server through `word()`; withdrawal must
        // fail the same way on a blank or absent name instead of reporting
        // success for a no-op. The empty payload is the shape a call with
        // no server would send.
        let state = state();
        for payload in [&b"{}"[..], br#"{"server":""}"#] {
            let error =
                serve(&state, METHOD_UNREGISTER, payload).expect_err("a blank unregister refuses");
            assert!(error.contains("requires a non-empty `server`"), "{error}");
        }
    }

    #[test]
    fn describe_answers_the_face_metadata() {
        let state = state();
        let reply = serve(&state, METHOD_DESCRIBE, b"{}").expect("describe answers");
        let parsed: Value = serde_json::from_slice(&reply).expect("the reply is JSON");
        assert_eq!(parsed["service"], json!("mcp-resources"));
        assert_eq!(parsed["abiVersion"], json!(dougong_abi::ABI_VERSION));
    }

    #[test]
    fn list_servers_answers_the_sorted_visible_scope() {
        let state = state_over(Arc::new(ListSeams));
        for (session, server) in [
            (None, "global-z"),
            (Some("s1"), "session-m"),
            (None, "shared"),
            (Some("s1"), "shared"),
            (None, "global-a"),
            (Some("s2"), "foreign"),
        ] {
            state
                .hub
                .register_scoped(GLOBAL_REALM, session, server)
                .unwrap_or_else(|error| panic!("register {server}: {error}"));
        }
        let answer = |payload: &[u8]| -> Value {
            let reply = serve(&state, METHOD_LIST_SERVERS, payload)
                .unwrap_or_else(|error| panic!("list-servers answers: {error}"));
            serde_json::from_slice(&reply).unwrap_or_else(|error| panic!("reply is JSON: {error}"))
        };
        assert_eq!(
            answer(b"{}"),
            json!({ "servers": ["global-a", "global-z", "shared"] }),
            "the session-less answer carries the global scope only"
        );
        assert_eq!(
            answer(br#"{"sessionId":"s1"}"#),
            json!({ "servers": ["global-a", "global-z", "session-m", "shared"] }),
            "the session answer unions the global and own scopes, sorted"
        );
        assert_eq!(
            answer(br#"{"sessionId":"s2"}"#),
            json!({ "servers": ["foreign", "global-a", "global-z", "shared"] }),
            "another session's names stay invisible"
        );
        state.hub.shutdown();
    }

    #[test]
    fn a_below_base_method_is_outside_the_route_vocabulary() {
        // A method below the route base cannot name an allocated route, so
        // the shell rejects it as an unknown service method rather than
        // routing it through the hub (which would only answer "no owner").
        let state = state();
        let error = serve(&state, METHOD_TOOL_ROUTE_BASE - 1, b"{}")
            .expect_err("a below-base method is an unknown service method");
        assert!(
            error.contains("provides no service method"),
            "a below-base method is out of the service vocabulary: {error}"
        );
        state.hub.shutdown();
    }
}
