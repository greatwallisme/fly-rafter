// Rust guideline compliant 2026-12-30
//! The C-ABI dylib shell for the Office tools plugin (dsh
//! `tool-document/src/index.ts` 1:1).

use std::ffi::c_void;
use std::sync::Arc;

use dougong_abi::{ABI_VERSION, HostExports, STATUS_CAPACITY, STATUS_FAILED, STATUS_OK, write_out};
use fr_host_link::HostLink;
use fr_wire::services::document_tools;
use serde_json::{Value, json};

use crate::activation;
use crate::config::{Config, resolve_config};
use crate::error::BodyError;
use crate::execute::{
    execute_convert, execute_recalculate, execute_render, present_call, render_file_content,
    render_images_content,
};
use crate::formats::OfficeToolName;
use crate::seams::{Backend, WireBackend};

/// The dylib artifact's plugin name.
pub const PLUGIN_NAME: &str = "fr-tool-document";

/// The `tools/result` listener id.
pub const EV_TOOLS_RESULT: u32 = 1;
/// The `session/event` listener id.
pub const EV_SESSION_EVENT: u32 = 2;
/// The `agent/created` listener id.
pub const EV_AGENT_CREATED: u32 = 3;

/// The descriptor the loader consumes.
fn descriptor_json() -> String {
    json!({
        "name": PLUGIN_NAME,
        "version": env!("CARGO_PKG_VERSION"),
        "provide": [document_tools::SERVICE_NAME],
        "inject": [
            "tools",
            "fs",
            "working-directory",
            "agent",
            "attachments",
            "llm",
            "subagents",
            "officeKit",
            "session-persistence",
        ],
        "listen": {
            "tools/result": 1,
            "session/event": 2,
            "agent/created": 3,
        },
    })
    .to_string()
}

/// The per-activation shell state.
pub struct ShellState {
    link: HostLink,
    backend: Arc<dyn Backend>,
    config: Config,
    tool_ids: Vec<String>,
}

impl std::fmt::Debug for ShellState {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ShellState")
            .field("config", &self.config)
            .field("tool_ids", &self.tool_ids)
            .finish_non_exhaustive()
    }
}

impl ShellState {
    /// Builds the shell over one config and backend (tests drive dispatch
    /// and activation directly).
    #[must_use]
    pub fn new(
        link: HostLink,
        backend: Arc<dyn Backend>,
        config: Config,
        tool_ids: Vec<String>,
    ) -> Self {
        Self {
            link,
            backend,
            config,
            tool_ids,
        }
    }
}

/// Writes one activation refusal where an operator can read it.
fn report_setup_failure(message: &str) {
    use std::io::Write as _;
    let _ = writeln!(std::io::stderr(), "fr: {PLUGIN_NAME}: {message}");
}

pub unsafe extern "C" fn plugin_name(out: *mut u8, cap: usize, len: *mut usize) -> i32 {
    // SAFETY: host buffer contract.
    if unsafe { write_out(PLUGIN_NAME.as_bytes(), out, cap, len) } {
        STATUS_OK
    } else {
        STATUS_CAPACITY
    }
}

pub unsafe extern "C" fn descriptor(out: *mut u8, cap: usize, len: *mut usize) -> i32 {
    let text = descriptor_json();
    // SAFETY: host buffer contract.
    if unsafe { write_out(text.as_bytes(), out, cap, len) } {
        STATUS_OK
    } else {
        STATUS_CAPACITY
    }
}

pub unsafe extern "C" fn setup(
    host: *const HostExports,
    config: *const u8,
    config_len: usize,
) -> *mut c_void {
    if host.is_null() {
        report_setup_failure("setup requires a host vtable");
        return std::ptr::null_mut();
    }
    let config_bytes: &[u8] = if config.is_null() || config_len == 0 {
        b"null"
    } else {
        // SAFETY: the activation contract keeps `config` readable for this call.
        unsafe { fr_host_link::read_host_slice(config, config_len) }
    };
    let value: Value = match serde_json::from_slice(config_bytes) {
        Ok(value) => value,
        Err(error) => {
            report_setup_failure(&format!("config decode failed: {error}"));
            return std::ptr::null_mut();
        }
    };
    if let Err(error) = fr_schema::validate_plugin_config(PLUGIN_NAME, &value) {
        report_setup_failure(&error);
        return std::ptr::null_mut();
    }
    let normalized = if value.is_null() { json!({}) } else { value };
    let config = match resolve_config(&normalized) {
        Ok(config) => config,
        Err(error) => {
            report_setup_failure(&error);
            return std::ptr::null_mut();
        }
    };
    // SAFETY: the vtable pointer is valid for this call; the copy stays
    // callable until teardown returns.
    let link = HostLink::new(unsafe { *host });
    let tool_ids = match activation::register_tools(&link) {
        Ok(ids) => ids,
        Err(error) => {
            report_setup_failure(&format!("tool registration failed: {error}"));
            return std::ptr::null_mut();
        }
    };
    let backend: Arc<dyn Backend> = Arc::new(WireBackend::new(link));
    activation::restore_live_agents(&*backend);
    Box::into_raw(Box::new(ShellState::new(link, backend, config, tool_ids))).cast::<c_void>()
}

