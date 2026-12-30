// Rust guideline compliant 2026-12-30
//! The C-ABI dylib shell for the `session_send_message` tool plugin (dsh
//! `tool-session-control` 1:1).
//!
//! `setup` registers the tool row and grants the tools fabric access to
//! this plugin's endpoint face; `teardown` unregisters the row. The body
//! composes the `agent` service (liveness, resume, steer, abort state),
//! `session-persistence` (stored header and route lookup), and `workspace`
//! (the archived Session set).

use std::ffi::c_void;
use std::sync::Mutex;

use dougong_abi::{HostExports, STATUS_CAPACITY, STATUS_FAILED, STATUS_OK, write_out};
use fr_host_link::HostLink;
use fr_wire::services::agent;
use fr_wire::services::session_persistence;
use fr_wire::services::tools;
use serde_json::{Value, json};

use crate::execute::{BodyError, ControlBackend, ResolveFailure, execute};
use crate::schema;

/// The dylib artifact's plugin name.
pub const PLUGIN_NAME: &str = "fr-tool-session-control";

/// The plugin's own endpoint face (the tool row references it).
pub const SERVICE_NAME: &str = "session-control-tool";

/// The execute endpoint.
pub const METHOD_EXECUTE: u32 = 0;
/// The render endpoint.
pub const METHOD_RENDER: u32 = 1;
/// The presentCall endpoint.
pub const METHOD_PRESENT_CALL: u32 = 2;

/// The workspace service face (owner crate `fr-workspace`).
mod workspace {
    /// The provided service name.
    pub const SERVICE_NAME: &str = "workspace";
    /// The complete reconnect snapshot (`{}` → the baseline document).
    pub const METHOD_BASELINE: u32 = 11;
}

/// The services this artifact injects (descriptor static edges).
pub const INJECTED_SERVICES: &[&str] = &["tools", "agent", "session-persistence", "workspace"];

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

/// The service-backed control seams over the copied host vtable.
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

    fn live(&self, session_id: &str) -> Result<bool, String> {
        let reply = self.call(
            agent::SERVICE_NAME,
            agent::METHOD_LIVE,
            &json!({ "sessionId": session_id }),
        )?;
        Ok(reply.get("live").and_then(Value::as_bool).unwrap_or(false))
    }

    fn stored_header(&self, session_id: &str) -> Result<Option<Value>, String> {
        let listing = self.call(
            session_persistence::SERVICE_NAME,
            session_persistence::METHOD_PERSISTED_LIST,
            &json!({}),
        )?;
        Ok(listing
            .get("sessions")
            .and_then(Value::as_array)
            .and_then(|rows| {
                rows.iter().find_map(|row| {
                    let header = row.get("header")?;
                    (header.get("id").and_then(Value::as_str) == Some(session_id))
                        .then(|| header.clone())
                })
            }))
    }

    /// Resumes one cold Session through the stored request route (the dsh
    /// `resolveAgent` resume step; the fr-web-api `ensure_live` shape).
    fn resume(&self, session_id: &str) -> Result<(), ResolveFailure> {
        let mut resume = json!({ "sessionId": session_id });
        if let Ok(route) = self.call(
            session_persistence::SERVICE_NAME,
            session_persistence::METHOD_PERSISTED_REQUEST_HEADER,
            &json!({ "id": session_id }),
        ) {
            let config = route
                .get("header")
                .and_then(|header| header.get("config"))
                .unwrap_or(&Value::Null);
            for field in ["provider", "model", "reasoningEffort"] {
                if let Some(value) = config.get(field).and_then(Value::as_str) {
                    resume[field] = json!(value);
                }
            }
        }
        self.call(agent::SERVICE_NAME, agent::METHOD_RESUME, &resume)
            .map(|_| ())
            .map_err(|error| {
                if error.contains("not found") {
                    ResolveFailure::NotFound(format!("session \"{session_id}\" not found"))
                } else {
                    ResolveFailure::Internal(format!(
                        "resume failed for session \"{session_id}\": {error}"
                    ))
                }
            })
    }
}

impl ControlBackend for WireBackend {
    fn resolve_agent(&self, session_id: &str) -> Result<(), ResolveFailure> {
        if self.live(session_id).map_err(ResolveFailure::Internal)? {
            return Ok(());
        }
        let header = self
            .stored_header(session_id)
            .map_err(ResolveFailure::Internal)?;
        if header
            .as_ref()
            .and_then(|header| header.get("origin"))
            .and_then(Value::as_str)
            == Some("subagent")
        {
            return Err(ResolveFailure::SubagentOwned);
        }
        self.resume(session_id)
    }

    fn archived_session_ids(&self) -> Result<Vec<String>, String> {
        let baseline = self.call(
            workspace::SERVICE_NAME,
            workspace::METHOD_BASELINE,
            &json!({}),
        )?;
        Ok(baseline
            .get("archivedSessionIds")
            .and_then(Value::as_array)
            .map(|ids| {
                ids.iter()
                    .filter_map(Value::as_str)
                    .map(str::to_owned)
                    .collect()
            })
            .unwrap_or_default())
    }

    fn steer(&self, session_id: &str, message: &Value) -> Result<(), String> {
        self.call(
            agent::SERVICE_NAME,
            agent::METHOD_STEER,
            &json!({ "sessionId": session_id, "message": message }),
        )
        .map(|_| ())
    }

