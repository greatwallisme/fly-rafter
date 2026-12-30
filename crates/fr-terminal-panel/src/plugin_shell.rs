// Rust guideline compliant 2026-12-30
//! The C-ABI dylib shell for the `terminal-panel` tools plugin (dsh
//! `@deepseek-ai/dsh-terminal-panel` tools half).
//!
//! `setup` registers the read-only `user_terminal_list` and
//! `user_terminal_read` tools; the bodies read the user's sidebar terminals
//! through the `terminals` service's browser band and refuse subagents.

use std::ffi::c_void;
use std::sync::Mutex;

use dougong_abi::{HostExports, STATUS_CAPACITY, STATUS_FAILED, STATUS_OK, write_out};
use fr_host_link::HostLink;
use fr_wire::services::session_persistence;
use fr_wire::services::terminals_browser as terminals;
use fr_wire::services::tools;
use serde_json::{Value, json};

use crate::domain::{
    DEFAULT_READ_LINES, LIST_DESCRIPTION, READ_DESCRIPTION, SUBAGENT_USER_TERMINALS,
    list_output_schema, list_parameters, read_output_schema, read_parameters, render_user_screen,
    render_user_terminals,
};

/// The dylib artifact's plugin name.
pub const PLUGIN_NAME: &str = "fr-terminal-panel";

/// The plugin's own endpoint face (the tool rows reference it).
pub const SERVICE_NAME: &str = "terminal-panel-tool";

/// The `user_terminal_list` execute endpoint.
pub const METHOD_EXECUTE_LIST: u32 = 0;
/// The `user_terminal_list` render endpoint.
pub const METHOD_RENDER_LIST: u32 = 1;
/// The `user_terminal_list` presentCall endpoint.
pub const METHOD_PRESENT_LIST: u32 = 2;
/// The `user_terminal_read` execute endpoint.
pub const METHOD_EXECUTE_READ: u32 = 3;
/// The `user_terminal_read` render endpoint.
pub const METHOD_RENDER_READ: u32 = 4;
/// The `user_terminal_read` presentCall endpoint.
pub const METHOD_PRESENT_READ: u32 = 5;

/// The services this artifact injects (descriptor static edges).
pub const INJECTED_SERVICES: &[&str] = &["tools", "terminals", "session-persistence"];

/// The default complete read-result byte bound (dsh `maxReadBytes`).
pub const DEFAULT_MAX_READ_BYTES: u64 = 262_144;

/// The static descriptor the loader consumes.
fn descriptor_json() -> String {
    json!({
        "name": PLUGIN_NAME,
        "version": env!("CARGO_PKG_VERSION"),
        "provide": [SERVICE_NAME],
        "inject": INJECTED_SERVICES,
        "listen": {},
    })
    .to_string()
}

/// The resolved row configuration.
#[derive(Debug, Clone, Copy)]
pub struct RowConfig {
    /// Whether the two user-terminal tools are registered (dsh
    /// `readUserTerminals`).
    pub read_user_terminals: bool,
    /// The complete read-result byte bound (dsh `maxReadBytes`).
    pub max_read_bytes: usize,
}

/// Resolves one row config with the dsh defaults.
///
/// # Errors
///
/// The field refusal text.
pub fn resolve_config(config: &Value) -> Result<RowConfig, String> {
    let read_user_terminals = match config.get("read-user-terminals") {
        None | Some(Value::Null) => true,
        Some(Value::Bool(flag)) => *flag,
        Some(_) => {
            return Err("terminal-panel: read-user-terminals must be a boolean".to_owned());
        }
    };
    let max_read_bytes = match config.get("max-read-bytes") {
        None | Some(Value::Null) => DEFAULT_MAX_READ_BYTES,
        Some(value) => value.as_u64().filter(|value| *value > 0).ok_or_else(|| {
            "terminal-panel: max-read-bytes must be a positive integer".to_owned()
        })?,
    };
    let max_read_bytes = usize::try_from(max_read_bytes).map_err(|_overflow| {
        "terminal-panel: max-read-bytes exceeds the platform size".to_owned()
    })?;
    Ok(RowConfig {
        read_user_terminals,
        max_read_bytes,
    })
}

/// Calls one service and decodes the JSON reply.
fn require_service(
    link: &HostLink,
    service: &str,
    method: u32,
    payload: &Value,
) -> Result<Value, String> {
    let bytes = serde_json::to_vec(payload)
        .map_err(|error| format!("{service} request encode failed: {error}"))?;
    let reply = link.require(service, method, &bytes)?;
    serde_json::from_slice(&reply)
        .map_err(|error| format!("{service} reply decode failed: {error}"))
}

