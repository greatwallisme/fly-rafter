//! The C-ABI dylib plugin shell for `fr-session-stats` (dsh
//! `@deepseek-ai/dsh-session-stats` 1:1).
//!
//! The artifact provides the `session-stats` service and wires itself into the
//! assembly at `setup`: it grants the `session-projections` relay the fold-call
//! right over its projection-unit endpoints (Q110′A′, the permission-presets
//! precedent), then registers the `sessionStats` unit (stateVersion 1). The
//! descriptor injects `session-projections` (its one static edge); it listens
//! for nothing (the fold catches up over the relay's cold-read, the
//! fr-token-meter precedent).

use dougong_abi::{ABI_VERSION, HostExports, STATUS_CAPACITY, STATUS_FAILED, STATUS_OK, write_out};
use fr_wire::event::SessionEvent;
use serde_json::{Value, json};

use crate::projection::{SessionStatsState, fold_from};

/// The provided-service name (the relay's registration names it).
pub const SERVICE_NAME: &str = fr_wire::services::session_stats::SERVICE_NAME;

/// The dylib artifact's plugin name.
pub const PLUGIN_NAME: &str = "fr-session-stats";

/// Method selector: shell metadata echo (`{}`).
pub const METHOD_DESCRIBE: u32 = fr_wire::services::session_stats::METHOD_DESCRIBE;
/// Method selector: fold the `sessionStats` unit (stateVersion 1).
pub const METHOD_FOLD: u32 = fr_wire::services::session_stats::METHOD_FOLD;
/// Method selector: the `sessionStats` unit's wire view.
pub const METHOD_VIEW: u32 = fr_wire::services::session_stats::METHOD_VIEW;

/// The descriptor the loader consumes: provides `session-stats`, injects the
/// projection relay, and listens for nothing.
const DESCRIPTOR: &[u8] = concat!(
    "{\"name\":\"fr-session-stats\",\"version\":\"",
    env!("CARGO_PKG_VERSION"),
    "\",\"provide\":[\"session-stats\"],\"inject\":[\"session-projections\"],\"listen\":{}}"
)
.as_bytes();

/// One copied host vtable with the outbound arms this shell uses: require (the
/// registration round trip) and grant (the relay's fold-call right).
#[derive(Debug, Clone, Copy)]
pub struct HostLink {
    host: HostExports,
}

// SAFETY: the ABI vtable contract allows require/grant from any plugin thread,
// concurrently; the copy stays valid until this activation's `teardown`
// returns, and this shell never outlives its activation.
unsafe impl Send for HostLink {}

// SAFETY: sharing one copy only issues concurrent vtable calls, which the same
// contract explicitly allows.
unsafe impl Sync for HostLink {}

impl HostLink {
    /// Wraps a vtable copied at `setup`.
    const fn new(host: HostExports) -> Self {
        Self { host }
    }

    /// Grants `target`'s provider the right to require `granted` (D31;
    /// fail-closed statuses surface to the caller).
    fn grant(&self, target: &str, granted: &str) -> Result<(), String> {
        // SAFETY: the copied vtable is live until this activation's `teardown`
        // returns; both name buffers live for the call.
        let status = unsafe {
            (self.host.grant)(
                self.host.host_handle,
                target.as_ptr(),
                target.len(),
                granted.as_ptr(),
                granted.len(),
            )
        };
        if status == STATUS_OK {
            Ok(())
        } else {
            Err(format!(
                "grant {granted} to {target} failed with host status {status}"
            ))
        }
    }

