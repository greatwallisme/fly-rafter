// Rust guideline compliant 2026-12-23
//! The C-ABI dylib shell and service dispatch for `fr-workflow-studio`.

use std::ffi::c_void;
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

use dougong_abi::{
    ABI_VERSION, HostExports, PluginExports, STATUS_CAPACITY, STATUS_FAILED, STATUS_OK, write_out,
};
use fr_host_link::HostLink;
use fr_wire::services::commands;
use fr_wire::services::tui_view::{self, FrameRequest, Key, Mouse};
use serde_json::{Value, json};

use crate::state::StudioState;

/// The plugin name.
pub const PLUGIN_NAME: &str = "fr-workflow-studio";
/// The provided service name.
pub const SERVICE_NAME: &str = "workflow-studio";
/// Service methods.
pub const METHOD_DESCRIBE: u32 = 0;
/// Frame build endpoint.
pub const METHOD_FRAME: u32 = 1;
/// Key endpoint.
pub const METHOD_KEY: u32 = 2;
/// Mouse endpoint.
pub const METHOD_MOUSE: u32 = 3;
/// `/workflows` command endpoint.
pub const METHOD_COMMAND: u32 = 4;
/// Host-initiated close notification endpoint.
pub const METHOD_CLOSE: u32 = 5;

const SURFACE_ID: &str = "workflow-studio";

const DESCRIPTOR: &str = concat!(
    "{\"name\":\"fr-workflow-studio\",\"version\":\"",
    env!("CARGO_PKG_VERSION"),
    "\",\"provide\":[\"workflow-studio\"],\"inject\":[",
    "\"tui-view\",\"commands\",\"workflowLibrary\",\"workflowEngine\",",
    "\"session-persistence\",\"working-directory\"],\"listen\":{",
    "\"workflow/start\":1,\"workflow/phase\":2,\"workflow/log\":3,",
    "\"workflow/agent-start\":4,\"workflow/agent-end\":5,\"workflow/end\":6,",
    "\"session/event\":7,\"session/disposed\":8}}"
);

struct ShellState {
    link: HostLink,
    state: Mutex<StudioState>,
    open: AtomicBool,
    surface_token: u64,
    command_token: u64,
}

fn now_ms() -> i64 {
    i64::try_from(
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |duration| duration.as_millis()),
    )
    .unwrap_or(0)
}

fn require_json(
    link: &HostLink,
    service: &str,
    method: u32,
    payload: &Value,
) -> Result<Value, String> {
    let bytes = serde_json::to_vec(payload)
        .map_err(|error| format!("workflow-studio payload encode failed: {error}"))?;
    let reply = link.require(service, method, &bytes)?;
    serde_json::from_slice(&reply)
        .map_err(|error| format!("workflow-studio reply decode failed: {error}"))
}

unsafe extern "C" fn plugin_name(out: *mut u8, cap: usize, len: *mut usize) -> i32 {
    // SAFETY: host buffer contract.
    if unsafe { write_out(PLUGIN_NAME.as_bytes(), out, cap, len) } {
        STATUS_OK
    } else {
        STATUS_CAPACITY
    }
}

unsafe extern "C" fn descriptor(out: *mut u8, cap: usize, len: *mut usize) -> i32 {
    // SAFETY: host buffer contract.
    if unsafe { write_out(DESCRIPTOR.as_bytes(), out, cap, len) } {
        STATUS_OK
    } else {
        STATUS_CAPACITY
    }
}

