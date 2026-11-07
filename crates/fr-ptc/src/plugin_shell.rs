// Rust guideline compliant 2026-11-07
//! The dylib plugin shell: the descriptor, the activation, the
//! `session/event` observation arm, and the teardown.
//!
//! Slice 21a lands the observation leg only: the descriptor declares
//! the full planned dependency set as the capability basis, and the
//! one listener records the per-session sandbox-mode fold the PTC
//! calls consult before admitting a run (dsh `PtcCalls` /
//! `PolicyProcesses` read the same `sandbox/mode` durable event). The
//! transport installation, the prompt sections, and the run endpoint
//! land in the following slices inside this shell.

use std::collections::BTreeMap;

use dougong_abi::{STATUS_FAILED, STATUS_OK, write_out};
use serde_json::Value;

/// The descriptor the loader consumes: no provides yet (the
/// `set-ptc-transport` install arm and the `ptc` execute endpoint land
/// in the bridge slice), the full planned dependency set as the
/// capability basis, and the one durable-event listener (the
/// `fr-headless` `session/event` mirror precedent).
const DESCRIPTOR: &[u8] = concat!(
    "{\"name\":\"fr-ptc\",\"version\":\"",
    env!("CARGO_PKG_VERSION"),
    "\",\"provide\":[],\"inject\":[",
    "\"tools\",\"system-prompt\",\"approval\",\"sandbox\",\"working-directory\"],",
    "\"listen\":{\"session/event\":1}}"
)
.as_bytes();

/// The plugin display name (the host resolves the artifact by this
/// label at load time).
const PLUGIN_NAME: &[u8] = b"fr-ptc";

/// The local listen-table id for one landed durable session event.
const EVENT_SESSION_ID: u32 = 1;

/// The per-session sandbox-mode fold behind the observation arm (the
/// dsh `PtcCalls` call-mode view: the last `sandbox/mode` durable
/// event wins, exactly the dsh session/event fold).
#[derive(Debug, Default)]
pub struct ModeWatch {
    /// Last observed mode per session.
    modes: BTreeMap<String, String>,
}

impl ModeWatch {
    /// Opens an empty watch.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Records one durable session event (the dsh `session/event`
    /// listener arm): only `sandbox/mode` payloads with a string mode
    /// and a string session id move the fold; everything else is
    /// ignored, mirroring the dsh `event.type !== 'sandbox/mode'`
    /// early return.
    pub fn observe(&mut self, payload: &Value) {
        if payload.get("type").and_then(Value::as_str) != Some("sandbox/mode") {
            return;
        }
        let (Some(session_id), Some(mode)) = (
            payload.get("sessionId").and_then(Value::as_str),
            payload
                .get("data")
                .and_then(|data| data.get("mode"))
                .and_then(Value::as_str),
        ) else {
            return;
        };
        self.modes.insert(session_id.to_owned(), mode.to_owned());
    }

    /// The last observed mode for one session, when one landed.
    #[must_use]
    pub fn mode_of(&self, session_id: &str) -> Option<&str> {
        self.modes.get(session_id).map(String::as_str)
    }
}

/// The activation-owned state behind the opaque setup handle.
#[derive(Debug)]
pub struct ShellState {
    /// The sandbox-mode observation fold.
    mode_watch: std::sync::Mutex<ModeWatch>,
}

impl ShellState {
    /// Serves one provided-service method; slice 21a provides none, so
    /// every selector is refused.
    ///
    /// # Errors
    ///
    /// Always: the unknown-method refusal.
    pub fn serve(&self, method: u32, _payload: &[u8]) -> Result<Vec<u8>, String> {
        Err(format!("fr-ptc: unknown method {method}"))
    }

    /// The `session/event` listener entry (the listen map's id 1).
    pub fn on_session_event(&self, payload: &[u8]) {
        let Ok(value) = serde_json::from_slice::<Value>(payload) else {
            return;
        };
        let Ok(mut watch) = self.mode_watch.lock() else {
            return;
        };
        watch.observe(&value);
    }