    /// Performs one synchronous cross-plugin call (growable buffer protocol).
    fn require(&self, service: &str, method: u32, payload: &[u8]) -> Result<Vec<u8>, String> {
        let mut cap = fr_wire::outbound::INITIAL_REPLY_CAPACITY;
        loop {
            let mut buf = vec![0_u8; cap];
            let mut len = 0_usize;
            // SAFETY: same vtable lifetime contract as `grant`; buffers are
            // caller-owned per the export-table contract.
            let status = unsafe {
                (self.host.require)(
                    self.host.host_handle,
                    service.as_ptr(),
                    service.len(),
                    method,
                    payload.as_ptr(),
                    payload.len(),
                    buf.as_mut_ptr(),
                    buf.len(),
                    &raw mut len,
                )
            };
            if status == STATUS_CAPACITY {
                if cap >= fr_wire::outbound::MAX_REPLY_CAPACITY {
                    return Err(format!(
                        "reply still exceeds {} bytes",
                        fr_wire::outbound::MAX_REPLY_CAPACITY
                    ));
                }
                cap = cap.saturating_mul(2);
                continue;
            }
            buf.truncate(len);
            if status == STATUS_OK {
                return Ok(buf);
            }
            return Err(format!(
                "require {service}.{method} failed with host status {status}: {}",
                String::from_utf8_lossy(&buf)
            ));
        }
    }
}

/// The shell state.
///
/// The unit holds no per-session state and makes no outbound calls after
/// `setup` — every fold is a pure pass over the log the relay hands — so the
/// copied vtable is needed only during registration.
pub struct ShellState;

impl std::fmt::Debug for ShellState {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ShellState").finish_non_exhaustive()
    }
}

impl ShellState {
    /// Wires the registration sequence over one copied vtable; `None` declines
    /// the activation fail-closed (any grant or registration refusal leaves the
    /// assembly without the unit rather than a half-wired one).
    #[must_use]
    pub fn try_new(link: Option<HostLink>) -> Option<Self> {
        let link = link?;
        link.grant(
            fr_wire::services::session_projections::SERVICE_NAME,
            SERVICE_NAME,
        )
        .ok()?;
        let registration = json!({
            "key": "sessionStats",
            "stateVersion": 1,
            "fold": { "service": SERVICE_NAME, "method": METHOD_FOLD },
            "view": { "service": SERVICE_NAME, "method": METHOD_VIEW },
        });
        let bytes = serde_json::to_vec(&registration).ok()?;
        link.require(
            fr_wire::services::session_projections::SERVICE_NAME,
            fr_wire::services::session_projections::METHOD_REGISTER,
            &bytes,
        )
        .ok()?;
        Some(Self)
    }
}

impl ShellState {
    /// Serves one method invocation against the shell state (the `call`
    /// export's pure face, so the surface stays testable).
    ///
    /// # Errors
    ///
    /// Returns the failure text the host surfaces as `STATUS_FAILED`.
    pub fn serve(&mut self, method: u32, payload: &[u8]) -> Result<Vec<u8>, String> {
        match method {
            METHOD_DESCRIBE => {
                let _ = payload;
                Ok(serde_json::to_vec(&json!({
                    "name": PLUGIN_NAME,
                    "service": SERVICE_NAME,
                    "abiVersion": ABI_VERSION,
                }))
                .unwrap_or_default())
            }
            METHOD_FOLD => serve_fold(payload),
            METHOD_VIEW => serve_view(payload, view_state),
            other => Err(format!("unknown session-stats method {other}")),
        }
    }
}

/// The `sessionStats` unit's wire view (the dsh `wire.view`): the eight
/// published totals, and nothing of the fold's boundary state.
fn view_state(state: &Value) -> Result<Value, String> {
    let parsed: SessionStatsState = serde_json::from_value(state.clone())
        .map_err(|error| format!("sessionStats view state decode: {error}"))?;
    serde_json::to_value(parsed.totals)
        .map_err(|error| format!("sessionStats view encode: {error}"))
}

