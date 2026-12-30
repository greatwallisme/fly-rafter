// Rust guideline compliant 2026-12-30
//! The C-ABI dylib shell for the `list_workspace` / `list_session` tool
//! plugin (dsh `tool-session-list` 1:1).
//!
//! `setup` registers the two tool rows and grants the tools fabric access
//! to this plugin's endpoint face; `teardown` unregisters the rows. The
//! bodies compose the `workspace`, `session-persistence`, `agent`,
//! `session-projections` and `session-projection-cache` services over the
//! copied host vtable.

use std::collections::BTreeMap;
use std::ffi::c_void;
use std::sync::Mutex;

use dougong_abi::{HostExports, STATUS_CAPACITY, STATUS_FAILED, STATUS_OK, write_out};
use fr_host_link::HostLink;
use fr_wire::services::agent;
use fr_wire::services::session_persistence;
use fr_wire::services::session_projections;
use serde_json::{Value, json};

use crate::execute::{BodyError, ListingBackend, list_session, list_workspace};
use crate::schema;

/// The dylib artifact's plugin name.
pub const PLUGIN_NAME: &str = "fr-tool-session-list";

/// The plugin's own endpoint face (the tool rows reference it).
pub const SERVICE_NAME: &str = "session-list-tool";

/// The `list_workspace` execute endpoint.
pub const METHOD_LIST_WORKSPACE_EXECUTE: u32 = 0;
/// The `list_workspace` render endpoint.
pub const METHOD_LIST_WORKSPACE_RENDER: u32 = 1;
/// The `list_workspace` presentCall endpoint.
pub const METHOD_LIST_WORKSPACE_PRESENT_CALL: u32 = 2;
/// The `list_session` execute endpoint.
pub const METHOD_LIST_SESSION_EXECUTE: u32 = 3;
/// The `list_session` render endpoint.
pub const METHOD_LIST_SESSION_RENDER: u32 = 4;
/// The `list_session` presentCall endpoint.
pub const METHOD_LIST_SESSION_PRESENT_CALL: u32 = 5;

/// The projection cache service face (owner crate
/// `fr-session-projection-cache`; its selectors are mirrored here and
/// pinned by test against the live reply shapes).
mod projection_cache {
    /// The provided service name.
    pub const SERVICE_NAME: &str = "session-projection-cache";
    /// The zero-I/O listing read (`{header, keys?, acceptLowerFormatVersion?}`
    /// → `{snapshot}`).
    pub const METHOD_GET_PROJECTIONS_FROM_CACHE: u32 = 0;
}

/// The services this artifact injects (descriptor static edges).
pub const INJECTED_SERVICES: &[&str] = &[
    "tools",
    "session-persistence",
    "session-projections",
    "session-projection-cache",
    "workspace",
    "agent",
];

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

/// The workspace service face (owner crate `fr-workspace`).
mod workspace {
    /// The provided service name.
    pub const SERVICE_NAME: &str = "workspace";
    /// The complete reconnect snapshot (`{}` → the baseline document).
    pub const METHOD_BASELINE: u32 = 11;
}

/// The service-backed listing seams over the copied host vtable.
struct WireBackend {
    link: HostLink,
}

impl WireBackend {
    fn call(&self, service: &str, method: u32, payload: &Value) -> Result<Value, String> {
        let bytes = serde_json::to_vec(payload)
            .map_err(|error| format!("{service} request encode failed: {error}"))?;
        let reply = self.link.require(service, method, &bytes)?;
        serde_json::from_slice(&reply)
            .map_err(|error| format!("{service} reply decode failed: {error}"))
    }
}

impl ListingBackend for WireBackend {
    fn workspace_baseline(&self) -> Result<Value, String> {
        self.call(
            workspace::SERVICE_NAME,
            workspace::METHOD_BASELINE,
            &json!({}),
        )
    }

    fn persisted_list(&self) -> Result<Vec<Value>, String> {
        let reply = self.call(
            session_persistence::SERVICE_NAME,
            session_persistence::METHOD_PERSISTED_LIST,
            &json!({}),
        )?;
        Ok(reply
            .get("sessions")
            .and_then(Value::as_array)
            .map(|rows| {
                rows.iter()
                    .filter_map(|row| row.get("header").cloned())
                    .collect()
            })
            .unwrap_or_default())
    }

    fn live_set(&self, ids: &[String]) -> Result<BTreeMap<String, bool>, String> {
        let reply = self.call(
            agent::SERVICE_NAME,
            agent::METHOD_LIVE_SET,
            &json!({ "sessionIds": ids }),
        )?;
        Ok(reply
            .get("live")
            .and_then(Value::as_object)
            .map(|live| {
                live.iter()
                    .map(|(id, value)| (id.clone(), value.as_bool().unwrap_or(false)))
                    .collect()
            })
            .unwrap_or_default())
    }

