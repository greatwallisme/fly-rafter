// Rust guideline compliant 2026-12-29
//! The dylib shell: the `enter_worktree` / `exit_worktree` tool plugin
//! (dsh `packages/experimental/tool-worktree` 1:1).
//!
//! `setup` registers the two tool rows with the tools fabric (their
//! execute/render/present-call endpoints ride this plugin's own face) and
//! grants the fabric access to that face; `teardown` unregisters the rows.

use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};

use dougong_abi::{HostExports, STATUS_CAPACITY, STATUS_FAILED, STATUS_OK, write_out};
use fr_wire::services::tools::{
    METHOD_REGISTER as METHOD_REGISTER_TOOL, METHOD_UNREGISTER as METHOD_UNREGISTER_TOOL,
    SERVICE_NAME as TOOLS_SERVICE,
};
use fr_wire::services::worktrees::{
    CreateWorktreeRequest, EnterWorktreeRequest, METHOD_CREATE, METHOD_ENTER, METHOD_EXIT,
    SERVICE_NAME as WORKTREES_SERVICE,
};
use serde_json::{Value, json};

use crate::schema::{
    enter_worktree_output_schema, enter_worktree_parameters, exit_worktree_output_schema,
    exit_worktree_parameters,
};
use crate::tool_texts_v4::{ENTER_WORKTREE_DESCRIPTION, EXIT_WORKTREE_DESCRIPTION};

/// The plugin name (the loader row's `name` field).
const PLUGIN_NAME: &str = "fr-tool-worktree";
/// The registered model tool names.
const ENTER_TOOL_NAME: &str = "enter_worktree";
const EXIT_TOOL_NAME: &str = "exit_worktree";

/// The plugin's own endpoint face (the tool rows reference it).
pub const SERVICE_NAME: &str = "worktree-tool";
/// The `enter_worktree` tool body endpoint.
pub const METHOD_EXECUTE: u32 = 0;
/// The output render endpoint (shared by both tools).
pub const METHOD_RENDER: u32 = 1;
/// The `enter_worktree` pending-call presentation endpoint.
pub const METHOD_PRESENT_CALL: u32 = 2;
/// The `exit_worktree` tool body endpoint.
pub const METHOD_EXIT_EXECUTE: u32 = 3;
/// The `exit_worktree` pending-call presentation endpoint.
pub const METHOD_EXIT_PRESENT_CALL: u32 = 4;

/// The descriptor: provide the endpoint face and consume the dsh faces.
const DESCRIPTOR: &str = concat!(
    r#"{"name":"fr-tool-worktree","version":""#,
    env!("CARGO_PKG_VERSION"),
    r#"","provide":["worktree-tool"],"inject":["tools","worktrees"]}"#
);

/// The copied host vtable (require/grant).
#[derive(Clone, Copy)]
struct HostSeam {
    host: HostExports,
}

impl HostSeam {
    /// One synchronous cross-plugin call on the growable buffer protocol.
    fn require(
        &self,
        service: &str,
        method: u32,
        payload: &[u8],
    ) -> Result<Vec<u8>, (i32, Vec<u8>)> {
        let mut cap = fr_wire::outbound::INITIAL_REPLY_CAPACITY;
        loop {
            let mut buf = vec![0_u8; cap];
            let mut len = 0_usize;
            // SAFETY: the copied vtable is live until this activation's
            // `teardown` returns; buffers are caller-owned.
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
                    return Err((
                        STATUS_FAILED,
                        br#"{"error":{"message":"reply exceeds the size ceiling"}}"#.to_vec(),
                    ));
                }
                cap = cap.saturating_mul(2);
                continue;
            }
            buf.truncate(len);
            if status == STATUS_OK {
                return Ok(buf);
            }
            return Err((status, buf));
        }
    }

    /// Grants the tools fabric access to this plugin's endpoint face.
    fn grant(&self, target: &str, granted: &str) -> i32 {
        // SAFETY: the vtable is live; both names are readable.
        unsafe {
            (self.host.grant)(
                self.host.host_handle,
                target.as_ptr(),
                target.len(),
                granted.as_ptr(),
                granted.len(),
            )
        }
    }
}

