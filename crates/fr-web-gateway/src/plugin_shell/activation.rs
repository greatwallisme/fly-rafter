use super::{
    EVENT_API_ATTACH, EVENT_ASSISTANT_STREAM, EVENT_BROADCAST_BASE, EVENT_PROJECTION_CHANGED,
    EVENT_SESSION_CREATED, EVENT_SESSION_DISPOSED, EVENT_SESSION_EVENT, ShellState,
    broadcast_event, broadcast_event_name, broadcast_listened_event, descriptor_json,
    has_live_client, mux_close, mux_config, mux_frame, mux_poll, projection_changed,
    register_endpoint, register_events, rpc_dispatch, start_waterfall, stream_event, take_settled,
};
use crate::mux::DEFAULT_STREAM_INBOX_BYTES;
use dougong_abi::ABI_VERSION;
use dougong_abi::HostExports;
use dougong_abi::PluginExports;
use dougong_abi::STATUS_CAPACITY;
use dougong_abi::STATUS_FAILED;
use dougong_abi::STATUS_OK;
use dougong_abi::write_out;
use serde_json::Value;
use serde_json::json;

/// The dylib artifact's plugin name.
pub const PLUGIN_NAME: &str = "fr-web-gateway";

/// Every service this artifact provides.
pub const PROVIDED_SERVICES: &[&str] = &["typertGateway"];

/// Every service this artifact injects (descriptor static edges).
pub const INJECTED_SERVICES: &[&str] = &["webServer", "connection", "remoteAccess", "webApi"];

/// Method selector: face metadata echo.
pub const METHOD_DESCRIBE: u32 = 0;

/// Method selector: one text-frame round trip.
pub const METHOD_MUX_FRAME: u32 = fr_wire::services::typert_gateway::METHOD_MUX_FRAME;

/// Method selector: register one endpoint descriptor.
pub const METHOD_REGISTER_ENDPOINT: u32 =
    fr_wire::services::typert_gateway::METHOD_REGISTER_ENDPOINT;

/// Method selector: register the forwarded-event source.
pub const METHOD_REGISTER_EVENTS: u32 = fr_wire::services::typert_gateway::METHOD_REGISTER_EVENTS;

/// Method selector: broadcast one event to answering generations.
pub const METHOD_BROADCAST_EVENT: u32 = fr_wire::services::typert_gateway::METHOD_BROADCAST_EVENT;

/// Method selector: the `$events/result` unary face.
pub const METHOD_EVENT_RESULT: u32 = fr_wire::services::typert_gateway::METHOD_EVENT_RESULT;

/// Method selector: whether an owner answering event stream is open.
pub const METHOD_HAS_LIVE_CLIENT: u32 = fr_wire::services::typert_gateway::METHOD_HAS_LIVE_CLIENT;

/// Method selector: close the `$events` generations one socket opened.
pub const METHOD_MUX_CLOSE: u32 = fr_wire::services::typert_gateway::METHOD_MUX_CLOSE;

/// Method selector: the mux transport tuning the carrier arms its socket from.
pub const METHOD_MUX_CONFIG: u32 = fr_wire::services::typert_gateway::METHOD_MUX_CONFIG;

/// Method selector: start one scoped forwarded waterfall (the answerer
/// bridge's non-blocking half).
pub const METHOD_START_WATERFALL: u32 = fr_wire::services::typert_gateway::METHOD_START_WATERFALL;

/// Method selector: drain the settled waterfalls (the answerer bridge's pull
/// half).
pub const METHOD_TAKE_SETTLED: u32 = fr_wire::services::typert_gateway::METHOD_TAKE_SETTLED;

/// Method selector: the `/api` unary RPC seat (one `RouteRequest` in, one
/// `RouteReply` out).
pub const METHOD_RPC_DISPATCH: u32 = fr_wire::services::typert_gateway::METHOD_RPC_DISPATCH;

/// Method selector: drain the queued downlink frames of the caller's live streams
/// (REQ-FR-WEB-SESSION-STREAM-2).
pub const METHOD_MUX_POLL: u32 = fr_wire::services::typert_gateway::METHOD_MUX_POLL;

/// The one host-wide live-control stream endpoint (dsh `SessionControlController`).
/// Unlike a per-session `follow`, its frames span every visible session, so the
/// gateway reserves its queue before the adapter computes the baseline.
pub(super) const CONTROL_ENDPOINT: &str = "session/control";