/// Extracts the `{error: {message}}` refusal text from a value reply.
fn value_refusal(reply: &Value) -> Option<String> {
    reply
        .get("error")
        .and_then(|error| error.get("message").and_then(Value::as_str))
        .map(str::to_owned)
}

/// Resolves the initiating agent and refuses subagents (the dsh
/// `requireAgent` arm).
fn require_agent(link: &HostLink, call_frame: &Value) -> Result<String, String> {
    let agent = call_frame
        .get("agent")
        .and_then(Value::as_str)
        .filter(|agent| !agent.is_empty())
        .ok_or_else(|| "user terminal tools require an initiating agent".to_owned())?
        .to_owned();
    let listing = require_service(
        link,
        session_persistence::SERVICE_NAME,
        session_persistence::METHOD_PERSISTED_LIST,
        &json!({}),
    )?;
    let is_subagent = listing
        .get("sessions")
        .and_then(Value::as_array)
        .is_some_and(|rows| {
            rows.iter().any(|row| {
                row.pointer("/header/id").and_then(Value::as_str) == Some(agent.as_str())
                    && row.pointer("/header/origin").and_then(Value::as_str) == Some("subagent")
            })
        });
    if is_subagent {
        return Err(SUBAGENT_USER_TERMINALS.to_owned());
    }
    Ok(agent)
}

/// Lists the user's sidebar terminals for one session, probing whether a
/// command is running for each live one (dsh `registerUserTerminalTools`'s
/// `userTerminals` + `running`).
fn user_terminals(link: &HostLink, session_id: &str) -> Result<Vec<Value>, String> {
    let reply = require_service(
        link,
        terminals::SERVICE_NAME,
        terminals::METHOD_LIST,
        &json!({ "sessionId": session_id }),
    )?;
    if let Some(message) = value_refusal(&reply) {
        return Err(message);
    }
    let rows = reply
        .get("terminals")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    let mut out = Vec::with_capacity(rows.len());
    for row in rows {
        let id = row
            .get("id")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_owned();
        let state = row.get("state").and_then(Value::as_str).unwrap_or_default();
        let running = if state == "running" {
            match require_service(
                link,
                terminals::SERVICE_NAME,
                terminals::METHOD_ACTIVITY,
                &json!({ "sessionId": session_id, "id": id }),
            ) {
                Ok(activity) => match activity.get("activity").and_then(Value::as_str) {
                    Some("busy") => "yes",
                    Some("idle") => "no",
                    _ => "unknown",
                },
                Err(_unavailable) => "unknown",
            }
        } else {
            "no"
        };
        out.push(json!({
            "id": id,
            "title": row.get("title").and_then(Value::as_str).unwrap_or_default(),
            "cwd": row.get("cwd").and_then(Value::as_str).unwrap_or_default(),
            "running": running,
        }));
    }
    Ok(out)
}

/// Executes `user_terminal_list`.
fn execute_list(link: &HostLink, call_frame: &Value) -> Result<Value, String> {
    let agent = require_agent(link, call_frame)?;
    Ok(Value::Array(user_terminals(link, &agent)?))
}

/// Executes `user_terminal_read`.
fn execute_read(link: &HostLink, arguments: &Value, call_frame: &Value) -> Result<Value, String> {
    let agent = require_agent(link, call_frame)?;
    let id = arguments
        .get("id")
        .and_then(Value::as_str)
        .filter(|id| !id.is_empty())
        .ok_or_else(|| "user_terminal_read requires id".to_owned())?
        .to_owned();
    let lines = match arguments.get("lines") {
        None | Some(Value::Null) => DEFAULT_READ_LINES,
        Some(value) => value
            .as_u64()
            .filter(|value| *value > 0)
            .ok_or_else(|| "lines must be a positive integer".to_owned())?,
    };
    let listed = user_terminals(link, &agent)?;
    if !listed
        .iter()
        .any(|terminal| terminal.get("id").and_then(Value::as_str) == Some(id.as_str()))
    {
        return Err(format!(
            "No user terminal has id {id}; call user_terminal_list for current ids."
        ));
    }
    let reply = require_service(
        link,
        terminals::SERVICE_NAME,
        terminals::METHOD_SCREEN_READ,
        &json!({
            "sessionId": agent,
            "id": id,
            "offset": 0,
            "count": lines,
        }),
    )?;
    if let Some(message) = value_refusal(&reply) {
        return Err(message);
    }
    Ok(reply)
}

/// One text content block.
fn text_block(text: &str) -> Value {
    json!([{ "type": "text", "text": text }])
}