/// The service state.
struct Shared {
    host: HostSeam,
    /// The tool-row registration ids (unregistered at teardown).
    tool_ids: Mutex<Vec<String>>,
    closed: AtomicBool,
}

/// The per-activation shell state the host handle points at.
struct ShellState {
    shared: Shared,
}

/// One failed endpoint call: the status and the reply body.
#[derive(Debug)]
struct ShellFailure {
    status: i32,
    body: Vec<u8>,
}

/// The tool rows this plugin registers (dsh `ctx.tools.register`).
fn tool_registrations() -> [Value; 2] {
    [
        json!({
            "name": ENTER_TOOL_NAME,
            "description": ENTER_WORKTREE_DESCRIPTION,
            "parameters": enter_worktree_parameters(),
            "output": {
                "schema": enter_worktree_output_schema(),
                "render": { "service": SERVICE_NAME, "method": METHOD_RENDER },
            },
            "execute": { "service": SERVICE_NAME, "method": METHOD_EXECUTE },
            "presentCall": { "service": SERVICE_NAME, "method": METHOD_PRESENT_CALL },
        }),
        json!({
            "name": EXIT_TOOL_NAME,
            "description": EXIT_WORKTREE_DESCRIPTION,
            "parameters": exit_worktree_parameters(),
            "output": {
                "schema": exit_worktree_output_schema(),
                "render": { "service": SERVICE_NAME, "method": METHOD_RENDER },
            },
            "execute": { "service": SERVICE_NAME, "method": METHOD_EXIT_EXECUTE },
            "presentCall": { "service": SERVICE_NAME, "method": METHOD_EXIT_PRESENT_CALL },
        }),
    ]
}

/// Decodes one frame.
fn decode(payload: &[u8]) -> Result<Value, ShellFailure> {
    serde_json::from_slice(payload).map_err(|error| ShellFailure {
        status: STATUS_FAILED,
        body: json!({ "error": { "name": "Error", "message": format!("frame decode failed: {error}") } })
            .to_string()
            .into_bytes(),
    })
}

/// A tool body failure envelope (`{error: {name, message}}`, the dsh
/// plain-Error shape).
fn body_error(message: &str) -> Vec<u8> {
    json!({ "error": { "name": "Error", "message": message } })
        .to_string()
        .into_bytes()
}

/// Parses the `enter_worktree` arguments (optional `name` and `from`
/// strings; null is absent).
fn parse_enter_request(arguments: &Value) -> Result<CreateWorktreeRequest, String> {
    if arguments.is_null() {
        return Ok(CreateWorktreeRequest::default());
    }
    let Some(object) = arguments.as_object() else {
        return Err("enter_worktree arguments must be an object".to_owned());
    };
    let optional_string = |key: &str| -> Result<Option<String>, String> {
        match object.get(key) {
            None | Some(Value::Null) => Ok(None),
            Some(Value::String(text)) => Ok(Some(text.clone())),
            Some(_) => Err(format!("enter_worktree {key} must be a string")),
        }
    };
    Ok(CreateWorktreeRequest {
        name: optional_string("name")?,
        from: optional_string("from")?,
    })
}

/// Builds the abort-watcher tool-call binding from the execution frame.
fn tool_call_binding(call: &Value) -> Option<Value> {
    let call_id = call.get("call_id").and_then(Value::as_str)?;
    let mut binding = json!({ "call_id": call_id });
    if let Some(root) = call.get("root_call_id").and_then(Value::as_str) {
        binding["root_call_id"] = json!(root);
    }
    Some(binding)
}

/// Splits a coded failure text (`"<CODE>: <message>"`) into its code and
/// message (the fr-wire coded-error convention).
fn split_code(text: &str) -> (Option<String>, String) {
    if let Some((prefix, rest)) = text.split_once(": ")
        && prefix.starts_with("WORKTREE_")
    {
        return (Some(prefix.to_owned()), rest.to_owned());
    }
    (None, text.to_owned())
}