unsafe extern "C" fn setup(
    host: *const HostExports,
    _config: *const u8,
    _config_len: usize,
) -> *mut c_void {
    if host.is_null() {
        return std::ptr::null_mut();
    }
    // SAFETY: host exports pointer is valid for setup; copied by value.
    let link = HostLink::new(unsafe { *host });
    for target in [commands::SERVICE_NAME, tui_view::SERVICE_NAME] {
        if let Err(error) = link.grant(target, SERVICE_NAME) {
            eprintln!("fr: {PLUGIN_NAME}: activation refused: grant to {target}: {error}");
            return std::ptr::null_mut();
        }
    }
    let endpoint = |method: u32| {
        json!({
            "service": SERVICE_NAME,
            "method": method,
        })
    };
    let surface = json!({
        "id": SURFACE_ID,
        "title": "Workflow Studio",
        "frame": endpoint(METHOD_FRAME),
        "key": endpoint(METHOD_KEY),
        "mouse": endpoint(METHOD_MOUSE),
        "close": endpoint(METHOD_CLOSE),
    });
    let surface_token = match require_json(
        &link,
        tui_view::SERVICE_NAME,
        tui_view::METHOD_REGISTER,
        &surface,
    ) {
        Ok(reply) => reply.get("token").and_then(Value::as_u64).unwrap_or(0),
        Err(error) => {
            eprintln!("fr: {PLUGIN_NAME}: activation refused: register surface: {error}");
            return std::ptr::null_mut();
        }
    };
    let command = json!({
        "name": "workflows",
        "description": "Open Workflow Studio for this session's workflow runs",
        "endpoint": endpoint(METHOD_COMMAND),
    });
    let command_token = match require_json(
        &link,
        commands::SERVICE_NAME,
        commands::METHOD_REGISTER,
        &command,
    ) {
        Ok(reply) => reply.get("token").and_then(Value::as_u64).unwrap_or(0),
        Err(error) => {
            eprintln!("fr: {PLUGIN_NAME}: activation refused: register /workflows: {error}");
            if surface_token != 0 {
                let _ = require_json(
                    &link,
                    tui_view::SERVICE_NAME,
                    tui_view::METHOD_UNREGISTER,
                    &json!({ "token": surface_token }),
                );
            }
            return std::ptr::null_mut();
        }
    };
    Box::into_raw(Box::new(ShellState {
        link,
        state: Mutex::new(StudioState::default()),
        open: AtomicBool::new(false),
        surface_token,
        command_token,
    }))
    .cast::<c_void>()
}

unsafe extern "C" fn call(
    handle: *mut c_void,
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
        // SAFETY: in_len is nonzero and in_data is valid for in_len bytes.
        unsafe { fr_host_link::read_host_slice(in_data, in_len) }
    };
    // SAFETY: handle came from setup and is live until teardown.
    let shell = unsafe { &*handle.cast::<ShellState>() };
    let reply = serve_call(shell, method, payload);
    match reply {
        Ok(bytes) => {
            // SAFETY: host buffer contract.
            if unsafe { write_out(&bytes, out, cap, out_len) } {
                STATUS_OK
            } else {
                STATUS_CAPACITY
            }
        }
        Err(detail) => {
            let body = json!({ "error": detail }).to_string();
            // SAFETY: host buffer contract.
            if unsafe { write_out(body.as_bytes(), out, cap, out_len) } {
                STATUS_FAILED
            } else {
                STATUS_CAPACITY
            }
        }
    }
}

#[expect(
    clippy::too_many_lines,
    reason = "one ordered dispatch covers the surface endpoints plus describe and close"
)]
fn serve_call(shell: &ShellState, method: u32, payload: &[u8]) -> Result<Vec<u8>, String> {
    match method {
        METHOD_DESCRIBE => serde_json::to_vec(&json!({
            "name": PLUGIN_NAME,
            "service": SERVICE_NAME,
            "abiVersion": ABI_VERSION,
        }))
        .map_err(|error| error.to_string()),
        METHOD_FRAME => {
            let request: FrameRequest = serde_json::from_slice(payload)
                .map_err(|error| format!("workflow-studio frame decode failed: {error}"))?;
            let mut state = shell
                .state
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            let reply = state.frame(
                &shell.link,
                request.width,
                request.height,
                request.now_ms,
                request.revision,
            );
            drop(state);
            serde_json::to_vec(&reply)
                .map_err(|error| format!("workflow-studio frame encode failed: {error}"))
        }
        METHOD_KEY => {
            let value: Value = serde_json::from_slice(payload)
                .map_err(|error| format!("workflow-studio key decode failed: {error}"))?;
            let session = value.get("sessionId").and_then(Value::as_str).unwrap_or("");
            let key: Key = serde_json::from_value(value.get("key").cloned().unwrap_or(Value::Null))
                .map_err(|error| format!("workflow-studio key payload invalid: {error}"))?;
            let mut state = shell
                .state
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            let reply = state.handle_key(&shell.link, session, &key, now_ms());
            if reply.close {
                shell.open.store(false, Ordering::Release);
            }
            drop(state);
            serde_json::to_vec(&reply)
                .map_err(|error| format!("workflow-studio key reply encode failed: {error}"))
        }
        METHOD_MOUSE => {
            let value: Value = serde_json::from_slice(payload)
                .map_err(|error| format!("workflow-studio mouse decode failed: {error}"))?;
            let session = value.get("sessionId").and_then(Value::as_str).unwrap_or("");
            let mouse: Mouse =
                serde_json::from_value(value.get("mouse").cloned().unwrap_or(Value::Null))
                    .map_err(|error| format!("workflow-studio mouse payload invalid: {error}"))?;
            let mut state = shell
                .state
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            let reply = state.handle_mouse(session, &mouse);
            drop(state);
            serde_json::to_vec(&reply)
                .map_err(|error| format!("workflow-studio mouse reply encode failed: {error}"))
        }
        METHOD_COMMAND => {
            let value: Value = serde_json::from_slice(payload)
                .map_err(|error| format!("workflow-studio command decode failed: {error}"))?;
            let Some(agent) = value
                .get("agent")
                .and_then(Value::as_str)
                .filter(|agent| !agent.is_empty())
            else {
                return serde_json::to_vec(&json!({
                    "kind": "error",
                    "text": "/workflows requires a session",
                }))
                .map_err(|error| error.to_string());
            };
            let mut state = shell
                .state
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            let result = match state.open_session(&shell.link, agent) {
                Ok(()) => {
                    shell.open.store(true, Ordering::Release);
                    json!({ "kind": "success", "text": "Opened Workflow Studio." })
                }
                Err(error) => json!({ "kind": "error", "text": error }),
            };
            drop(state);
            serde_json::to_vec(&result)
                .map_err(|error| format!("workflow-studio command reply encode failed: {error}"))
        }
        METHOD_CLOSE => {
            let value: Value = serde_json::from_slice(payload).unwrap_or(Value::Null);
            let session = value.get("sessionId").and_then(Value::as_str);
            let mut state = shell
                .state
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            if session.is_none() || session == Some(state.session_id.as_str()) {
                state.reset();
                shell.open.store(false, Ordering::Release);
            }
            drop(state);
            serde_json::to_vec(&json!({}))
                .map_err(|error| format!("workflow-studio close reply encode failed: {error}"))
        }
        other => Err(format!("workflow-studio provides no method {other}")),
    }
}