/// Dispatches one inbound method call.
///
/// # Errors
///
/// Returns the failure the host surfaces as `STATUS_FAILED`.
pub fn dispatch(state: &ShellState, method: u32, payload: &[u8]) -> Result<Vec<u8>, String> {
    match method {
        METHOD_DESCRIBE => describe(),
        METHOD_MUX_FRAME => mux_frame(state, payload),
        METHOD_REGISTER_ENDPOINT => register_endpoint(state, payload),
        METHOD_REGISTER_EVENTS => register_events(state, payload),
        METHOD_BROADCAST_EVENT => broadcast_event(state, payload),
        METHOD_EVENT_RESULT => Err(format!(
            "{PLUGIN_NAME}: `$events/result` is served on the /api seat, not this selector"
        )),
        METHOD_HAS_LIVE_CLIENT => has_live_client(state),
        METHOD_MUX_CLOSE => mux_close(state, payload),
        METHOD_MUX_CONFIG => mux_config(state),
        METHOD_RPC_DISPATCH => rpc_dispatch(state, payload),
        METHOD_MUX_POLL => mux_poll(state, payload),
        METHOD_START_WATERFALL => start_waterfall(state, payload),
        METHOD_TAKE_SETTLED => take_settled(state),
        other => Err(format!("unknown {PLUGIN_NAME} method {other}")),
    }
}

pub(super) fn describe() -> Result<Vec<u8>, String> {
    serde_json::to_vec(&json!({
        "name": PLUGIN_NAME,
        "service": PROVIDED_SERVICES.first().copied().unwrap_or_default(),
        "abiVersion": ABI_VERSION,
    }))
    .map_err(|error| format!("describe encode: {error}"))
}

pub(super) unsafe extern "C" fn plugin_name(out: *mut u8, cap: usize, len: *mut usize) -> i32 {
    // SAFETY: the host guarantees a `cap`-sized out-buffer and a writable
    // `len` slot (export-table contract).
    if unsafe { write_out(PLUGIN_NAME.as_bytes(), out, cap, len) } {
        STATUS_OK
    } else {
        STATUS_CAPACITY
    }
}

pub(super) unsafe extern "C" fn descriptor(out: *mut u8, cap: usize, len: *mut usize) -> i32 {
    let text = descriptor_json();
    // SAFETY: same host buffer contract as `plugin_name`.
    if unsafe { write_out(text.as_bytes(), out, cap, len) } {
        STATUS_OK
    } else {
        STATUS_CAPACITY
    }
}

pub(super) unsafe extern "C" fn setup(
    host: *const HostExports,
    config: *const u8,
    config_len: usize,
) -> *mut std::os::raw::c_void {
    let host = if host.is_null() {
        None
    } else {
        // SAFETY: the vtable contract guarantees validity for this call;
        // copying by value is the sanctioned pattern (dylib-plugin.md).
        Some(unsafe { *host })
    };
    let (inbox_bytes, heartbeat_ms) = read_gateway_config(config, config_len);
    Box::into_raw(Box::new(ShellState::new(host, inbox_bytes, heartbeat_ms)))
        .cast::<std::ffi::c_void>()
}

/// The default heartbeat interval (verbatim 2000ms) when the row omits it.
pub const DEFAULT_HEARTBEAT_INTERVAL_MS: u64 = 2_000;

/// Reads `stream-inbox-bytes` and `websocket-heartbeat-interval-ms` from the setup
/// config (defaults 262144 / 2000).
pub(super) fn read_gateway_config(config: *const u8, config_len: usize) -> (usize, u64) {
    let defaults = (DEFAULT_STREAM_INBOX_BYTES, DEFAULT_HEARTBEAT_INTERVAL_MS);
    if config.is_null() || config_len == 0 {
        return defaults;
    }
    // SAFETY: the loader-owned config buffer is valid for `setup`.
    let bytes = unsafe { fr_host_link::read_host_slice(config, config_len) };
    let Ok(value) = serde_json::from_slice::<Value>(bytes) else {
        return defaults;
    };
    let inbox = value
        .get("stream-inbox-bytes")
        .and_then(Value::as_u64)
        .and_then(|value| usize::try_from(value).ok())
        .unwrap_or(DEFAULT_STREAM_INBOX_BYTES);
    let heartbeat = value
        .get("websocket-heartbeat-interval-ms")
        .and_then(Value::as_u64)
        .filter(|ms| *ms > 0)
        .unwrap_or(DEFAULT_HEARTBEAT_INTERVAL_MS);
    (inbox, heartbeat)
}