/// Parses a worktrees service failure body into its optional code and
/// model-facing message, peeling the host's `{"error":"..."}` envelope
/// and `dylib call(method=N) failed: ` prefix.
fn parse_service_failure(body: &[u8]) -> (Option<String>, String) {
    let raw = String::from_utf8_lossy(body);
    let text = serde_json::from_str::<Value>(&raw)
        .ok()
        .and_then(|doc| {
            doc.get("message")
                .and_then(Value::as_str)
                .or_else(|| doc.get("error").and_then(Value::as_str))
                .map(str::to_owned)
        })
        .unwrap_or_else(|| raw.into_owned());
    let callee = text
        .find("{\"error\":")
        .map_or(text.as_str(), |index| &text[index..]);
    if let Ok(doc) = serde_json::from_str::<Value>(callee)
        && let Some(error) = doc.get("error")
    {
        if let Some(message) = error.as_str() {
            return split_code(message);
        }
        if let Some(message) = error.get("message").and_then(Value::as_str) {
            let code = error.get("code").and_then(Value::as_str).map(str::to_owned);
            return (code, message.to_owned());
        }
    }
    split_code(&text)
}

/// The model-facing message of a worktrees service failure body.
fn service_error_message(body: &[u8]) -> String {
    parse_service_failure(body).1
}

/// The stable error code of a worktrees service failure body.
fn service_error_code(body: &[u8]) -> Option<String> {
    parse_service_failure(body).0
}

/// Builds the shared service request envelope (agent, token, tool-call
/// binding).
fn service_request(agent: &str, call: &Value) -> Value {
    let mut request = json!({ "agent": agent });
    if let Some(token) = call.get("token").and_then(Value::as_u64) {
        request["token"] = json!(token);
    }
    if let Some(binding) = tool_call_binding(call) {
        request["tool_call"] = binding;
    }
    request
}

/// Calls one worktrees method and decodes its JSON reply.
fn call_worktrees(
    shared: &Shared,
    method: u32,
    request: &Value,
    tool: &str,
) -> Result<Result<Value, (Option<String>, String)>, ShellFailure> {
    let body = serde_json::to_vec(request).map_err(|error| ShellFailure {
        status: STATUS_FAILED,
        body: json!({ "error": { "name": "Error", "message": format!("{tool} encode failed: {error}") } })
            .to_string()
            .into_bytes(),
    })?;
    match shared.host.require(WORKTREES_SERVICE, method, &body) {
        Ok(reply) => {
            let value: Value = serde_json::from_slice(&reply).map_err(|error| ShellFailure {
                status: STATUS_FAILED,
                body: json!({ "error": { "name": "Error", "message": format!("{tool} result decode failed: {error}") } })
                    .to_string()
                    .into_bytes(),
            })?;
            Ok(Ok(value))
        }
        Err((status, body)) => {
            let raw = String::from_utf8_lossy(&body);
            let message = if raw.trim().is_empty() {
                format!("worktrees service failed with status {status}")
            } else {
                service_error_message(&body)
            };
            Ok(Err((service_error_code(&body), message)))
        }
    }
}

/// The `enter_worktree` body: an existing worktree of that name is
/// entered as it is; otherwise a new branch and worktree are created
/// (dsh `tool-worktree` `enter_worktree.execute`).
fn serve_enter(shared: &Shared, call: &Value) -> Result<Vec<u8>, ShellFailure> {
    let arguments = call.get("arguments").cloned().unwrap_or(Value::Null);
    let Some(agent) = call.get("agent").and_then(Value::as_str) else {
        return Ok(body_error("enter_worktree requires a calling agent"));
    };
    let request = match parse_enter_request(&arguments) {
        Ok(request) => request,
        Err(message) => return Ok(body_error(&message)),
    };
    // A name without a start revision asks for an existing worktree
    // first; WORKTREE_NOT_FOUND falls through to creation.
    if let Some(name) = request.name.as_deref()
        && request.from.is_none()
    {
        let mut envelope = service_request(agent, call);
        envelope["request"] = json!(EnterWorktreeRequest {
            name: name.to_owned()
        });
        match call_worktrees(shared, METHOD_ENTER, &envelope, ENTER_TOOL_NAME)? {
            Ok(entered) => {
                let mut value = entered;
                value["created"] = json!(false);
                return Ok(json!({ "value": value }).to_string().into_bytes());
            }
            Err((code, message)) => {
                if code.as_deref() != Some("WORKTREE_NOT_FOUND") {
                    return Ok(body_error(&message));
                }
            }
        }
    }
    let mut envelope = service_request(agent, call);
    envelope["request"] = json!(request);
    match call_worktrees(shared, METHOD_CREATE, &envelope, ENTER_TOOL_NAME)? {
        Ok(created) => {
            let mut value = created;
            value["created"] = json!(true);
            Ok(json!({ "value": value }).to_string().into_bytes())
        }
        Err((_, message)) => Ok(body_error(&message)),
    }
}