    fn aborted(&self, token: Option<u64>) -> bool {
        let Some(token) = token else {
            return false;
        };
        self.call(
            tools::SERVICE_NAME,
            tools::METHOD_ABORT_STATE,
            &json!({ "token": token }),
        )
        .ok()
        .and_then(|reply| reply.get("aborted").and_then(Value::as_bool))
        .unwrap_or(false)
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

fn decode(payload: &[u8]) -> Result<Value, ShellFailure> {
    serde_json::from_slice(payload).map_err(|error| ShellFailure {
        status: STATUS_FAILED,
        body: json!({ "error": { "name": "Error", "message": format!("frame decode failed: {error}") } })
            .to_string()
            .into_bytes(),
    })
}

/// The pure pending-call presentation (dsh `presentCall`).
fn present_call(args: &Value) -> Value {
    json!({
        "card": "generic",
        "kind": "other",
        "title": "Send message",
        "rawInput": args.get("session_id").cloned().unwrap_or(Value::Null),
        "content": [{
            "type": "text",
            "text": args.get("message").cloned().unwrap_or(Value::Null),
        }],
    })
}

/// Serves one endpoint method of this plugin's face.
fn dispatch(link: &HostLink, method: u32, payload: &[u8]) -> Result<Vec<u8>, ShellFailure> {
    let frame = decode(payload)?;
    match method {
        METHOD_EXECUTE => {
            let call = frame.get("call").cloned().unwrap_or(Value::Null);
            let arguments = call.get("arguments").cloned().unwrap_or(Value::Null);
            let caller = call.get("agent").and_then(Value::as_str);
            let token = call.get("token").and_then(Value::as_u64);
            let backend = WireBackend { link: *link };
            Ok(match execute(&backend, &arguments, caller, token) {
                Ok(value) => json!({ "value": value }).to_string().into_bytes(),
                Err(error) => error_envelope(&error),
            })
        }
        METHOD_RENDER => {
            let value = frame.get("value").unwrap_or(&Value::Null);
            let text = serde_json::to_string(value).unwrap_or_else(|_| "null".to_owned());
            Ok(json!([{ "type": "text", "text": text }])
                .to_string()
                .into_bytes())
        }
        METHOD_PRESENT_CALL => {
            let args = frame.get("args").cloned().unwrap_or(Value::Null);
            Ok(present_call(&args).to_string().into_bytes())
        }
        other => Err(ShellFailure {
            status: STATUS_FAILED,
            body: json!({ "error": { "name": "Error", "message": format!("unknown {PLUGIN_NAME} method {other}") } })
                .to_string()
                .into_bytes(),
        }),
    }
}

/// The tool registration row (dsh `defineTool` projection).
fn tool_registration() -> Value {
    json!({
        "name": "session_send_message",
        "description": schema::DESCRIPTION,
        "parameters": schema::parameters(),
        "output": {
            "schema": schema::output_schema(),
            "render": { "service": SERVICE_NAME, "method": METHOD_RENDER },
        },
        "execute": { "service": SERVICE_NAME, "method": METHOD_EXECUTE },
        "presentCall": { "service": SERVICE_NAME, "method": METHOD_PRESENT_CALL },
    })
}

/// The per-activation shell state.
struct ShellState {
    link: HostLink,
    tool_id: Mutex<Option<String>>,
}

impl ShellState {
    /// Registers the row, then grants the tools fabric access to this
    /// face; any refusal rolls the row back (fail-closed).
    fn setup(link: HostLink) -> Result<Self, String> {
        let registration = tool_registration();
        let bytes = serde_json::to_vec(&registration)
            .map_err(|error| format!("registration encode failed: {error}"))?;
        let reply = link
            .require(tools::SERVICE_NAME, tools::METHOD_REGISTER, &bytes)
            .map_err(|error| format!("tool registration failed: {error}"))?;
        let id = serde_json::from_slice::<Value>(&reply)
            .ok()
            .and_then(|doc| doc.get("id").and_then(Value::as_str).map(str::to_owned))
            .ok_or_else(|| "tool registration reply carries no id".to_owned())?;
        if let Err(error) = link.grant(tools::SERVICE_NAME, SERVICE_NAME) {
            let payload = json!({ "id": id }).to_string();
            let _ = link.require(
                tools::SERVICE_NAME,
                tools::METHOD_UNREGISTER,
                payload.as_bytes(),
            );
            return Err(format!("grant {SERVICE_NAME} to tools failed: {error}"));
        }
        Ok(Self {
            link,
            tool_id: Mutex::new(Some(id)),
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
    _config: *const u8,
    _config_len: usize,
) -> *mut c_void {
    if host.is_null() {
        return std::ptr::null_mut();
    }
    // SAFETY: the vtable pointer is valid for this call; the copy stays
    // callable until teardown returns.
    let vtable = unsafe { *host };
    match ShellState::setup(HostLink::new(vtable)) {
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
    let id = state.tool_id.lock().ok().and_then(|guard| guard.clone());
    if let Some(id) = id {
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
    // No listeners are declared; the host never routes events here.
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
    // No waterfall is declared.
    STATUS_FAILED
}

#[cfg(test)]
mod tests;