    /// The watch view for tests and the upcoming call-admission leg.
    #[cfg(test)]
    fn watch(&self) -> std::sync::MutexGuard<'_, ModeWatch> {
        self.mode_watch
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }
}

/// Writes the plugin display name.
///
/// # Safety
///
/// The buffer contract is the host's export protocol: `cap` writable
/// bytes at `out` and a writable `out_len` slot.
pub(crate) unsafe extern "C" fn name(out: *mut u8, cap: usize, len: *mut usize) -> i32 {
    // SAFETY: the host buffer contract provides `cap` writable bytes
    // at `out` and a writable `len` slot.
    if unsafe { write_out(PLUGIN_NAME, out, cap, len) } {
        STATUS_OK
    } else {
        dougong_abi::STATUS_CAPACITY
    }
}

/// Writes the static descriptor.
///
/// # Safety
///
/// The buffer contract is the host's export protocol.
pub(crate) unsafe extern "C" fn descriptor(out: *mut u8, cap: usize, len: *mut usize) -> i32 {
    // SAFETY: the host buffer contract provides `cap` writable bytes
    // at `out` and a writable `len` slot.
    if unsafe { write_out(DESCRIPTOR, out, cap, len) } {
        STATUS_OK
    } else {
        dougong_abi::STATUS_CAPACITY
    }
}

/// The activation entry: allocates the shell state (the config
/// channel and the outbound seams land with the transport slice; a
/// null pointer signals initialization failure, the `setup` contract).
///
/// # Safety
///
/// The vtable pointer is the host's setup contract, valid for the
/// call; `config` names `config_len` readable bytes (null when absent).
pub(crate) unsafe extern "C" fn setup(
    _host: *const dougong_abi::HostExports,
    _config: *const u8,
    _config_len: usize,
) -> *mut std::os::raw::c_void {
    let state = Box::new(ShellState {
        mode_watch: std::sync::Mutex::new(ModeWatch::new()),
    });
    Box::into_raw(state).cast()
}

/// Serves one provided-service method; no service is provided yet, so
/// every selector is refused through the shell.
///
/// # Safety
///
/// The handle is this activation's own setup product; the payload and
/// output buffers follow the host's call contract.
pub(crate) unsafe extern "C" fn call(
    handle: *mut std::os::raw::c_void,
    method: u32,
    payload: *const u8,
    payload_len: usize,
    out: *mut u8,
    cap: usize,
    out_len: *mut usize,
) -> i32 {
    if handle.is_null() {
        return STATUS_FAILED;
    }
    // SAFETY: the handle came from this plugin's setup and outlives
    // the call; the payload slice borrows the caller's bytes for the
    // call window only.
    let state = unsafe { &*handle.cast::<ShellState>() };
    let body = if payload.is_null() {
        &[]
    } else {
        // SAFETY: the caller contract keeps the payload readable for
        // `payload_len` for the duration of the call.
        unsafe { std::slice::from_raw_parts(payload, payload_len) }
    };
    match state.serve(method, body) {
        Ok(bytes) => {
            // SAFETY: the host buffer contract provides `cap` writable
            // bytes at `out` and a writable `out_len` slot.
            if unsafe { write_out(&bytes, out, cap, out_len) } {
                STATUS_OK
            } else {
                dougong_abi::STATUS_CAPACITY
            }
        }
        Err(detail) => {
            // SAFETY: same buffer contract as the success arm.
            if unsafe { write_out(detail.as_bytes(), out, cap, out_len) } {
                STATUS_FAILED
            } else {
                dougong_abi::STATUS_CAPACITY
            }
        }
    }
}