/// The fold endpoint: the relay hands the full log, the endpoint answers the
/// unit state (Q110′A′: no outbound requires inside).
///
/// # Errors
///
/// The payload decode refusal.
fn serve_fold(payload: &[u8]) -> Result<Vec<u8>, String> {
    let request: Value = serde_json::from_slice(payload)
        .map_err(|error| format!("fold payload must be JSON: {error}"))?;
    let seed = request
        .get("seed")
        .filter(|value| !value.is_null())
        .and_then(|value| serde_json::from_value::<SessionStatsState>(value.clone()).ok())
        .unwrap_or_default();
    let from_seq = request.get("fromSeq").and_then(Value::as_i64);
    let events = request
        .get("events")
        .and_then(Value::as_array)
        .ok_or_else(|| "fold payload requires an events array".to_owned())?;
    let events: Vec<SessionEvent> = events
        .iter()
        .filter(|raw| {
            !from_seq.is_some_and(|from| {
                raw.get("seq")
                    .and_then(Value::as_i64)
                    .is_some_and(|seq| seq <= from)
            })
        })
        .map(|raw| {
            serde_json::from_value(raw.clone())
                .map_err(|error| format!("session event decode failed: {error}"))
        })
        .collect::<Result<_, _>>()?;
    let state = fold_from(seed, &events);
    Ok(serde_json::to_vec(&json!({ "state": state })).unwrap_or_default())
}

/// Serves one view call: applies `view` to the push state and answers
/// `{value}` (the dsh `wire.view` crop, executed on the owner side).
///
/// # Errors
///
/// The payload decode refusal, or the view's own state-shape refusal.
fn serve_view(
    payload: &[u8],
    view: impl Fn(&Value) -> Result<Value, String>,
) -> Result<Vec<u8>, String> {
    let request: Value = serde_json::from_slice(payload)
        .map_err(|error| format!("view payload must be JSON: {error}"))?;
    let state = request
        .get("state")
        .cloned()
        .ok_or_else(|| "projection view requires a state".to_owned())?;
    let reply = json!({ "value": view(&state)? });
    serde_json::to_vec(&reply).map_err(|error| format!("view reply encode failed: {error}"))
}

