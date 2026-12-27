// Rust guideline compliant 2026-11-07
//! The dylib plugin shell for one MCP server connection (dsh
//! `mcp-client` 1:1): the descriptor, the config-driven activation, the
//! two waterfall routing listeners, and the teardown.
//!
//! The shell declares no provided services (the multi-instance routing
//! judgment: same-artifact connection slots cannot offer per-instance
//! services in one realm, so the hub owns the single `mcp-resources`
//! service and routes each request to the owning connection over the
//! documented waterfall continuation). It injects the five faces its
//! activation and routing legs consume — `tools`, `system-prompt`,
//! `mcp-resources`, `attachments` (the image admission loop) and `llm`
//! (the model input-modality gate) — and listens to the two routing
//! events.
//!
//! The activation parses the loader row config (ABI v7 config channel,
//! D34) and starts the supervised connection. The default fail-soft form
//! waits a bounded grace for the first attempt and then answers anyway
//! (PRD 19.2 条 56, the 2026-12-27 startup finding): a healthy server is
//! fully ready — tools and instructions in place — when the slot activates
//! (the dsh shape), a slow one no longer holds the slot in `Loading` for
//! its handshake; the supervisor publishes the `mcp:<server>` prompt
//! section when the attempt lands (dsh `server-context.ts` shape, order
//! `MCP_SERVERS` = 3100). With `fail-on-startup-error` set the activation
//! keeps the dsh `connection.ready` shape (awaits the first attempt and
//! fails when the server refuses).
//!
//! The shell is the crate's only `dougong-abi` consumer. Teardown
//! disposes the connection (joining the supervisor thread before the
//! copied vtable dies) and removes the prompt section.

use std::sync::Arc;
use std::time::Duration;

use dougong_abi::{HostExports, STATUS_CAPACITY, STATUS_FAILED, STATUS_OK, write_out};
use serde_json::Value;

use fr_mcp_core::config::{parse_server_config, resolve_reconnect_policy};
use fr_mcp_core::connection::{ConnSeams, Connection, StartupOutcome};
use fr_mcp_core::wire_seams::WireSeams;

/// The plugin name the loader diagnostics carry.
const PLUGIN_NAME: &str = "fr-mcp";
/// The tool-routing event listen id (descriptor `listen` map).
const LISTEN_ID_TOOLS_ROUTE: u32 = 1;
/// The resource-routing event listen id.
const LISTEN_ID_RESOURCES_REQUEST: u32 = 2;

/// How long the fail-soft activation waits for the first attempt before
/// answering anyway (PRD 19.2 条 56): a healthy server answers its
/// handshake well inside, so its tools and instructions are in place when
/// the slot activates (the dsh shape); a stalled one (a cold `npx`
/// download, a 30 s handshake timeout) stops holding the slot in
/// `Loading` — and the boot's join window — at this bound instead.
const FAIL_SOFT_STARTUP_GRACE: Duration = Duration::from_secs(2);