/// The event entry: the `session/event` observation arm answers the
/// empty JSON object (the listener carries no chain value).
///
/// # Safety
///
/// The handle and buffer contract are the host's event protocol.
pub(crate) unsafe extern "C" fn on_event(
    handle: *mut std::os::raw::c_void,
    event: u32,
    _mode: u32,
    payload: *const u8,
    payload_len: usize,
    _next_available: u32,
    out: *mut u8,
    cap: usize,
    out_len: *mut usize,
) -> i32 {
    if !handle.is_null() && event == EVENT_SESSION_ID {
        // SAFETY: the host serializes foreign entries on the handle and
        // keeps the payload readable for `payload_len`.
        let state = unsafe { &*handle.cast::<ShellState>() };
        let body = if payload.is_null() {
            &[]
        } else {
            // SAFETY: same payload contract as `call`.
            unsafe { std::slice::from_raw_parts(payload, payload_len) }
        };
        state.on_session_event(body);
    }
    // SAFETY: the host buffer contract provides `cap` writable bytes
    // at `out` and a writable `out_len` slot.
    if unsafe { write_out(b"{}", out, cap, out_len) } {
        STATUS_OK
    } else {
        dougong_abi::STATUS_CAPACITY
    }
}

/// The deferred-continuation entry: no waterfall is declared, so the
/// host never defers to this plugin; refuse loudly if it ever does.
///
/// # Safety
///
/// The buffer contract is the host's export protocol.
pub(crate) unsafe extern "C" fn on_next(
    _handle: *mut std::os::raw::c_void,
    _event: u32,
    _chain_status: i32,
    _data: *const u8,
    _len: usize,
    out: *mut u8,
    cap: usize,
    out_len: *mut usize,
) -> i32 {
    let detail = b"fr-ptc: unexpected waterfall continuation";
    // SAFETY: the host buffer contract provides `cap` writable bytes
    // at `out` and a writable `out_len` slot; the literal fits any
    // retry the host attempts.
    if unsafe { write_out(detail, out, cap, out_len) } {
        STATUS_FAILED
    } else {
        dougong_abi::STATUS_CAPACITY
    }
}

/// The teardown entry: exactly once per successful setup.
///
/// # Safety
///
/// The handle is this plugin's own setup product, taken back exactly
/// once here.
pub(crate) unsafe extern "C" fn teardown(handle: *mut std::ffi::c_void) {
    if handle.is_null() {
        return;
    }
    // SAFETY: the host calls teardown exactly once after every
    // reference to the handle drained; the box returns the state the
    // setup entry allocated.
    drop(unsafe { Box::from_raw(handle.cast::<ShellState>()) });
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn watch_records_only_sandbox_mode() {
        let mut watch = ModeWatch::new();
        watch.observe(&json!({"type": "turn/start", "sessionId": "s1", "data": {}}));
        assert_eq!(watch.mode_of("s1"), None);
        watch.observe(&json!({
            "type": "sandbox/mode",
            "sessionId": "s1",
            "data": {"mode": "workspace-write"},
            "seq": 3
        }));
        assert_eq!(watch.mode_of("s1"), Some("workspace-write"));
        // A later override wins, the dsh fold order.
        watch.observe(
            &json!({"type": "sandbox/mode", "sessionId": "s1", "data": {"mode": "read-only"}}),
        );
        assert_eq!(watch.mode_of("s1"), Some("read-only"));
        // Other sessions stay isolated.
        assert_eq!(watch.mode_of("s2"), None);
        // Malformed payloads are ignored, never panic.
        watch.observe(&json!({"type": "sandbox/mode"}));
        watch.observe(
            &json!({"type": "sandbox/mode", "sessionId": 7, "data": {"mode": "read-only"}}),
        );
        watch.observe(&json!({"no": "type"}));
        assert_eq!(watch.mode_of("s1"), Some("read-only"));
    }

    #[test]
    fn shell_serves_no_methods_yet() {
        let state = ShellState {
            mode_watch: std::sync::Mutex::new(ModeWatch::new()),
        };
        let _ = state.serve(0, b"{}").unwrap_err();
        state.on_session_event(
            &serde_json::to_vec(&json!({
                "type": "sandbox/mode",
                "sessionId": "s9",
                "data": {"mode": "danger-full-access"}
            }))
            .unwrap_or_default(),
        );
        assert_eq!(state.watch().mode_of("s9"), Some("danger-full-access"));
    }
}