/// Serves one endpoint method of this plugin's face.
fn dispatch(
    link: &HostLink,
    config: RowConfig,
    method: u32,
    payload: &[u8],
) -> Result<Vec<u8>, String> {
    let frame: Value = if payload.is_empty() {
        json!({})
    } else {
        serde_json::from_slice(payload)
            .map_err(|error| format!("{PLUGIN_NAME} payload must be JSON: {error}"))?
    };
    match method {
        METHOD_EXECUTE_LIST | METHOD_EXECUTE_READ => {
            let call_frame = frame.get("call").cloned().unwrap_or(Value::Null);
            let arguments = call_frame.get("arguments").cloned().unwrap_or(Value::Null);
            let result = if method == METHOD_EXECUTE_LIST {
                execute_list(link, &call_frame)
            } else {
                execute_read(link, &arguments, &call_frame)
            };
            let document = match result {
                Ok(value) => json!({ "value": value }),
                Err(message) => json!({ "error": { "name": "Error", "message": message } }),
            };
            Ok(document.to_string().into_bytes())
        }
        METHOD_RENDER_LIST => {
            let value = frame.get("value").cloned().unwrap_or(Value::Null);
            let terminals = value.as_array().cloned().unwrap_or_default();
            Ok(text_block(&render_user_terminals(&terminals))
                .to_string()
                .into_bytes())
        }
        METHOD_RENDER_READ => {
            let value = frame.get("value").cloned().unwrap_or(Value::Null);
            Ok(
                text_block(&render_user_screen(&value, config.max_read_bytes))
                    .to_string()
                    .into_bytes(),
            )
        }
        METHOD_PRESENT_LIST => Ok(json!({
            "card": "generic",
            "title": "List user terminals",
            "kind": "read",
        })
        .to_string()
        .into_bytes()),
        METHOD_PRESENT_READ => {
            let args = frame.get("args").cloned().unwrap_or(Value::Null);
            let id = args.get("id").and_then(Value::as_str).unwrap_or_default();
            Ok(json!({
                "card": "generic",
                "title": format!("Read user terminal {id}"),
                "kind": "read",
            })
            .to_string()
            .into_bytes())
        }
        other => Err(format!("unknown {PLUGIN_NAME} method {other}")),
    }
}

/// The two tool registration rows (dsh `defineTool` projections).
fn tool_registrations() -> Vec<Value> {
    vec![
        json!({
            "name": "user_terminal_list",
            "description": LIST_DESCRIPTION,
            "parameters": list_parameters(),
            "output": {
                "schema": list_output_schema(),
                "render": { "service": SERVICE_NAME, "method": METHOD_RENDER_LIST },
            },
            "execute": { "service": SERVICE_NAME, "method": METHOD_EXECUTE_LIST },
            "presentCall": { "service": SERVICE_NAME, "method": METHOD_PRESENT_LIST },
        }),
        json!({
            "name": "user_terminal_read",
            "description": READ_DESCRIPTION,
            "parameters": read_parameters(),
            "output": {
                "schema": read_output_schema(),
                "render": { "service": SERVICE_NAME, "method": METHOD_RENDER_READ },
            },
            "execute": { "service": SERVICE_NAME, "method": METHOD_EXECUTE_READ },
            "presentCall": { "service": SERVICE_NAME, "method": METHOD_PRESENT_READ },
        }),
    ]
}

/// The per-activation shell state.
struct ShellState {
    link: HostLink,
    config: RowConfig,
    tool_ids: Mutex<Vec<String>>,
}

impl ShellState {
    fn setup(link: HostLink, config: RowConfig) -> Result<Self, String> {
        let mut tool_ids = Vec::new();
        if config.read_user_terminals {
            for registration in tool_registrations() {
                let bytes = serde_json::to_vec(&registration)
                    .map_err(|error| format!("registration encode failed: {error}"))?;
                let reply = link
                    .require(tools::SERVICE_NAME, tools::METHOD_REGISTER, &bytes)
                    .map_err(|error| format!("tool registration failed: {error}"))?;
                let id = serde_json::from_slice::<Value>(&reply)
                    .ok()
                    .and_then(|doc| doc.get("id").and_then(Value::as_str).map(str::to_owned))
                    .ok_or_else(|| "tool registration reply carries no id".to_owned())?;
                tool_ids.push(id);
            }
            if !tool_ids.is_empty()
                && let Err(error) = link.grant(tools::SERVICE_NAME, SERVICE_NAME)
            {
                for id in &tool_ids {
                    let payload = json!({ "id": id }).to_string();
                    let _ = link.require(
                        tools::SERVICE_NAME,
                        tools::METHOD_UNREGISTER,
                        payload.as_bytes(),
                    );
                }
                return Err(format!("grant {SERVICE_NAME} to tools failed: {error}"));
            }
        }
        Ok(Self {
            link,
            config,
            tool_ids: Mutex::new(tool_ids),
        })
    }
}