/// The `exit_worktree` body: returns to the checkout the worktree was
/// entered from and reports the worktree left.
fn serve_exit(shared: &Shared, call: &Value) -> Result<Vec<u8>, ShellFailure> {
    let Some(agent) = call.get("agent").and_then(Value::as_str) else {
        return Ok(body_error("exit_worktree requires a calling agent"));
    };
    let envelope = service_request(agent, call);
    match call_worktrees(shared, METHOD_EXIT, &envelope, EXIT_TOOL_NAME)? {
        Ok(exited) => Ok(json!({ "value": exited }).to_string().into_bytes()),
        Err((_, message)) => Ok(body_error(&message)),
    }
}

/// The tool body dispatcher: parse → `worktrees.*` → value/error.
fn serve_execute(shared: &Shared, payload: &[u8], exit: bool) -> Result<Vec<u8>, ShellFailure> {
    let frame = decode(payload)?;
    let call = frame.get("call").cloned().unwrap_or(Value::Null);
    if exit {
        serve_exit(shared, &call)
    } else {
        serve_enter(shared, &call)
    }
}

/// The render endpoint: the canonical record as JSON text.
fn serve_render(payload: &[u8]) -> Result<Vec<u8>, ShellFailure> {
    let frame = decode(payload)?;
    let value = frame.get("value").cloned().unwrap_or(Value::Null);
    let text = serde_json::to_string(&value).map_err(|error| ShellFailure {
        status: STATUS_FAILED,
        body: json!({ "error": { "name": "Error", "message": format!("worktree render failed: {error}") } })
            .to_string()
            .into_bytes(),
    })?;
    Ok(json!([{ "type": "text", "text": text }])
        .to_string()
        .into_bytes())
}

/// The pending-call presentation endpoint (the generic card).
fn serve_present_call(payload: &[u8], tool: &str) -> Result<Vec<u8>, ShellFailure> {
    let frame = decode(payload)?;
    let arguments = frame.get("args").cloned().unwrap_or(Value::Null);
    Ok(json!({
        "card": "generic",
        "title": tool,
        "rawInput": arguments,
    })
    .to_string()
    .into_bytes())
}