    fn live_state(&self, id: &str, key: &str) -> Result<Option<Value>, String> {
        let reply = self.call(
            session_projections::SERVICE_NAME,
            session_projections::METHOD_STATE_OF,
            &json!({ "id": id, "key": key }),
        )?;
        if let Some(error) = reply.get("error") {
            let message = error
                .as_str()
                .map_or_else(|| error.to_string(), str::to_owned);
            return Err(message);
        }
        Ok(reply.get("state").cloned())
    }

    fn cached_projections(
        &self,
        header: &Value,
        keys: &[&str],
        accept_lower_format_version: bool,
    ) -> Result<Option<Value>, String> {
        let reply = self.call(
            projection_cache::SERVICE_NAME,
            projection_cache::METHOD_GET_PROJECTIONS_FROM_CACHE,
            &json!({
                "header": header,
                "keys": keys,
                "acceptLowerFormatVersion": accept_lower_format_version,
            }),
        )?;
        Ok(reply
            .get("snapshot")
            .filter(|value| !value.is_null())
            .cloned())
    }
}

/// Encodes one body failure into the wire error envelope.
fn error_envelope(error: &BodyError) -> Vec<u8> {
    let mut envelope = serde_json::Map::new();
    envelope.insert("name".to_owned(), json!(error.name));
    envelope.insert("message".to_owned(), json!(error.message));
    if let Some(code) = &error.code {
        envelope.insert("code".to_owned(), json!(code));
    }
    json!({ "error": envelope }).to_string().into_bytes()
}

/// One failed endpoint call: status and reply body.
#[derive(Debug)]
struct ShellFailure {
    status: i32,
    body: Vec<u8>,
}

impl ShellFailure {
    fn bad_request(message: &str) -> Self {
        Self {
            status: STATUS_FAILED,
            body: json!({ "error": { "name": "Error", "message": message } })
                .to_string()
                .into_bytes(),
        }
    }
}

fn decode(payload: &[u8]) -> Result<Value, ShellFailure> {
    serde_json::from_slice(payload)
        .map_err(|error| ShellFailure::bad_request(&format!("frame decode failed: {error}")))
}

/// Runs one execute body over the backend.
fn serve_execute(
    backend: &WireBackend,
    arguments: &Value,
    body: fn(&dyn ListingBackend, &Value) -> Result<Value, BodyError>,
) -> Vec<u8> {
    match body(backend, arguments) {
        Ok(value) => json!({ "value": value }).to_string().into_bytes(),
        Err(error) => error_envelope(&error),
    }
}

/// Renders one value as the single JSON text block (dsh
/// `JSON.stringify(value)`).
fn render_json_value(value: &Value) -> Vec<u8> {
    let text = serde_json::to_string(value).unwrap_or_else(|_| "null".to_owned());
    json!([{ "type": "text", "text": text }])
        .to_string()
        .into_bytes()
}

/// Builds one presentCall document (`{card, title, kind, rawInput}`).
fn present_call(title: &str, args: &Value) -> Value {
    json!({
        "card": "generic",
        "title": title,
        "kind": "read",
        "rawInput": args,
    })
}

/// Serves one endpoint method of this plugin's face.
fn dispatch(link: &HostLink, method: u32, payload: &[u8]) -> Result<Vec<u8>, ShellFailure> {
    let backend = WireBackend { link: *link };
    match method {
        METHOD_LIST_WORKSPACE_EXECUTE => {
            let frame = decode(payload)?;
            let arguments = frame
                .pointer("/call/arguments")
                .cloned()
                .unwrap_or(Value::Null);
            Ok(serve_execute(&backend, &arguments, list_workspace))
        }
        METHOD_LIST_SESSION_EXECUTE => {
            let frame = decode(payload)?;
            let arguments = frame
                .pointer("/call/arguments")
                .cloned()
                .unwrap_or(Value::Null);
            Ok(serve_execute(&backend, &arguments, list_session))
        }
        METHOD_LIST_WORKSPACE_RENDER | METHOD_LIST_SESSION_RENDER => {
            let frame = decode(payload)?;
            Ok(render_json_value(
                frame.get("value").unwrap_or(&Value::Null),
            ))
        }
        METHOD_LIST_WORKSPACE_PRESENT_CALL => {
            let frame = decode(payload)?;
            let args = frame.get("args").cloned().unwrap_or(Value::Null);
            Ok(present_call("List workspaces", &args)
                .to_string()
                .into_bytes())
        }
        METHOD_LIST_SESSION_PRESENT_CALL => {
            let frame = decode(payload)?;
            let args = frame.get("args").cloned().unwrap_or(Value::Null);
            Ok(present_call("List sessions", &args)
                .to_string()
                .into_bytes())
        }
        other => Err(ShellFailure::bad_request(&format!(
            "unknown {PLUGIN_NAME} method {other}"
        ))),
    }
}