/// The descriptor the loader consumes: no provides, five injected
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
    /// The supervised connection. `Connection::dispose` joins its
    /// supervisor thread within the close barrier before this state
    /// drops; a thread detached past the barrier discards whatever its
    /// in-flight attempt lands (tools, announcement, section) instead of
    /// leaving registrations behind in the disposed composition.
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
            // endpoint receives `{"call": WireExecution}`, the render
            // endpoint `{"args", "value"}` (the fr-tools call_body /
            // call_render wire shapes), and the projection endpoint
            // `{"call", "result"}`. Classification lives in the shared
            // core so both connection shells refuse an unrecognized kind
            // identically.
            let inner = frame.get("frame").cloned().unwrap_or(Value::Null);
            state
                .connection
                .route_tool_frame(frame.get("kind").and_then(Value::as_str), &inner)
        }
        LISTEN_ID_RESOURCES_REQUEST => {
            let op = frame.get("op").cloned().unwrap_or(Value::Null);
            state.connection.route_resources_frame(&op)
        }
        _ => return payload.to_vec(),
    };
    match serde_json::to_vec(&reply) {
        Ok(bytes) => bytes,
        // The reply is built from untrusted values only through `json!`,
        // so encoding cannot fail for a real route; if it ever does, the
        // identity continuation would make the hub read it as "no owner
        // answered" and hide the internal bug. Report it instead.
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
/// config channel), starts the supervised connection, and answers the
/// state (null signals initialization failure, the `setup` contract).
/// The fail-soft default waits a bounded grace for the first attempt;
/// the `fail-on-startup-error` arm awaits it unbounded and fails the
/// activation when the server refuses.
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
        unsafe { fr_host_link::read_host_slice(config, config_len) }
    };
    // The activation failure reaches the operator only as the loader's
    // own "setup returned null" text, which carries no reason — so the
    // refusal text is written to the stderr sink first (the dsh
    // schemastery refusal names the offending key in its message; the
    // loader cannot forward it).
    let config = match parse_server_config(config_bytes) {
        Ok(config) => config,
        Err(reason) => {
            fr_mcp_core::diagnostics::line(format!("fr: {reason}"));
            return std::ptr::null_mut();
        }
    };
    let policy = match resolve_reconnect_policy(config.reconnect(), config.server_name()) {
        Ok(policy) => policy,
        Err(reason) => {
            fr_mcp_core::diagnostics::line(format!("fr: {reason}"));
            return std::ptr::null_mut();
        }
    };
    let server = config.server_name().to_owned();
    let fail_on_startup_error = config.fail_on_startup_error();
    // dsh `apply` blocks on `connection.ready` (`index.ts:199`); fr keeps
    // that unbounded arm only for `fail-on-startup-error`. The fail-soft
    // default waits a bounded grace for the first attempt and then answers
    // anyway: the supervisor owns the attempt, the tool sync, and the
    // instructions section (`Connection::start_deferred`), whatever the
    // grace saw.
    let connection = if fail_on_startup_error {
        let connection = Connection::start(config, policy, Arc::new(WireSeams::new(vtable)));
        let StartupOutcome { error } = connection.startup();
        if error.is_some() {
            fr_mcp_core::diagnostics::line(format!(
                "mcp-client({server}): initial connection or tool synchronization failed"
            ));
            connection.dispose();
            return std::ptr::null_mut();
        }
        if !connection.instructions().is_empty() {
            // The section registration is advisory: a refusal leaves the
            // connection serving without its instructions section (the
            // unregister at dispose is idempotent). It must still reach the
            // sink: a silent refusal leaves a zero-section session with no
            // explanation.
            if let Err(reason) =
                WireSeams::new(vtable).register_section(&server, &connection.instructions(), None)
            {
                fr_mcp_core::diagnostics::line(format!(
                    "fr: mcp-client({server}): instructions section registration was refused: {reason}"
                ));
            }
        }
        connection
    } else {
        let connection =
            Connection::start_deferred(config, policy, Arc::new(WireSeams::new(vtable)));
        // A settled first failure is the supervisor's to report and retry
        // (the fail-soft arm); `None` means the attempt outlived the grace.
        let _first_attempt = connection.startup_within(FAIL_SOFT_STARTUP_GRACE);
        connection
    };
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
        unsafe { fr_host_link::read_host_slice(payload, payload_len) }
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

    #[test]
    fn a_refused_config_reaches_the_operator_with_its_reason() {
        // The loader can only report "setup returned null"; the reason
        // (a misspelled key, a bad reconnect ladder) would be lost, so
        // setup writes it to the diagnostic sink before refusing.
        let host = fr_wire::vtable::inert_host_exports();
        fr_mcp_core::diagnostics::capture::start();
        let poisoned_name =
            br#"{"transport":"stdio","server-name":"bad name","command":"/bin/true"}"#;
        // SAFETY: the inert vtable lives for the call and the bytes are
        // readable for their stated length.
        let refused =
            unsafe { setup(&raw const host, poisoned_name.as_ptr(), poisoned_name.len()) };
        assert!(refused.is_null(), "a poisoned server name refuses setup");
        let lines = fr_mcp_core::diagnostics::capture::lines();
        assert!(
            lines
                .iter()
                .any(|line| line.contains("serverName \"bad name\" must match")),
            "the pattern refusal must reach the sink: {lines:?}"
        );

        fr_mcp_core::diagnostics::capture::start();
        let bad_policy = br#"{"transport":"stdio","server-name":"ladder","command":"/bin/true","reconnect":{"initial-delay-ms":9000,"max-delay-ms":10}}"#;
        // SAFETY: the inert vtable lives for the call and the bytes are
        // readable for their stated length.
        let refused = unsafe { setup(&raw const host, bad_policy.as_ptr(), bad_policy.len()) };
        assert!(
            refused.is_null(),
            "an inverted backoff ladder refuses setup"
        );
        let lines = fr_mcp_core::diagnostics::capture::lines();
        assert!(
            lines
                .iter()
                .any(|line| line.contains("initial-delay-ms must be less than or equal to")),
            "the reconnect refusal must reach the sink: {lines:?}"
        );
    }

    /// A real stdio server that stalls past the grace (`sh -c 'sleep 3'`
    /// never answers the handshake, then closes): the fail-soft activation
    /// answers at the grace and the slot stops holding `Loading`; the
    /// `fail-on-startup-error` arm keeps the dsh shape, awaits the attempt
    /// and refuses with the verbatim line (PRD 19.2 条 56).
    #[test]
    fn a_stalled_server_outlives_the_fail_soft_grace_but_not_fail_on_startup_error() {
        let host = fr_wire::vtable::inert_host_exports();
        let stalled = br#"{"transport":"stdio","server-name":"stalled","command":"/bin/sh","args":["-c","sleep 3"]}"#;
        let grace = std::time::Duration::from_millis(500);

        fr_mcp_core::diagnostics::capture::start();
        let started = std::time::Instant::now();
        // SAFETY: the inert vtable lives for the call and the bytes are
        // readable for their stated length.
        let handle = unsafe { setup(&raw const host, stalled.as_ptr(), stalled.len()) };
        let elapsed = started.elapsed();
        assert!(!handle.is_null(), "the fail-soft activation succeeds");
        assert!(
            elapsed >= FAIL_SOFT_STARTUP_GRACE && elapsed < FAIL_SOFT_STARTUP_GRACE + grace,
            "the activation answers at the grace, not at the handshake: {elapsed:?}"
        );
        // SAFETY: the handle came from this setup and is torn down once.
        unsafe { teardown(handle) };

        let refusing = br#"{"transport":"stdio","server-name":"stalled","command":"/bin/sh","args":["-c","sleep 3"],"fail-on-startup-error":true}"#;
        fr_mcp_core::diagnostics::capture::start();
        let started = std::time::Instant::now();
        // SAFETY: same inert vtable and readable bytes.
        let refused = unsafe { setup(&raw const host, refusing.as_ptr(), refusing.len()) };
        let elapsed = started.elapsed();
        assert!(
            refused.is_null(),
            "fail-on-startup-error refuses a failed first attempt"
        );
        assert!(
            elapsed >= std::time::Duration::from_secs(3),
            "the awaiting arm waits for the whole attempt: {elapsed:?}"
        );
        let lines = fr_mcp_core::diagnostics::capture::lines();
        assert!(
            lines.iter().any(|line| line
                == "mcp-client(stalled): initial connection or tool synchronization failed"),
            "the verbatim refusal line reaches the sink: {lines:?}"
        );
    }
}