unsafe extern "C" fn plugin_name(out: *mut u8, cap: usize, len: *mut usize) -> i32 {
    // SAFETY: the host guarantees a `cap`-sized out-buffer and a writable `len`
    // slot (export-table contract).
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

unsafe extern "C" fn setup(
    host: *const HostExports,
    _config: *const u8,
    _config_len: usize,
) -> *mut std::os::raw::c_void {
    let link = if host.is_null() {
        None
    } else {
        // SAFETY: the vtable contract guarantees validity for this call;
        // copying by value is the sanctioned pattern (dylib-plugin.md).
        Some(HostLink::new(unsafe { *host }))
    };
    // Fail-closed: a refused registration declines the activation.
    ShellState::try_new(link).map_or(std::ptr::null_mut(), |state| {
        Box::into_raw(Box::new(state)).cast::<std::ffi::c_void>()
    })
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
    // The host contract delivers `in_data` valid for `in_len` readable bytes;
    // an empty payload arrives as null/0 and never dereferences the pointer,
    // which `from_raw_parts` requires non-null even for a zero-length slice.
    let payload: &[u8] = if in_len == 0 || in_data.is_null() {
        &[]
    } else {
        // SAFETY: `in_len` is nonzero and `in_data` non-null here, valid for
        // `in_len` readable bytes per the host contract.
        unsafe { std::slice::from_raw_parts(in_data, in_len) }
    };
    // SAFETY: the handle was produced by `setup` and is valid until the
    // matching `teardown`, which the host never overlaps with a call.
    let state = unsafe { &mut *(handle.cast::<ShellState>()) };
    match state.serve(method, payload) {
        Ok(reply) => {
            // SAFETY: host buffer contract.
            if unsafe { write_out(&reply, out, cap, out_len) } {
                STATUS_OK
            } else {
                STATUS_CAPACITY
            }
        }
        Err(message) => {
            let body = serde_json::json!({ "error": message }).to_string();
            // SAFETY: host buffer contract.
            let _ = unsafe { write_out(body.as_bytes(), out, cap, out_len) };
            STATUS_FAILED
        }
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
    // No listeners are declared; the descriptor's listen map stays empty, so
    // the host never routes events here.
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
    // Reclaim the state; the kernel reverses the registrations LIFO on
    // withdrawal before this runs.
    // SAFETY: the handle was produced by `setup` and torn down exactly once.
    drop(unsafe { Box::from_raw(handle.cast::<ShellState>()) });
}

/// Export table for the fr-session-stats dylib artifact; the host resolves this
/// symbol by name at load time.
#[unsafe(no_mangle)]
pub static DOUGONG_PLUGIN_EXPORTS: dougong_abi::PluginExports = dougong_abi::PluginExports {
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
    use super::*;
    use fr_wire::content::RawObject;
    use std::sync::Mutex;

    /// One recorded outbound require.
    #[derive(Debug, Clone)]
    struct Outbound {
        service: String,
        method: u32,
        payload: Value,
    }

    /// A fake host recording every grant and require.
    struct FakeHost {
        grants: Mutex<Vec<(String, String)>>,
        requires: Mutex<Vec<Outbound>>,
    }

    impl FakeHost {
        fn new() -> Self {
            Self {
                grants: Mutex::new(Vec::new()),
                requires: Mutex::new(Vec::new()),
            }
        }

        fn handle(&self) -> *mut std::os::raw::c_void {
            std::ptr::from_ref(self)
                .cast::<std::ffi::c_void>()
                .cast_mut()
        }
    }

    unsafe extern "C" fn fake_grant(
        host: *mut std::os::raw::c_void,
        target: *const u8,
        target_len: usize,
        granted: *const u8,
        granted_len: usize,
    ) -> i32 {
        // SAFETY: the fake vtable's own contract — the handle is the FakeHost
        // reference the test set; both name buffers are valid for their
        // lengths.
        let host = unsafe { &*host.cast::<FakeHost>() };
        // SAFETY: same buffer contract as the vtable.
        let target = unsafe {
            String::from_utf8_lossy(std::slice::from_raw_parts(target, target_len)).into_owned()
        };
        // SAFETY: same buffer contract as `target`.
        let granted = unsafe {
            String::from_utf8_lossy(std::slice::from_raw_parts(granted, granted_len)).into_owned()
        };
        host.grants.lock().expect("lock").push((target, granted));
        STATUS_OK
    }

    unsafe extern "C" fn fake_require(
        host: *mut std::os::raw::c_void,
        service: *const u8,
        service_len: usize,
        method: u32,
        in_data: *const u8,
        in_len: usize,
        out: *mut u8,
        cap: usize,
        out_len: *mut usize,
    ) -> i32 {
        // SAFETY: the fake vtable's own contract — the handle is the FakeHost
        // reference the test set; the name buffer is valid for `service_len`.
        let host = unsafe { &*host.cast::<FakeHost>() };
        // SAFETY: the name buffer is valid for `service_len`.
        let service = unsafe {
            String::from_utf8_lossy(std::slice::from_raw_parts(service, service_len)).into_owned()
        };
        let payload: Value = if in_len == 0 || in_data.is_null() {
            Value::Null
        } else {
            // SAFETY: nonzero length with a non-null pointer, valid for
            // `in_len` bytes.
            serde_json::from_slice(unsafe { std::slice::from_raw_parts(in_data, in_len) })
                .unwrap_or(Value::Null)
        };
        host.requires.lock().expect("lock").push(Outbound {
            service,
            method,
            payload,
        });
        // SAFETY: caller-owned out-buffer contract.
        if unsafe { write_out(br"{}", out, cap, out_len) } {
            STATUS_OK
        } else {
            STATUS_CAPACITY
        }
    }

    unsafe extern "C" fn noop_emit(
        _host: *mut std::ffi::c_void,
        _event: *const u8,
        _event_len: usize,
        _payload: *const u8,
        _payload_len: usize,
    ) -> i32 {
        STATUS_FAILED
    }

    unsafe extern "C" fn noop_dispatch(
        _host: *mut std::ffi::c_void,
        _event: *const u8,
        _event_len: usize,
        _mode: u32,
        _payload: *const u8,
        _payload_len: usize,
        _out_buf: *mut u8,
        _cap: usize,
        _out_len: *mut usize,
    ) -> i32 {
        STATUS_FAILED
    }

    fn linked_state() -> (ShellState, std::sync::Arc<FakeHost>) {
        let host = std::sync::Arc::new(FakeHost::new());
        let exports = HostExports {
            host_handle: host.handle(),
            require: fake_require,
            grant: fake_grant,
            emit: noop_emit,
            dispatch: noop_dispatch,
            realm_spawn: fr_wire::vtable::realm_stubs::spawn,
            realm_retire: fr_wire::vtable::realm_stubs::retire,
            realm_require: fr_wire::vtable::realm_stubs::require,
            ..fr_wire::vtable::inert_host_exports()
        };
        let state = ShellState::try_new(Some(HostLink::new(exports)))
            .expect("the wiring sequence completes");
        (state, host)
    }

    #[test]
    fn descriptor_declares_service_inject_and_quiet_listen() {
        let parsed: Value = serde_json::from_slice(DESCRIPTOR).expect("descriptor is JSON");
        assert_eq!(parsed["name"], PLUGIN_NAME);
        assert_eq!(parsed["version"], env!("CARGO_PKG_VERSION"));
        assert_eq!(parsed["provide"], json!(["session-stats"]));
        assert_eq!(parsed["inject"], json!(["session-projections"]));
        assert_eq!(parsed["listen"], json!({}));
    }

    #[test]
    fn method_constants_match_the_fr_wire_table() {
        assert_eq!(SERVICE_NAME, fr_wire::services::session_stats::SERVICE_NAME);
        assert_eq!(
            METHOD_DESCRIBE,
            fr_wire::services::session_stats::METHOD_DESCRIBE
        );
        assert_eq!(METHOD_FOLD, fr_wire::services::session_stats::METHOD_FOLD);
        assert_eq!(METHOD_VIEW, fr_wire::services::session_stats::METHOD_VIEW);
    }

    /// The setup wiring order: the relay's fold-call grant first, then the one
    /// unit registration with the dsh key and state version.
    #[test]
    fn setup_grants_then_registers_one_unit() {
        let (_state, host) = linked_state();
        {
            let grants = host.grants.lock().expect("lock");
            assert_eq!(
                *grants,
                vec![(
                    fr_wire::services::session_projections::SERVICE_NAME.to_owned(),
                    SERVICE_NAME.to_owned()
                )]
            );
        }
        let registration = {
            let requires = host.requires.lock().expect("lock");
            assert_eq!(requires.len(), 1, "exactly one registration");
            requires[0].clone()
        };
        assert_eq!(registration.service, "session-projections");
        assert_eq!(
            registration.method,
            fr_wire::services::session_projections::METHOD_REGISTER
        );
        assert_eq!(registration.payload["key"], json!("sessionStats"));
        assert_eq!(registration.payload["stateVersion"], json!(1));
        assert_eq!(
            registration.payload["fold"],
            json!({"service": SERVICE_NAME, "method": METHOD_FOLD})
        );
        assert_eq!(
            registration.payload["view"],
            json!({"service": SERVICE_NAME, "method": METHOD_VIEW})
        );
    }

    fn seq(value: u64) -> fr_wire::SessionSeq {
        fr_wire::SessionSeq::new(value).unwrap_or_else(|e| panic!("seq {value}: {e}"))
    }

    fn step_event(seq_value: u64, kind: &'static str, time: i64) -> fr_wire::event::SessionEvent {
        let bounds = fr_wire::event::StepBoundsData {
            turn: 1,
            step: 0,
            extra: RawObject::new(),
        };
        let data = if kind == "start" {
            fr_wire::event::SessionEventData::StepStart(bounds)
        } else {
            fr_wire::event::SessionEventData::StepEnd(bounds)
        };
        fr_wire::event::SessionEvent {
            seq: seq(seq_value),
            time,
            data,
            ignorable: None,
            surface_op: None,
            source_event_seqs: None,
        }
    }

    fn assistant_event(seq_value: u64, time: i64) -> fr_wire::event::SessionEvent {
        fr_wire::event::SessionEvent {
            seq: seq(seq_value),
            time,
            data: fr_wire::event::SessionEventData::AssistantMessage(
                fr_wire::event::AssistantMessageData {
                    turn: 1,
                    step: 0,
                    message: fr_wire::message::Message::Known(Box::new(
                        fr_wire::message::KnownMessage::Assistant {
                            id: fr_wire::ids::MessageId::new("a"),
                            content: vec![fr_wire::content::ContentBlock::Known(
                                fr_wire::content::KnownContentBlock::Text {
                                    text: "hi".to_owned(),
                                },
                            )],
                            source: fr_wire::message::MessageSource::Known(
                                fr_wire::message::KnownMessageSource::Model {
                                    provider: "p".to_owned(),
                                    model: "m".to_owned(),
                                    replay_state: None,
                                    extra: RawObject::new(),
                                },
                            ),
                            extra: RawObject::new(),
                        },
                    )),
                    stream: Vec::new(),
                    usage: None,
                    interrupted: None,
                    extra: RawObject::new(),
                },
            ),
            ignorable: None,
            surface_op: None,
            source_event_seqs: None,
        }
    }

    /// The fold endpoint answers `{state}` over the full log and counts a
    /// closed step.
    #[test]
    fn fold_endpoint_answers_the_unit_state() {
        let (mut state, _host) = linked_state();
        let events = vec![
            serde_json::to_value(step_event(1, "start", 100)).expect("start"),
            serde_json::to_value(assistant_event(2, 200)).expect("assistant"),
            serde_json::to_value(step_event(3, "end", 300)).expect("end"),
        ];
        let payload = json!({ "events": events }).to_string();
        let reply = state.serve(METHOD_FOLD, payload.as_bytes()).expect("fold");
        let reply: Value = serde_json::from_slice(&reply).expect("json");
        assert_eq!(reply["state"]["totals"]["turns"], json!(1));
        assert_eq!(reply["state"]["totals"]["steps"], json!(1));
        assert_eq!(reply["state"]["totals"]["llmMs"], json!(100));
    }

    /// The view crops the fold state to the eight published totals.
    #[test]
    fn view_crops_to_the_published_totals() {
        let (mut state, _host) = linked_state();
        let payload = json!({
            "state": {
                "totals": { "turns": 2, "steps": 3, "llmMs": 10, "toolMs": 20,
                            "ttftMs": 30, "ttftSteps": 4, "decodeMs": 40, "decodeTokens": 50 },
                "lastTurn": 2,
                "openStep": null,
                "pendingCalls": { "c1": 5 },
            },
        })
        .to_string();
        let reply = state.serve(METHOD_VIEW, payload.as_bytes()).expect("view");
        let reply: Value = serde_json::from_slice(&reply).expect("json");
        assert_eq!(reply["value"]["turns"], json!(2));
        assert_eq!(reply["value"]["decodeTokens"], json!(50));
        assert!(
            reply["value"].get("pendingCalls").is_none(),
            "boundary state stays behind"
        );
    }

    #[test]
    fn unknown_methods_fail_with_text() {
        let (mut state, _host) = linked_state();
        let failure = state.serve(999, b"{}").expect_err("unknown method");
        assert_eq!(failure, "unknown session-stats method 999");
    }

    #[test]
    fn the_describe_echo_names_the_service() {
        let (mut state, _host) = linked_state();
        let reply = state.serve(METHOD_DESCRIBE, b"{}").expect("describe");
        let reply: Value = serde_json::from_slice(&reply).expect("json");
        assert_eq!(reply["service"], json!(SERVICE_NAME));
        assert_eq!(reply["name"], json!(PLUGIN_NAME));
    }
}