unsafe extern "C" fn on_event(
    handle: *mut c_void,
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
    // SAFETY: handle came from setup and is live until teardown.
    let shell = unsafe { &*handle.cast::<ShellState>() };
    if !shell.open.load(Ordering::Acquire) {
        // O(1) prefilter: closed surfaces ignore every kernel event.
        return ok_empty(out, cap, out_len);
    }
    let payload: &[u8] = if in_len == 0 || in_data.is_null() {
        &[]
    } else {
        // SAFETY: in_len is nonzero and in_data is valid for in_len bytes.
        unsafe { fr_host_link::read_host_slice(in_data, in_len) }
    };
    let Ok(value) = serde_json::from_slice::<Value>(payload) else {
        return ok_empty(out, cap, out_len);
    };
    let mut state = shell
        .state
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    match event {
        1..=6 => {
            let type_name = match event {
                1 => "workflow/start",
                2 => "workflow/phase",
                3 => "workflow/log",
                4 => "workflow/agent-start",
                5 => "workflow/agent-end",
                _ => "workflow/end",
            };
            state.handle_workflow_event(type_name, &value, now_ms());
        }
        7 => state.handle_session_event(&value),
        8 => {
            state.handle_session_disposed(&value);
            if !state.open {
                shell.open.store(false, Ordering::Release);
                drop(state);
                let _ = require_json(
                    &shell.link,
                    tui_view::SERVICE_NAME,
                    tui_view::METHOD_CLOSE,
                    &json!({ "surface": SURFACE_ID }),
                );
                return ok_empty(out, cap, out_len);
            }
        }
        _ => {}
    }
    ok_empty(out, cap, out_len)
}

fn ok_empty(out: *mut u8, cap: usize, out_len: *mut usize) -> i32 {
    // SAFETY: host buffer contract; an empty JSON object reply.
    if unsafe { write_out(b"{}", out, cap, out_len) } {
        STATUS_OK
    } else {
        STATUS_CAPACITY
    }
}

const unsafe extern "C" fn on_next(
    _handle: *mut c_void,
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

unsafe extern "C" fn teardown(handle: *mut c_void) {
    if handle.is_null() {
        return;
    }
    // SAFETY: host calls teardown exactly once for the setup handle.
    let shell = unsafe { Box::from_raw(handle.cast::<ShellState>()) };
    if let Ok(mut state) = shell.state.lock() {
        state.reset();
    }
    if shell.surface_token != 0 {
        let _ = require_json(
            &shell.link,
            tui_view::SERVICE_NAME,
            tui_view::METHOD_UNREGISTER,
            &json!({ "token": shell.surface_token }),
        );
    }
    if shell.command_token != 0 {
        let _ = require_json(
            &shell.link,
            commands::SERVICE_NAME,
            commands::METHOD_UNREGISTER,
            &json!({ "token": shell.command_token }),
        );
    }
}

/// Export table for the Workflow Studio dylib artifact.
#[cfg(feature = "plugin-export")]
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

/// The static descriptor (used by structural tests).
#[must_use]
pub fn descriptor_value() -> Value {
    serde_json::from_str(DESCRIPTOR).unwrap_or(Value::Null)
}