pub(super) unsafe extern "C" fn call(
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
    let payload: &[u8] = if in_len == 0 || in_data.is_null() {
        &[]
    } else {
        // SAFETY: `in_len` is nonzero and `in_data` non-null, valid for
        // `in_len` readable bytes per the host contract.
        unsafe { fr_host_link::read_host_slice(in_data, in_len) }
    };
    // SAFETY: the handle was produced by `setup` and stays valid until
    // `teardown`; the host serializes calls per the export-table contract.
    let state = unsafe { &*(handle.cast::<ShellState>()) };
    let reply = match dispatch(state, method, payload) {
        Ok(reply) => reply,
        Err(text) => {
            let body = json!({ "error": text }).to_string();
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

pub(super) unsafe extern "C" fn on_event(
    handle: *mut std::os::raw::c_void,
    event: u32,
    _mode: u32,
    in_data: *const u8,
    in_len: usize,
    _next_available: u32,
    out: *mut u8,
    cap: usize,
    out_len: *mut usize,
) -> i32 {
    if handle.is_null() {
        return STATUS_FAILED;
    }
    // SAFETY: the handle was produced by `setup` and stays valid until
    // `teardown`; the host serializes calls per the export-table contract.
    let state = unsafe { &*(handle.cast::<ShellState>()) };
    match event {
        EVENT_API_ATTACH => match register_api_seat(state) {
            Ok(()) => {
                // SAFETY: host buffer contract.
                let _ = unsafe { write_out(br#"{"registered":true}"#, out, cap, out_len) };
                STATUS_OK
            }
            Err(error) => {
                // The dylib ABI carries no refusal text (the fr-web-api attach
                // precedent): the reason must reach stderr.
                use std::io::Write as _;
                let _ = writeln!(
                    std::io::stderr(),
                    "{PLUGIN_NAME}: /api seat attach failed: {error}"
                );
                let body = json!({ "error": error }).to_string();
                // SAFETY: host buffer contract.
                let _ = unsafe { write_out(body.as_bytes(), out, cap, out_len) };
                STATUS_FAILED
            }
        },
        // A stream endpoint's live tail rides the bus events the descriptor
        // listens for (REQ-FR-WEB-SESSION-STREAM-5). A malformed payload is a
        // warning-only diagnostic: one bad event must not end the activation.
        EVENT_SESSION_EVENT
        | EVENT_SESSION_CREATED
        | EVENT_SESSION_DISPOSED
        | EVENT_ASSISTANT_STREAM => {
            let payload: Value = if in_len == 0 || in_data.is_null() {
                Value::Null
            } else {
                // SAFETY: the host delivers `in_data` valid for `in_len` bytes.
                serde_json::from_slice(unsafe { fr_host_link::read_host_slice(in_data, in_len) })
                    .unwrap_or(Value::Null)
            };
            let reply = stream_event(state, event, &payload);
            match reply {
                Ok(text) => {
                    // SAFETY: host buffer contract.
                    let _ = unsafe { write_out(text.as_bytes(), out, cap, out_len) };
                    STATUS_OK
                }
                Err(error) => {
                    use std::io::Write as _;
                    let _ = writeln!(std::io::stderr(), "{PLUGIN_NAME}: stream event: {error}");
                    STATUS_FAILED
                }
            }
        }
        // A forwarded broadcast event (a whitelisted emit or an `api-session/*`
        // notification): broadcast it to `$events` through the same access
        // pass the `broadcast-event` face runs (the W2-d lock-order fix: the
        // broadcast origin moved from `fr-web-api`'s cross-instance require to
        // this row's own listener — same instance, no require edge).
        event if event >= EVENT_BROADCAST_BASE => {
            let Some(event_name) = broadcast_event_name(event) else {
                return STATUS_FAILED;
            };
            let payload: Value = if in_len == 0 || in_data.is_null() {
                Value::Null
            } else {
                // SAFETY: the host delivers `in_data` valid for `in_len` bytes.
                serde_json::from_slice(unsafe { fr_host_link::read_host_slice(in_data, in_len) })
                    .unwrap_or(Value::Null)
            };
            broadcast_listened_event(state, event_name, &payload);
            // SAFETY: host buffer contract.
            let _ = unsafe { write_out(br#"{"broadcasted":true}"#, out, cap, out_len) };
            STATUS_OK
        }
        // The projection broadcast runs its own access pass outside the gateway
        // lock (a per-opener `remoteAccess#allows` is an outbound require).
        EVENT_PROJECTION_CHANGED => {
            let payload: Value = if in_len == 0 || in_data.is_null() {
                Value::Null
            } else {
                // SAFETY: the host delivers `in_data` valid for `in_len` bytes.
                serde_json::from_slice(unsafe { fr_host_link::read_host_slice(in_data, in_len) })
                    .unwrap_or(Value::Null)
            };
            match projection_changed(state, &payload) {
                Ok(text) => {
                    // SAFETY: host buffer contract.
                    let _ = unsafe { write_out(text.as_bytes(), out, cap, out_len) };
                    STATUS_OK
                }
                Err(error) => {
                    use std::io::Write as _;
                    let _ = writeln!(
                        std::io::stderr(),
                        "{PLUGIN_NAME}: projection event: {error}"
                    );
                    STATUS_FAILED
                }
            }
        }
        _ => STATUS_FAILED,
    }
}

/// Registers the `/api` prefix seat on the carrier's `webServer` (the
/// `web/api/attach` moment: the listener is bound and the route table is live).
///
/// # Errors
///
/// A missing vtable or a refused registration.
pub(super) fn register_api_seat(state: &ShellState) -> Result<(), String> {
    let host = state
        .host
        .ok_or("gateway /api seat: no host vtable copied")?;
    // The carrier (`fr-web`, the `webServer` owner) dispatches every `/api`
    // request that no exact route claims to this seat's handler endpoint, so it
    // must be authorized to `require` the `typertGateway` face. A grant flows
    // from the provider (this row owns `typertGateway`) to the consumer, and it
    // must land before the route is registered so the first request sees it.
    let granted = fr_wire::services::typert_gateway::SERVICE_NAME;
    let target = fr_wire::services::web_server::SERVICE_NAME;
    // SAFETY: the copied vtable is live until teardown; both names are read-only
    // for the call.
    let status = unsafe {
        (host.grant)(
            host.host_handle,
            target.as_ptr(),
            target.len(),
            granted.as_ptr(),
            granted.len(),
        )
    };
    if status != dougong_abi::STATUS_OK {
        return Err(format!(
            "grant {granted} to {target} failed with host status {status}"
        ));
    }
    let request = json!({
        "kind": "prefix",
        "path": crate::rpc::API_PREFIX,
        "handler": { "service": PROVIDED_SERVICES[0], "method": METHOD_RPC_DISPATCH },
        "bodyMode": "buffered",
    });
    let bytes =
        serde_json::to_vec(&request).map_err(|error| format!("register-route encode: {error}"))?;
    crate::wire_faces::require(
        &host,
        fr_wire::services::web_server::SERVICE_NAME,
        fr_wire::services::web_server::METHOD_REGISTER_ROUTE,
        &bytes,
    )?;
    // The mux WebSocket carrier (appendix v3 §4.5/§11): the browser opens
    // `ws(s)://<origin>/api/remote.mux`, and the listener resolves an upgrade
    // only through its UPGRADE table — a prefix route does not serve a 101.
    // Without this seat the handshake answers 404 and the whole live transport
    // (streams, events, session follow) is unreachable from the browser.
    let upgrade = json!({
        "path": crate::rpc::MUX_UPGRADE_PATH,
        "handler": { "service": PROVIDED_SERVICES[0], "method": METHOD_MUX_FRAME },
    });
    let upgrade_bytes = serde_json::to_vec(&upgrade)
        .map_err(|error| format!("register-upgrade encode: {error}"))?;
    crate::wire_faces::require(
        &host,
        fr_wire::services::web_server::SERVICE_NAME,
        fr_wire::services::web_server::METHOD_REGISTER_UPGRADE,
        &upgrade_bytes,
    )?;
    Ok(())
}

pub(super) const unsafe extern "C" fn on_next(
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

pub(super) unsafe extern "C" fn teardown(handle: *mut std::os::raw::c_void) {
    if handle.is_null() {
        return;
    }
    // SAFETY: the handle was produced by `setup` and torn down exactly once.
    drop(unsafe { Box::from_raw(handle.cast::<ShellState>()) });
}

/// Export table for the `fr-web-gateway` dylib artifact.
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