fn decode(payload: &[u8]) -> Result<Value, String> {
    if payload.is_empty() {
        return Ok(json!({}));
    }
    serde_json::from_slice(payload)
        .map_err(|error| format!("{PLUGIN_NAME} payload must be JSON: {error}"))
}

fn serve_execute(result: Result<Value, BodyError>) -> Value {
    match result {
        Ok(value) => json!({ "value": value }),
        Err(error) => error.envelope(),
    }
}

/// Serves one endpoint method of this plugin's face.
fn dispatch(state: &ShellState, method: u32, payload: &[u8]) -> Result<Vec<u8>, String> {
    let reply = match method {
        document_tools::METHOD_DESCRIBE => json!({
            "plugin": PLUGIN_NAME,
            "service": document_tools::SERVICE_NAME,
            "abiVersion": ABI_VERSION,
        }),
        document_tools::METHOD_RENDER_EXECUTE => {
            let frame = decode(payload)?;
            serve_execute(execute_render(&*state.backend, &state.config, &frame))
        }
        document_tools::METHOD_RENDER_RENDER => {
            let frame = decode(payload)?;
            json!(render_images_content(
                frame.get("value").unwrap_or(&Value::Null)
            ))
        }
        document_tools::METHOD_RENDER_PRESENT_CALL => {
            let frame = decode(payload)?;
            present_call(
                OfficeToolName::Render,
                frame.get("args").unwrap_or(&Value::Null),
            )
        }
        document_tools::METHOD_CONVERT_EXECUTE => {
            let frame = decode(payload)?;
            serve_execute(execute_convert(&*state.backend, &frame))
        }
        document_tools::METHOD_CONVERT_RENDER | document_tools::METHOD_RECALCULATE_RENDER => {
            let frame = decode(payload)?;
            json!(render_file_content(
                frame.get("value").unwrap_or(&Value::Null)
            ))
        }
        document_tools::METHOD_CONVERT_PRESENT_CALL => {
            let frame = decode(payload)?;
            present_call(
                OfficeToolName::Convert,
                frame.get("args").unwrap_or(&Value::Null),
            )
        }
        document_tools::METHOD_RECALCULATE_EXECUTE => {
            let frame = decode(payload)?;
            serve_execute(execute_recalculate(&*state.backend, &frame))
        }
        document_tools::METHOD_RECALCULATE_PRESENT_CALL => {
            let frame = decode(payload)?;
            present_call(
                OfficeToolName::Recalculate,
                frame.get("args").unwrap_or(&Value::Null),
            )
        }
        other => return Err(format!("unknown {PLUGIN_NAME} method {other}")),
    };
    serde_json::to_vec(&reply).map_err(|error| format!("reply encode: {error}"))
}

pub unsafe extern "C" fn call(
    handle: *mut c_void,
    method: u32,
    payload: *const u8,
    payload_len: usize,
    out: *mut u8,
    out_cap: usize,
    out_len: *mut usize,
) -> i32 {
    if handle.is_null() {
        return STATUS_FAILED;
    }
    let payload: &[u8] = if payload.is_null() || payload_len == 0 {
        &[]
    } else {
        // SAFETY: the host delivers `payload_len` readable bytes.
        unsafe { fr_host_link::read_host_slice(payload, payload_len) }
    };
    // SAFETY: the handle was produced by `setup` and is valid until teardown.
    let state = unsafe { &*handle.cast::<ShellState>() };
    let reply = match dispatch(state, method, payload) {
        Ok(reply) => reply,
        Err(error) => {
            let body = json!({ "error": { "name": "Error", "message": error } }).to_string();
            // SAFETY: host buffer contract.
            let _ = unsafe { write_out(body.as_bytes(), out, out_cap, out_len) };
            return STATUS_FAILED;
        }
    };
    // SAFETY: host buffer contract.
    if unsafe { write_out(&reply, out, out_cap, out_len) } {
        STATUS_OK
    } else {
        STATUS_CAPACITY
    }
}

pub unsafe extern "C" fn teardown(handle: *mut c_void) {
    if handle.is_null() {
        return;
    }
    // SAFETY: the handle was produced by `setup` and torn down exactly once.
    let state = unsafe { Box::from_raw(handle.cast::<ShellState>()) };
    activation::unregister_tools(&state.link, &state.tool_ids);
}

pub unsafe extern "C" fn on_event(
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
    let payload: &[u8] = if in_data.is_null() || in_len == 0 {
        &[]
    } else {
        // SAFETY: the host delivers `in_len` readable bytes.
        unsafe { fr_host_link::read_host_slice(in_data, in_len) }
    };
    // SAFETY: the handle was produced by `setup` and is valid until teardown.
    let state = unsafe { &*handle.cast::<ShellState>() };
    match event {
        EV_TOOLS_RESULT => activation::on_tools_result(&*state.backend, &state.config, payload),
        EV_SESSION_EVENT => activation::on_session_event(&*state.backend, &state.config, payload),
        EV_AGENT_CREATED => activation::on_agent_created(&*state.backend, payload),
        _ => return STATUS_FAILED,
    }
    // Serial/emit chains hand each listener's return to the next: echo the
    // original payload unchanged so a later listener decodes the same frame.
    // SAFETY: host buffer contract.
    if unsafe { write_out(payload, out, cap, out_len) } {
        STATUS_OK
    } else {
        STATUS_CAPACITY
    }
}

pub const unsafe extern "C" fn on_next(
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