fn dispatch(shared: &Shared, method: u32, payload: &[u8]) -> Result<Vec<u8>, ShellFailure> {
    match method {
        METHOD_EXECUTE => serve_execute(shared, payload, false),
        METHOD_RENDER => serve_render(payload),
        METHOD_PRESENT_CALL => serve_present_call(payload, ENTER_TOOL_NAME),
        METHOD_EXIT_EXECUTE => serve_execute(shared, payload, true),
        METHOD_EXIT_PRESENT_CALL => serve_present_call(payload, EXIT_TOOL_NAME),
        other => Err(ShellFailure {
            status: STATUS_FAILED,
            body: json!({ "error": { "name": "Error", "message": format!("unknown {PLUGIN_NAME} method {other}") } })
                .to_string()
                .into_bytes(),
        }),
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
    // SAFETY: host buffer contract.
    if unsafe { write_out(DESCRIPTOR.as_bytes(), out, cap, len) } {
        STATUS_OK
    } else {
        STATUS_CAPACITY
    }
}

/// Takes the tool-id lock, tolerating a poisoned holder (plain `Vec`
/// state; a panic must not escape an `extern "C"` entry and abort the host).
fn lock_tool_ids(tool_ids: &Mutex<Vec<String>>) -> std::sync::MutexGuard<'_, Vec<String>> {
    tool_ids
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

/// Unregisters one tool row (best effort, with a diagnostic).
fn unregister_tool(host: &HostSeam, id: &str) {
    let payload = json!({ "id": id }).to_string();
    if let Err((status, body)) =
        host.require(TOOLS_SERVICE, METHOD_UNREGISTER_TOOL, payload.as_bytes())
    {
        report_setup_failure(&format!(
            "{PLUGIN_NAME}: rollback unregister failed with status {status}: {}",
            String::from_utf8_lossy(&body)
        ));
    }
}

/// Registers the two tool rows and the face grant; any failure fails the
/// activation (fail-closed). A failed step retires the registered rows.
fn register_face(host: &HostSeam, tool_ids: &Mutex<Vec<String>>) -> Result<(), String> {
    let mut registered: Vec<String> = Vec::new();
    for mut registration in tool_registrations() {
        crate::dialect::standardize_required(&mut registration);
        let name = registration["name"].as_str().unwrap_or_default().to_owned();
        let reply = match host.require(
            TOOLS_SERVICE,
            METHOD_REGISTER_TOOL,
            registration.to_string().as_bytes(),
        ) {
            Ok(reply) => reply,
            Err((status, body)) => {
                for id in &registered {
                    unregister_tool(host, id);
                }
                return Err(format!(
                    "{PLUGIN_NAME}: tool registration failed with status {status}: {}",
                    String::from_utf8_lossy(&body)
                ));
            }
        };
        let parsed = serde_json::from_slice::<Value>(&reply);
        let id = parsed
            .as_ref()
            .ok()
            .and_then(|doc| doc.get("id").and_then(Value::as_str).map(str::to_owned));
        let Some(id) = id else {
            let payload = json!({ "id": name }).to_string();
            if let Err((status, body)) =
                host.require(TOOLS_SERVICE, METHOD_UNREGISTER_TOOL, payload.as_bytes())
            {
                report_setup_failure(&format!(
                    "{PLUGIN_NAME}: rollback unregister failed with status {status}: {}",
                    String::from_utf8_lossy(&body)
                ));
            }
            for registered_id in &registered {
                unregister_tool(host, registered_id);
            }
            let detail = match &parsed {
                Ok(doc) => format!("reply: {}", reply_preview(doc.to_string().as_bytes())),
                Err(error) => format!("decode failed: {error}; reply: {}", reply_preview(&reply)),
            };
            return Err(format!(
                "{PLUGIN_NAME}: tool registration reply carries no id ({detail})"
            ));
        };
        registered.push(id);
    }
    lock_tool_ids(tool_ids).clone_from(&registered);
    let granted = host.grant(TOOLS_SERVICE, SERVICE_NAME);
    if granted != STATUS_OK {
        for id in &registered {
            unregister_tool(host, id);
        }
        return Err(format!(
            "{PLUGIN_NAME}: grant {SERVICE_NAME} to {TOOLS_SERVICE} failed with status {granted}"
        ));
    }
    Ok(())
}

/// Writes one activation refusal where an operator can read it (the loader's
/// own message carries no reason).
fn report_setup_failure(message: &str) {
    eprintln!("fr: {PLUGIN_NAME}: {message}");
}

/// Renders one bounded diagnostic preview of a raw reply body.
fn reply_preview(bytes: &[u8]) -> String {
    let text = String::from_utf8_lossy(bytes);
    let mut chars = text.chars();
    let mut preview: String = chars.by_ref().take(256).collect();
    if chars.next().is_some() {
        preview.push_str("...");
    }
    preview
}

pub(crate) unsafe extern "C" fn setup(
    host: *const HostExports,
    config: *const u8,
    config_len: usize,
) -> *mut std::ffi::c_void {
    if host.is_null() {
        return std::ptr::null_mut();
    }
    let config_bytes: &[u8] = if config.is_null() {
        b"null"
    } else {
        // SAFETY: the activation contract keeps `config` readable for this
        // call; absent config arrives as null.
        unsafe { fr_host_link::read_host_slice(config, config_len) }
    };
    let config_value = match serde_json::from_slice::<Value>(config_bytes) {
        Ok(value) => value,
        Err(error) => {
            report_setup_failure(&format!("config decode failed: {error}"));
            return std::ptr::null_mut();
        }
    };
    if let Err(reason) = fr_schema::validate_plugin_config(PLUGIN_NAME, &config_value) {
        report_setup_failure(&reason);
        return std::ptr::null_mut();
    }
    let host = HostSeam {
        // SAFETY: the host exports pointer is valid for the duration of
        // `setup`; the vtable is copied by value.
        host: unsafe { *host },
    };
    let tool_ids = Mutex::new(Vec::new());
    if let Err(reason) = register_face(&host, &tool_ids) {
        report_setup_failure(&reason);
        return std::ptr::null_mut();
    }
    Box::into_raw(Box::new(ShellState {
        shared: Shared {
            host,
            tool_ids,
            closed: AtomicBool::new(false),
        },
    }))
    .cast::<std::ffi::c_void>()
}

pub(crate) unsafe extern "C" fn call(
    handle: *mut std::ffi::c_void,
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
    // SAFETY: the host passes back a handle previously returned by `setup`
    // and not yet released via `teardown`.
    let state = unsafe { &*(handle.cast::<ShellState>()) };
    let payload: &[u8] = if in_len == 0 || in_data.is_null() {
        &[]
    } else {
        // SAFETY: the host contract delivers `in_data` valid for `in_len`
        // readable bytes.
        unsafe { fr_host_link::read_host_slice(in_data, in_len) }
    };
    if state.shared.closed.load(Ordering::Acquire) {
        // SAFETY: host buffer contract.
        let _ = unsafe {
            write_out(
                br#"{"error":{"name":"Error","message":"worktree tool disposed"}}"#,
                out,
                cap,
                out_len,
            )
        };
        return STATUS_FAILED;
    }
    match dispatch(&state.shared, method, payload) {
        Ok(reply) => {
            // SAFETY: host buffer contract.
            if unsafe { write_out(&reply, out, cap, out_len) } {
                STATUS_OK
            } else {
                STATUS_CAPACITY
            }
        }
        Err(failure) => {
            // SAFETY: host buffer contract.
            let _ = unsafe { write_out(&failure.body, out, cap, out_len) };
            failure.status
        }
    }
}

pub(crate) unsafe extern "C" fn teardown(handle: *mut std::ffi::c_void) {
    if handle.is_null() {
        return;
    }
    // SAFETY: the handle was produced by `setup` and torn down exactly once.
    let state = unsafe { Box::from_raw(handle.cast::<ShellState>()) };
    state.shared.closed.store(true, Ordering::Release);
    let tool_ids = lock_tool_ids(&state.shared.tool_ids).clone();
    for id in tool_ids {
        let payload = json!({ "id": id }).to_string();
        if let Err((status, body)) =
            state
                .shared
                .host
                .require(TOOLS_SERVICE, METHOD_UNREGISTER_TOOL, payload.as_bytes())
        {
            eprintln!(
                "fr: {PLUGIN_NAME}: tool unregister failed with status {status}: {}",
                String::from_utf8_lossy(&body)
            );
        }
    }
}

pub(crate) const unsafe extern "C" fn on_event(
    _handle: *mut std::ffi::c_void,
    _event: u32,
    _mode: u32,
    _in_data: *const u8,
    _in_len: usize,
    _next_available: u32,
    _out: *mut u8,
    _cap: usize,
    _out_len: *mut usize,
) -> i32 {
    // No listeners are declared; the host never routes events here.
    STATUS_FAILED
}

pub(crate) const unsafe extern "C" fn on_next(
    _handle: *mut std::ffi::c_void,
    _event: u32,
    _chain_status: i32,
    _data: *const u8,
    _len: usize,
    _out: *mut u8,
    _cap: usize,
    _out_len: *mut usize,
) -> i32 {
    // No waterfall is declared.
    STATUS_FAILED
}

#[cfg(test)]
mod tests;