/// The tool registration row for one tool.
fn tool_registration(
    name: &str,
    description: &str,
    parameters: &Value,
    output_schema: &Value,
    endpoints: (u32, u32, u32),
) -> Value {
    let (execute, render, present_call) = endpoints;
    json!({
        "name": name,
        "description": description,
        "parameters": parameters,
        "output": {
            "schema": output_schema,
            "render": { "service": SERVICE_NAME, "method": render },
        },
        "execute": { "service": SERVICE_NAME, "method": execute },
        "presentCall": { "service": SERVICE_NAME, "method": present_call },
        "isConcurrencySafe": true,
    })
}

/// The two registration rows, in registration order.
fn tool_rows() -> [(&'static str, Value); 2] {
    [
        (
            "list_workspace",
            tool_registration(
                "list_workspace",
                schema::LIST_WORKSPACE_DESCRIPTION,
                &schema::list_workspace_parameters(),
                &schema::list_workspace_output_schema(),
                (
                    METHOD_LIST_WORKSPACE_EXECUTE,
                    METHOD_LIST_WORKSPACE_RENDER,
                    METHOD_LIST_WORKSPACE_PRESENT_CALL,
                ),
            ),
        ),
        (
            "list_session",
            tool_registration(
                "list_session",
                schema::LIST_SESSION_DESCRIPTION,
                &schema::list_session_parameters(),
                &schema::list_session_output_schema(),
                (
                    METHOD_LIST_SESSION_EXECUTE,
                    METHOD_LIST_SESSION_RENDER,
                    METHOD_LIST_SESSION_PRESENT_CALL,
                ),
            ),
        ),
    ]
}

/// The per-activation shell state.
struct ShellState {
    link: HostLink,
    tool_ids: Mutex<Vec<String>>,
}

impl ShellState {
    /// Registers both rows, then grants the tools fabric access to this
    /// face; any refusal rolls the rows back (fail-closed).
    fn setup(link: HostLink) -> Result<Self, String> {
        let mut ids = Vec::with_capacity(2);
        for (name, registration) in tool_rows() {
            let bytes = serde_json::to_vec(&registration)
                .map_err(|error| format!("{name} registration encode failed: {error}"))?;
            let reply = match link.require(
                fr_wire::services::tools::SERVICE_NAME,
                fr_wire::services::tools::METHOD_REGISTER,
                &bytes,
            ) {
                Ok(reply) => reply,
                Err(error) => {
                    unregister_ids(&link, &ids);
                    return Err(format!("{name} registration failed: {error}"));
                }
            };
            let id = serde_json::from_slice::<Value>(&reply)
                .ok()
                .and_then(|doc| doc.get("id").and_then(Value::as_str).map(str::to_owned));
            let Some(id) = id else {
                unregister_ids(&link, &ids);
                return Err(format!("{name} registration reply carries no id"));
            };
            ids.push(id);
        }
        if let Err(error) = link.grant(fr_wire::services::tools::SERVICE_NAME, SERVICE_NAME) {
            unregister_ids(&link, &ids);
            return Err(format!("grant {SERVICE_NAME} to tools failed: {error}"));
        }
        Ok(Self {
            link,
            tool_ids: Mutex::new(ids),
        })
    }
}

/// Unregisters the rows registered so far (the setup rollback).
fn unregister_ids(link: &HostLink, ids: &[String]) {
    for id in ids {
        let payload = json!({ "id": id }).to_string();
        let _ = link.require(
            fr_wire::services::tools::SERVICE_NAME,
            fr_wire::services::tools::METHOD_UNREGISTER,
            payload.as_bytes(),
        );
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
    _config: *const u8,
    _config_len: usize,
) -> *mut c_void {
    if host.is_null() {
        return std::ptr::null_mut();
    }
    // SAFETY: the vtable pointer is valid for this call; the copy stays
    // callable until teardown returns.
    let vtable = unsafe { *host };
    let link = HostLink::new(vtable);
    match ShellState::setup(link) {
        Ok(state) => {
            let raw = Box::into_raw(Box::new(state));
            raw.cast::<c_void>()
        }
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
    match dispatch(&state.link, method, bytes) {
        Ok(reply) => {
            // SAFETY: the out buffer and length slot are caller-owned.
            if unsafe { write_out(&reply, out, out_cap, out_len) } {
                STATUS_OK
            } else {
                STATUS_CAPACITY
            }
        }
        Err(failure) => {
            // SAFETY: same host buffer contract.
            let _ = unsafe { write_out(&failure.body, out, out_cap, out_len) };
            failure.status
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
        .map(|guard| guard.clone())
        .unwrap_or_default();
    unregister_ids(&state.link, &ids);
}

/// The no-listener event stub (the descriptor declares no `listen` map, so
/// the host never routes events here).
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

/// The no-waterfall continuation stub.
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