pub(crate) unsafe extern "C" fn plugin_name(out: *mut u8, cap: usize, len: *mut usize) -> i32 {
    // SAFETY: host buffer contract.
    if unsafe { write_out(PLUGIN_NAME.as_bytes(), out, cap, len) } {
        STATUS_OK
    } else {
        STATUS_CAPACITY
    }
}

pub(crate) unsafe extern "C" fn descriptor(out: *mut u8, cap: usize, len: *mut usize) -> i32 {
    let text = descriptor_json();
    // SAFETY: host buffer contract.
    if unsafe { write_out(text.as_bytes(), out, cap, len) } {
        STATUS_OK
    } else {
        STATUS_CAPACITY
    }
}

/// Writes one activation refusal where an operator can read it.
fn report_setup_failure(message: &str) {
    use std::io::Write as _;
    let _ = writeln!(std::io::stderr(), "fr: {PLUGIN_NAME}: {message}");
}

pub(crate) unsafe extern "C" fn setup(
    host: *const HostExports,
    config: *const u8,
    config_len: usize,
) -> *mut c_void {
    if host.is_null() {
        return std::ptr::null_mut();
    }
    let config_bytes: &[u8] = if config.is_null() || config_len == 0 {
        b"null"
    } else {
        // SAFETY: the activation contract keeps `config` readable for this
        // call; absent config arrives as null.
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
    let config = match resolve_config(&value) {
        Ok(config) => config,
        Err(error) => {
            report_setup_failure(&error);
            return std::ptr::null_mut();
        }
    };
    // SAFETY: the vtable pointer is valid for this call; the copy stays
    // callable until teardown returns.
    let vtable = unsafe { *host };
    match ShellState::setup(HostLink::new(vtable), config) {
        Ok(state) => Box::into_raw(Box::new(state)).cast::<c_void>(),
        Err(reason) => {
            report_setup_failure(&reason);
            std::ptr::null_mut()
        }
    }
}

pub(crate) unsafe extern "C" fn call(
    handle: *mut c_void,
    method: u32,
    payload: *const u8,
    payload_len: usize,
    out: *mut u8,
    out_cap: usize,
    out_len: *mut usize,
) -> i32 {
    if handle.is_null() || out_len.is_null() {
        return STATUS_FAILED;
    }
    // SAFETY: the handle was produced by `setup`; the payload is readable
    // for this call; the out buffer is caller-owned.
    let state = unsafe { &*handle.cast::<ShellState>() };
    let bytes: &[u8] = if payload.is_null() {
        &[]
    } else {
        // SAFETY: the payload is readable for this call (host contract).
        unsafe { fr_host_link::read_host_slice(payload, payload_len) }
    };
    match dispatch(&state.link, state.config, method, bytes) {
        Ok(encoded) => {
            // SAFETY: the out buffer and length slot are caller-owned.
            if unsafe { write_out(&encoded, out, out_cap, out_len) } {
                STATUS_OK
            } else {
                STATUS_CAPACITY
            }
        }
        Err(message) => {
            let body = json!({ "error": { "name": "Error", "message": message } }).to_string();
            // SAFETY: same host buffer contract.
            let _ = unsafe { write_out(body.as_bytes(), out, out_cap, out_len) };
            STATUS_FAILED
        }
    }
}

pub(crate) unsafe extern "C" fn teardown(handle: *mut c_void) {
    if handle.is_null() {
        return;
    }
    // SAFETY: the handle was produced by `setup` and torn down exactly
    // once.
    let state = unsafe { Box::from_raw(handle.cast::<ShellState>()) };
    let ids = state
        .tool_ids
        .lock()
        .map(|mut guard| std::mem::take(&mut *guard))
        .unwrap_or_default();
    for id in ids {
        let payload = json!({ "id": id }).to_string();
        let _ = state.link.require(
            tools::SERVICE_NAME,
            tools::METHOD_UNREGISTER,
            payload.as_bytes(),
        );
    }
}

pub(crate) const unsafe extern "C" fn on_event(
    _handle: *mut c_void,
    _event: u32,
    _mode: u32,
    _in_data: *const u8,
    _in_len: usize,
    _next_available: u32,
    _out: *mut u8,
    _cap: usize,
    _out_len: *mut usize,
) -> i32 {
    STATUS_FAILED
}

pub(crate) const unsafe extern "C" fn on_next(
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

#[cfg(test)]
mod tests;
