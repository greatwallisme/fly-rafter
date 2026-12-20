// Rust guideline compliant 2026-12-17
//! The dylib shell: the `create_worktree` tool plugin (dsh
//! `packages/experimental/tool-worktree` 1:1).
//!
//! `setup` registers the tool row with the tools fabric (its
//! execute/render/present-call endpoints ride this plugin's own face) and
//! grants the fabric access to that face; `teardown` unregisters the row.

use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};

use dougong_abi::{HostExports, STATUS_CAPACITY, STATUS_FAILED, STATUS_OK, write_out};
use fr_wire::services::tools::{
    METHOD_REGISTER as METHOD_REGISTER_TOOL, METHOD_UNREGISTER as METHOD_UNREGISTER_TOOL,
    SERVICE_NAME as TOOLS_SERVICE,
};
use fr_wire::services::worktrees::{
    CreateWorktreeRequest, METHOD_CREATE, SERVICE_NAME as WORKTREES_SERVICE,
};
use serde_json::{Value, json};

use crate::catalog_gen::CREATE_WORKTREE_DESCRIPTION;
use crate::schema::{create_worktree_output_schema, create_worktree_parameters};

/// The plugin name (the loader row's `name` field).
const PLUGIN_NAME: &str = "fr-tool-worktree";
/// The registered model tool name.
const TOOL_NAME: &str = "create_worktree";

/// The plugin's own endpoint face (the tool row references it).
pub const SERVICE_NAME: &str = "worktree-tool";
/// The tool body endpoint.
pub const METHOD_EXECUTE: u32 = 0;
/// The output render endpoint.
pub const METHOD_RENDER: u32 = 1;
/// The pending-call presentation endpoint.
pub const METHOD_PRESENT_CALL: u32 = 2;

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
    /// The tool-row registration id (unregistered at teardown).
    tool_id: Mutex<Option<String>>,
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

/// The tool row this plugin registers (dsh `ctx.tools.register`).
fn tool_registration() -> Value {
    json!({
        "name": TOOL_NAME,
        "description": CREATE_WORKTREE_DESCRIPTION,
        "parameters": create_worktree_parameters(),
        "output": {
            "schema": create_worktree_output_schema(),
            "render": { "service": SERVICE_NAME, "method": METHOD_RENDER },
        },
        "execute": { "service": SERVICE_NAME, "method": METHOD_EXECUTE },
        "presentCall": { "service": SERVICE_NAME, "method": METHOD_PRESENT_CALL },
    })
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

/// Parses the model arguments into the shared request shape.
fn parse_request(arguments: &Value) -> Result<CreateWorktreeRequest, String> {
    if arguments.is_null() {
        return Ok(CreateWorktreeRequest::default());
    }
    let Some(object) = arguments.as_object() else {
        return Err("create_worktree arguments must be an object".to_owned());
    };
    let optional_string = |key: &str| -> Result<Option<String>, String> {
        match object.get(key) {
            None | Some(Value::Null) => Ok(None),
            Some(Value::String(text)) => Ok(Some(text.clone())),
            Some(_) => Err(format!("create_worktree {key} must be a string")),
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

/// Extracts the error message from a worktrees service failure body.
fn service_error_message(body: &[u8]) -> String {
    let raw = String::from_utf8_lossy(body);
    if let Ok(doc) = serde_json::from_str::<Value>(&raw) {
        if let Some(message) = doc.get("error").and_then(Value::as_str) {
            return message.to_owned();
        }
        if let Some(message) = doc
            .get("error")
            .and_then(|error| error.get("message"))
            .and_then(Value::as_str)
        {
            return message.to_owned();
        }
    }
    fr_wire::outbound::error_message(&raw)
}

/// The tool body: parse → `worktrees.create` → value/error.
fn serve_execute(shared: &Shared, payload: &[u8]) -> Result<Vec<u8>, ShellFailure> {
    let frame = decode(payload)?;
    let call = frame.get("call").cloned().unwrap_or(Value::Null);
    let arguments = call.get("arguments").cloned().unwrap_or(Value::Null);
    let Some(agent) = call.get("agent").and_then(Value::as_str) else {
        return Ok(body_error("create_worktree requires a calling agent"));
    };
    let request = match parse_request(&arguments) {
        Ok(request) => request,
        Err(message) => return Ok(body_error(&message)),
    };
    let mut service_request = json!({
        "agent": agent,
        "request": request,
    });
    if let Some(token) = call.get("token").and_then(Value::as_u64) {
        service_request["token"] = json!(token);
    }
    if let Some(binding) = tool_call_binding(&call) {
        service_request["tool_call"] = binding;
    }
    let body = serde_json::to_vec(&service_request).map_err(|error| ShellFailure {
        status: STATUS_FAILED,
        body: json!({ "error": { "name": "Error", "message": format!("create_worktree encode failed: {error}") } })
            .to_string()
            .into_bytes(),
    })?;
    match shared.host.require(WORKTREES_SERVICE, METHOD_CREATE, &body) {
        Ok(reply) => {
            let value: Value = serde_json::from_slice(&reply).map_err(|error| ShellFailure {
                status: STATUS_FAILED,
                body: json!({ "error": { "name": "Error", "message": format!("create_worktree result decode failed: {error}") } })
                    .to_string()
                    .into_bytes(),
            })?;
            Ok(json!({ "value": value }).to_string().into_bytes())
        }
        Err((status, body)) => {
            let raw = String::from_utf8_lossy(&body);
            let message = if raw.trim().is_empty() {
                format!("worktrees service failed with status {status}")
            } else {
                service_error_message(&body)
            };
            Ok(body_error(&message))
        }
    }
}

/// The render endpoint: the canonical record as JSON text.
fn serve_render(payload: &[u8]) -> Result<Vec<u8>, ShellFailure> {
    let frame = decode(payload)?;
    let value = frame.get("value").cloned().unwrap_or(Value::Null);
    let text = serde_json::to_string(&value).map_err(|error| ShellFailure {
        status: STATUS_FAILED,
        body: json!({ "error": { "name": "Error", "message": format!("create_worktree render failed: {error}") } })
            .to_string()
            .into_bytes(),
    })?;
    Ok(json!([{ "type": "text", "text": text }])
        .to_string()
        .into_bytes())
}

/// The pending-call presentation endpoint (the generic card).
fn serve_present_call(payload: &[u8]) -> Result<Vec<u8>, ShellFailure> {
    let frame = decode(payload)?;
    let arguments = frame.get("args").cloned().unwrap_or(Value::Null);
    Ok(json!({
        "card": "generic",
        "title": TOOL_NAME,
        "rawInput": arguments,
    })
    .to_string()
    .into_bytes())
}

fn dispatch(shared: &Shared, method: u32, payload: &[u8]) -> Result<Vec<u8>, ShellFailure> {
    match method {
        METHOD_EXECUTE => serve_execute(shared, payload),
        METHOD_RENDER => serve_render(payload),
        METHOD_PRESENT_CALL => serve_present_call(payload),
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

/// Takes the tool-id lock, tolerating a poisoned holder (plain `Option`
/// state; a panic must not escape an `extern "C"` entry and abort the host).
fn lock_tool_id(tool_id: &Mutex<Option<String>>) -> std::sync::MutexGuard<'_, Option<String>> {
    tool_id
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

/// Registers the tool row and the face grant; any failure fails the
/// activation (fail-closed). A failed grant retires the just-registered row.
fn register_face(host: &HostSeam, tool_id: &Mutex<Option<String>>) -> Result<(), String> {
    let mut registration = tool_registration();
    crate::dialect::standardize_required(&mut registration);
    let reply = host
        .require(
            TOOLS_SERVICE,
            METHOD_REGISTER_TOOL,
            registration.to_string().as_bytes(),
        )
        .map_err(|(status, body)| {
            format!(
                "{PLUGIN_NAME}: tool registration failed with status {status}: {}",
                String::from_utf8_lossy(&body)
            )
        })?;
    let parsed = serde_json::from_slice::<Value>(&reply);
    let id = parsed
        .as_ref()
        .ok()
        .and_then(|doc| doc.get("id").and_then(Value::as_str).map(str::to_owned));
    let Some(id) = id else {
        let payload = json!({ "id": TOOL_NAME }).to_string();
        if let Err((status, body)) =
            host.require(TOOLS_SERVICE, METHOD_UNREGISTER_TOOL, payload.as_bytes())
        {
            report_setup_failure(&format!(
                "{PLUGIN_NAME}: rollback unregister failed with status {status}: {}",
                String::from_utf8_lossy(&body)
            ));
        }
        let detail = match &parsed {
            Ok(doc) => format!("reply: {}", reply_preview(doc.to_string().as_bytes())),
            Err(error) => format!("decode failed: {error}; reply: {}", reply_preview(&reply)),
        };
        return Err(format!(
            "{PLUGIN_NAME}: tool registration reply carries no id ({detail})"
        ));
    };
    *lock_tool_id(tool_id) = Some(id.clone());
    let granted = host.grant(TOOLS_SERVICE, SERVICE_NAME);
    if granted != STATUS_OK {
        let payload = json!({ "id": id }).to_string();
        if let Err((status, body)) =
            host.require(TOOLS_SERVICE, METHOD_UNREGISTER_TOOL, payload.as_bytes())
        {
            report_setup_failure(&format!(
                "{PLUGIN_NAME}: rollback unregister failed with status {status}: {}",
                String::from_utf8_lossy(&body)
            ));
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
    let tool_id = Mutex::new(None);
    if let Err(reason) = register_face(&host, &tool_id) {
        report_setup_failure(&reason);
        return std::ptr::null_mut();
    }
    Box::into_raw(Box::new(ShellState {
        shared: Shared {
            host,
            tool_id,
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
                br#"{"error":{"name":"Error","message":"create_worktree disposed"}}"#,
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
    let tool_id = lock_tool_id(&state.shared.tool_id).take();
    if let Some(id) = tool_id {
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
mod tests {
    use std::ffi::c_void;
    use std::sync::Mutex;

    use dougong_abi::{HostExports, STATUS_FAILED, STATUS_OK, write_out};
    use serde_json::{Value, json};

    use super::{
        HostSeam, METHOD_EXECUTE, METHOD_PRESENT_CALL, METHOD_RENDER, Shared, call, dispatch,
        setup, teardown, tool_registration,
    };

    /// One scripted host: records requires and answers per service.
    struct FakeHost {
        calls: Mutex<Vec<(String, u32, Value)>>,
        worktree_reply: Mutex<(i32, Vec<u8>)>,
    }

    fn fake_host() -> &'static FakeHost {
        Box::leak(Box::new(FakeHost {
            calls: Mutex::new(Vec::new()),
            worktree_reply: Mutex::new((
                STATUS_OK,
                br#"{"path":"/repo/.agents/worktrees/topic","branch":"topic","baseCommit":"abc","repositoryRoot":"/repo"}"#.to_vec(),
            )),
        }))
    }

    extern "C" fn fake_grant(
        _host: *mut c_void,
        _target: *const u8,
        _target_len: usize,
        _granted: *const u8,
        _granted_len: usize,
    ) -> i32 {
        STATUS_OK
    }

    unsafe extern "C" fn fake_require(
        host: *mut c_void,
        service: *const u8,
        service_len: usize,
        method: u32,
        in_data: *const u8,
        in_len: usize,
        out: *mut u8,
        cap: usize,
        out_len: *mut usize,
    ) -> i32 {
        // SAFETY: the test-owned host lives for the whole test; the vtable
        // input contract keeps every slice readable.
        let fake = unsafe { &*host.cast::<FakeHost>() };
        // SAFETY: vtable input contract (null pairs with length 0).
        let service = unsafe { fr_host_link::read_host_slice(service, service_len) };
        // SAFETY: same input contract for the payload.
        let payload = unsafe { fr_host_link::read_host_slice(in_data, in_len) };
        let service = String::from_utf8_lossy(service).into_owned();
        fake.calls.lock().expect("calls lock").push((
            service.clone(),
            method,
            serde_json::from_slice(payload).unwrap_or(Value::Null),
        ));
        let (status, body) = match service.as_str() {
            "worktrees" => fake.worktree_reply.lock().expect("reply lock").clone(),
            "tools" if method == fr_wire::services::tools::METHOD_REGISTER => {
                (STATUS_OK, br#"{"id":"create_worktree"}"#.to_vec())
            }
            "tools" => (STATUS_OK, b"{}".to_vec()),
            _ => (STATUS_FAILED, b"{}".to_vec()),
        };
        // SAFETY: caller-owned buffer contract.
        if unsafe { write_out(&body, out, cap, out_len) } {
            status
        } else {
            dougong_abi::STATUS_CAPACITY
        }
    }

    fn shared_for(fake: &'static FakeHost) -> Shared {
        let host = HostExports {
            host_handle: std::ptr::from_ref(fake).cast_mut().cast(),
            require: fake_require,
            grant: fake_grant,
            ..fr_wire::vtable::inert_host_exports()
        };
        Shared {
            host: HostSeam { host },
            tool_id: Mutex::new(None),
            closed: std::sync::atomic::AtomicBool::new(false),
        }
    }

    fn execute_frame(arguments: &Value, agent: Option<&str>) -> Vec<u8> {
        let mut call = json!({
            "token": 7,
            "call_id": "call-1",
            "root_call_id": "call-1",
            "name": "create_worktree",
            "arguments": arguments,
        });
        if let Some(agent) = agent {
            call["agent"] = json!(agent);
        }
        json!({ "call": call }).to_string().into_bytes()
    }

    /// The registered row pins the dsh declaration: description, catalog
    /// parameters, the four-field output schema, the three endpoints, and
    /// the absent optional fields.
    #[test]
    fn worktree_registration_pins_the_row() {
        let row = tool_registration();
        assert_eq!(row["name"], json!("create_worktree"));
        assert_eq!(
            row["description"],
            json!(crate::catalog_gen::CREATE_WORKTREE_DESCRIPTION)
        );
        assert_eq!(
            row["parameters"],
            crate::schema::create_worktree_parameters()
        );
        assert_eq!(
            row["output"]["schema"],
            crate::schema::create_worktree_output_schema()
        );
        assert_eq!(row["execute"]["service"], json!("worktree-tool"));
        assert_eq!(row["execute"]["method"], json!(METHOD_EXECUTE));
        assert_eq!(row["output"]["render"]["method"], json!(METHOD_RENDER));
        assert_eq!(row["presentCall"]["method"], json!(METHOD_PRESENT_CALL));
        for absent in [
            "isConcurrencySafe",
            "presentResult",
            "presentationMeta",
            "timeoutMs",
        ] {
            assert!(row.get(absent).is_none(), "{absent} stays absent");
        }
    }

    /// A call forwards the agent, request, token, and tool-call binding and
    /// wraps the canonical record as the body value.
    #[test]
    fn execute_forwards_the_request_and_returns_the_value() {
        let fake = fake_host();
        let shared = shared_for(fake);
        let reply = dispatch(
            &shared,
            METHOD_EXECUTE,
            &execute_frame(&json!({"name": "topic", "from": "HEAD~1"}), Some("agent-1")),
        )
        .expect("execute");
        let doc: Value = serde_json::from_slice(&reply).expect("body reply");
        assert_eq!(doc["value"]["branch"], json!("topic"));
        assert_eq!(doc["value"]["baseCommit"], json!("abc"));
        let calls = fake.calls.lock().expect("calls lock").clone();
        let (service, method, payload) = calls
            .iter()
            .find(|(service, _, _)| service == "worktrees")
            .expect("the worktrees call");
        assert_eq!(service, "worktrees");
        assert_eq!(*method, fr_wire::services::worktrees::METHOD_CREATE);
        assert_eq!(payload["agent"], json!("agent-1"));
        assert_eq!(
            payload["request"],
            json!({"name": "topic", "from": "HEAD~1"})
        );
        assert_eq!(payload["token"], json!(7));
        assert_eq!(
            payload["tool_call"],
            json!({"call_id": "call-1", "root_call_id": "call-1"})
        );
    }

    /// A missing calling agent refuses with the dsh text before any
    /// service call.
    #[test]
    fn execute_requires_a_calling_agent() {
        let fake = fake_host();
        let shared = shared_for(fake);
        let reply = dispatch(&shared, METHOD_EXECUTE, &execute_frame(&json!({}), None))
            .expect("body reply");
        let doc: Value = serde_json::from_slice(&reply).expect("body reply JSON");
        assert_eq!(
            doc["error"]["message"],
            json!("create_worktree requires a calling agent")
        );
        assert!(doc["error"].get("code").is_none());
    }

    /// A service refusal becomes the plain-Error body envelope carrying the
    /// worktree message.
    #[test]
    fn execute_maps_the_service_refusal() {
        let fake = fake_host();
        *fake.worktree_reply.lock().expect("reply lock") = (
            STATUS_FAILED,
            br#"{"error":"worktree branch already exists: topic"}"#.to_vec(),
        );
        let shared = shared_for(fake);
        let reply = dispatch(
            &shared,
            METHOD_EXECUTE,
            &execute_frame(&json!({"name": "topic"}), Some("agent-1")),
        )
        .expect("body reply");
        let doc: Value = serde_json::from_slice(&reply).expect("body reply JSON");
        assert_eq!(
            doc["error"]["message"],
            json!("worktree branch already exists: topic")
        );
        assert_eq!(doc["error"]["name"], json!("Error"));
    }

    /// Render emits one text block with the compact JSON record; presentCall
    /// emits the generic card with the raw arguments.
    #[test]
    fn render_and_present_call_pin_the_shapes() {
        let value = json!({
            "path": "/repo/.agents/worktrees/topic",
            "branch": "topic",
            "baseCommit": "abc",
            "repositoryRoot": "/repo",
        });
        let rendered = dispatch(
            &shared_for(fake_host()),
            METHOD_RENDER,
            &json!({"value": value}).to_string().into_bytes(),
        )
        .expect("render");
        let blocks: Value = serde_json::from_slice(&rendered).expect("render JSON");
        assert_eq!(blocks[0]["type"], json!("text"));
        let parsed: Value =
            serde_json::from_str(blocks[0]["text"].as_str().expect("text")).expect("JSON text");
        assert_eq!(parsed, value);
        let presented = dispatch(
            &shared_for(fake_host()),
            METHOD_PRESENT_CALL,
            &json!({"args": {"name": "topic"}}).to_string().into_bytes(),
        )
        .expect("present");
        let view: Value = serde_json::from_slice(&presented).expect("present JSON");
        assert_eq!(
            view,
            json!({"card": "generic", "title": "create_worktree", "rawInput": {"name": "topic"}})
        );
    }

    /// Setup registers the row and grant; teardown unregisters the row.
    #[test]
    fn setup_and_teardown_wire_the_tool_row() {
        let fake = fake_host();
        let host = HostExports {
            host_handle: std::ptr::from_ref(fake).cast_mut().cast(),
            require: fake_require,
            grant: fake_grant,
            ..fr_wire::vtable::inert_host_exports()
        };
        // SAFETY: the host vtable outlives the setup call and the config
        // pointer is null with a zero length (the absent-config contract).
        let handle = unsafe { setup(&raw const host, std::ptr::null(), 0) };
        assert!(!handle.is_null());
        let frame = execute_frame(&json!({}), Some("agent-1"));
        let mut out = vec![0_u8; 256];
        let mut out_len = 0_usize;
        // SAFETY: the handle came from setup above, the frame buffer is
        // readable for its length, and the out buffer is caller-owned.
        let status = unsafe {
            call(
                handle,
                METHOD_EXECUTE,
                frame.as_ptr(),
                frame.len(),
                out.as_mut_ptr(),
                out.len(),
                &raw mut out_len,
            )
        };
        assert_eq!(status, STATUS_OK, "the registered face serves execute");
        // SAFETY: the handle came from setup above and is torn down once.
        unsafe { teardown(handle) };
        let calls = fake.calls.lock().expect("calls lock").clone();
        assert!(calls.iter().any(|(service, method, _)| {
            service == "tools" && *method == fr_wire::services::tools::METHOD_REGISTER
        }));
        assert!(calls.iter().any(|(service, method, payload)| {
            service == "tools"
                && *method == fr_wire::services::tools::METHOD_UNREGISTER
                && payload["id"] == json!("create_worktree")
        }));
    }
}
