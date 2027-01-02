// Rust guideline compliant 2026-12-18
//! The C-ABI dylib shell for the model-facing workflow tool plugin.

use std::ffi::c_void;
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use dougong_abi::{HostExports, STATUS_CAPACITY, STATUS_FAILED, STATUS_OK, write_out};
use fr_wire::services::system_prompt::{
    METHOD_REGISTER_SECTION, METHOD_UNREGISTER, SERVICE_NAME as SYSTEM_PROMPT_SERVICE,
};
use fr_wire::services::tools::{
    METHOD_ABORT_STATE, METHOD_REGISTER as METHOD_REGISTER_TOOL,
    METHOD_UNREGISTER as METHOD_UNREGISTER_TOOL, SERVICE_NAME as TOOLS_SERVICE,
};
use fr_wire::services::workflow as workflow_wire;
use fr_wire::services::workflow_tool::{
    METHOD_EXECUTE, METHOD_PRESENT_CALL, METHOD_RENDER, SERVICE_NAME as TOOL_SERVICE,
};
use serde_json::{Value, json};

use crate::config::RowConfig;
use crate::schema::{workflow_output_schema, workflow_parameters};
use crate::workflow_texts;

/// The plugin name (the loader row and schema key).
pub const PLUGIN_NAME: &str = "fr-tool-workflow";

/// The descriptor: provide the endpoint face and consume the dsh faces.
const DESCRIPTOR: &str = concat!(
    r#"{"name":"fr-tool-workflow","version":""#,
    env!("CARGO_PKG_VERSION"),
    r#"","provide":["workflow-tool"],"inject":["tools","workflowEngine","system-prompt"]}"#
);

/// The copied host vtable (require/grant).
#[derive(Clone, Copy)]
struct HostSeam {
    host: HostExports,
}

impl HostSeam {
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
            // SAFETY: the copied vtable is live until teardown; buffers
            // are caller-owned.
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
                        br#"{"error":"reply exceeds the size ceiling"}"#.to_vec(),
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

    fn require_json(&self, service: &str, method: u32, payload: &Value) -> Result<Value, String> {
        let bytes = serde_json::to_vec(payload).map_err(|error| error.to_string())?;
        let reply = self
            .require(service, method, &bytes)
            .map_err(|(_, body)| error_message(&body))?;
        serde_json::from_slice(&reply).map_err(|error| format!("reply decode failed: {error}"))
    }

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

/// Extracts one service error message.
fn error_message(body: &[u8]) -> String {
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

/// The per-activation shell state.
struct ShellState {
    host: HostSeam,
    config: RowConfig,
    tool_id: Mutex<Option<String>>,
    section_name: Mutex<Option<String>>,
    closed: AtomicBool,
}

/// One failed endpoint call: status and body.
#[derive(Debug)]
struct ShellFailure {
    status: i32,
    body: Vec<u8>,
}

fn body_error(message: &str) -> Vec<u8> {
    json!({ "error": { "name": "Error", "message": message } })
        .to_string()
        .into_bytes()
}

fn decode(payload: &[u8]) -> Result<Value, ShellFailure> {
    serde_json::from_slice(payload).map_err(|error| ShellFailure {
        status: STATUS_FAILED,
        body: body_error(&format!("frame decode failed: {error}")),
    })
}

/// Composes the prompt-section text around the configured tool name.
fn section_text(tool_name: &str) -> String {
    format!(
        "{}{tool_name}{}",
        workflow_texts::WORKFLOW_SECTION_TEXT_HEAD,
        workflow_texts::WORKFLOW_SECTION_TEXT_TAIL
    )
}

/// The tool registration payload (dsh `ctx.tools.register`).
fn tool_registration(config: &RowConfig) -> Value {
    let mut registration = json!({
        "name": config.tool_name,
        "description": workflow_texts::WORKFLOW_DESCRIPTION,
        "parameters": workflow_parameters(config.enable_run_in_background),
        "output": {
            "schema": workflow_output_schema(),
            "render": { "service": TOOL_SERVICE, "method": METHOD_RENDER },
        },
        "execute": { "service": TOOL_SERVICE, "method": METHOD_EXECUTE },
        "presentCall": { "service": TOOL_SERVICE, "method": METHOD_PRESENT_CALL },
    });
    crate::dialect::standardize_required(&mut registration);
    registration
}

/// Registers the tool row, its prompt section, and the tools grant; any
/// failure fails the activation (fail-closed) and rolls back earlier
/// registrations.
fn register_face(state: &ShellState) -> Result<(), String> {
    let registration = tool_registration(&state.config);
    let reply = state
        .host
        .require(
            TOOLS_SERVICE,
            METHOD_REGISTER_TOOL,
            registration.to_string().as_bytes(),
        )
        .map_err(|(status, body)| {
            format!(
                "{PLUGIN_NAME}: tool registration failed with status {status}: {}",
                error_message(&body)
            )
        })?;
    let id = serde_json::from_slice::<Value>(&reply)
        .ok()
        .and_then(|doc| doc.get("id").and_then(Value::as_str).map(str::to_owned));
    let Some(id) = id else {
        return Err(format!(
            "{PLUGIN_NAME}: tool registration reply carries no id"
        ));
    };
    *state
        .tool_id
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner) = Some(id.clone());
    if let Err(reason) = register_section(state) {
        let _ = state.host.require(
            TOOLS_SERVICE,
            METHOD_UNREGISTER_TOOL,
            json!({ "id": id }).to_string().as_bytes(),
        );
        return Err(reason);
    }
    let granted = state.host.grant(TOOLS_SERVICE, TOOL_SERVICE);
    if granted != STATUS_OK {
        let _ = unregister_section(state);
        let _ = state.host.require(
            TOOLS_SERVICE,
            METHOD_UNREGISTER_TOOL,
            json!({ "id": id }).to_string().as_bytes(),
        );
        return Err(format!(
            "{PLUGIN_NAME}: grant {TOOL_SERVICE} to {TOOLS_SERVICE} failed with status {granted}"
        ));
    }
    Ok(())
}

fn register_section(state: &ShellState) -> Result<(), String> {
    let name = format!("tool:{}", state.config.tool_name);
    state
        .host
        .require_json(
            SYSTEM_PROMPT_SERVICE,
            METHOD_REGISTER_SECTION,
            &json!({
                "name": name,
                "order": 2600.0,
                "text": section_text(&state.config.tool_name),
                "requiresTool": state.config.tool_name,
            }),
        )
        .map_err(|error| format!("{PLUGIN_NAME}: register prompt section failed: {error}"))?;
    *state
        .section_name
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner) = Some(name);
    Ok(())
}

fn unregister_section(state: &ShellState) -> Result<(), String> {
    let name = state
        .section_name
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .take();
    let Some(name) = name else {
        return Ok(());
    };
    state
        .host
        .require_json(
            SYSTEM_PROMPT_SERVICE,
            METHOD_UNREGISTER,
            &json!({ "kind": "section", "name": name }),
        )
        .map(|_| ())
}

/// Whether the caller's tool execution has been aborted.
fn abort_state(host: &HostSeam, token: u64) -> bool {
    if token == 0 {
        return false;
    }
    host.require_json(
        TOOLS_SERVICE,
        METHOD_ABORT_STATE,
        &json!({ "token": token }),
    )
    .ok()
    .and_then(|reply| reply.get("aborted").and_then(Value::as_bool))
    .unwrap_or(false)
}

/// Maps a settled workflow result onto the tool value or error text.
fn map_result(run_id: &str, result: &Value) -> Result<Value, String> {
    let stop_reason = result
        .get("stopReason")
        .and_then(Value::as_str)
        .unwrap_or("error");
    match stop_reason {
        "completed" => Ok(json!({
            "kind": "foreground",
            "runId": run_id,
            "agentsStarted": result.get("agentsStarted").cloned().unwrap_or_else(|| json!(0)),
            "result": result.get("value").cloned().unwrap_or(Value::Null),
        })),
        "cancelled" => {
            let detail = result.get("error").and_then(Value::as_str);
            Err(detail.map_or_else(
                || "workflow run was cancelled".to_owned(),
                |detail| format!("workflow run was cancelled ({detail})"),
            ))
        }
        "error" => Err(format!(
            "workflow run failed: {}",
            result
                .get("error")
                .and_then(Value::as_str)
                .unwrap_or("unknown error")
        )),
        other => Err(format!("workflow run ended abnormally ({other})")),
    }
}

/// The tool body: start a run, poll it to settlement, dispose, and map
/// the outcome.
#[expect(
    clippy::too_many_lines,
    reason = "the dsh execute body's ordered validation, start, poll, and map steps read as one flow"
)]
fn serve_execute(state: &ShellState, payload: &[u8]) -> Result<Vec<u8>, ShellFailure> {
    let frame = decode(payload)?;
    let call = frame.get("call").cloned().unwrap_or(Value::Null);
    let arguments = call.get("arguments").cloned().unwrap_or(Value::Null);
    let Some(agent) = call.get("agent").and_then(Value::as_str) else {
        return Ok(body_error(
            "workflow tool requires a calling agent (exec.agent was undefined)",
        ));
    };
    let meta = arguments.get("meta").cloned().unwrap_or(Value::Null);
    let script = arguments.get("script").cloned().unwrap_or(Value::Null);
    let args = arguments.get("args").cloned();
    let background = arguments.get("run_in_background").and_then(Value::as_bool) == Some(true);
    if background && !state.config.enable_run_in_background {
        return Ok(body_error("run_in_background is disabled for this tool"));
    }
    let record = call.get("parent").is_none_or(Value::is_null);
    let mut request = json!({
        "script": script,
        "meta": meta,
        "args": args,
        "parent": agent,
        "record": record,
    });
    if request["args"].is_null() {
        request.as_object_mut().map(|object| object.remove("args"));
    }
    if background {
        let tool_call = json!({
            "callId": call.get("call_id").cloned().unwrap_or(Value::Null),
            "rootCallId": call
                .get("root_call_id")
                .cloned()
                .unwrap_or(Value::Null),
        });
        request["background"] = json!({
            "toolCall": tool_call,
            "maxResultChars": state.config.max_result_chars,
        });
    }
    let started = match state.host.require_json(
        workflow_wire::SERVICE_NAME,
        workflow_wire::METHOD_START,
        &request,
    ) {
        Ok(reply) => reply,
        Err(error) => return Ok(body_error(&error)),
    };
    let Some(run_id) = started
        .get("runId")
        .and_then(Value::as_str)
        .map(str::to_owned)
    else {
        return Ok(body_error("workflow start reply lacks runId"));
    };
    if background {
        let Some(job_id) = started
            .get("jobId")
            .and_then(Value::as_str)
            .map(str::to_owned)
        else {
            return Ok(body_error("workflow background start reply lacks jobId"));
        };
        return Ok(json!({
            "value": { "kind": "background", "jobId": job_id, "runId": run_id }
        })
        .to_string()
        .into_bytes());
    }
    let token = call.get("token").and_then(Value::as_u64).unwrap_or(0);
    let mut cancel_sent = false;
    let settled = loop {
        if !cancel_sent
            && abort_state(&state.host, token)
            && state
                .host
                .require_json(
                    workflow_wire::SERVICE_NAME,
                    workflow_wire::METHOD_CANCEL,
                    &json!({ "runId": run_id, "reason": "parent step aborted" }),
                )
                .is_ok()
        {
            cancel_sent = true;
        }
        match state.host.require_json(
            workflow_wire::SERVICE_NAME,
            workflow_wire::METHOD_POLL,
            &json!({ "runId": run_id }),
        ) {
            Ok(reply) => match reply.get("status").and_then(Value::as_str) {
                Some("running") => {}
                Some("settled") => {
                    break reply.get("result").cloned().unwrap_or(Value::Null);
                }
                _ => {
                    let _ = state.host.require_json(
                        workflow_wire::SERVICE_NAME,
                        workflow_wire::METHOD_DISPOSE,
                        &json!({ "runId": run_id }),
                    );
                    return Ok(body_error("workflow poll reply is malformed"));
                }
            },
            Err(error) => {
                let _ = state.host.require_json(
                    workflow_wire::SERVICE_NAME,
                    workflow_wire::METHOD_DISPOSE,
                    &json!({ "runId": run_id }),
                );
                return Ok(body_error(&error));
            }
        }
        let _outcome = fr_timeout::WaitToken::new().wait_for(Duration::from_millis(10));
    };
    let _ = state.host.require_json(
        workflow_wire::SERVICE_NAME,
        workflow_wire::METHOD_DISPOSE,
        &json!({ "runId": run_id }),
    );
    match map_result(&run_id, &settled) {
        Ok(value) => Ok(json!({ "value": value }).to_string().into_bytes()),
        Err(message) => Ok(body_error(&message)),
    }
}

/// The render endpoint: the background acceptance or the completed value.
fn serve_render(state: &ShellState, payload: &[u8]) -> Result<Vec<u8>, ShellFailure> {
    let frame = decode(payload)?;
    let args = frame.get("args").cloned().unwrap_or(Value::Null);
    let value = frame.get("value").cloned().unwrap_or(Value::Null);
    let name = args
        .get("meta")
        .and_then(|meta| meta.get("name"))
        .and_then(Value::as_str)
        .unwrap_or("workflow")
        .to_owned();
    let text = if value.get("kind").and_then(Value::as_str) == Some("background") {
        let job_id = value
            .get("jobId")
            .and_then(Value::as_str)
            .unwrap_or_default();
        format!(
            "workflow \"{name}\" started in the background as job {job_id}. Its return value arrives with the completion notice; check on it with job_output, stop it with job_kill."
        )
    } else {
        let agents_started = value
            .get("agentsStarted")
            .and_then(Value::as_u64)
            .unwrap_or(0);
        let result = value.get("result").cloned().unwrap_or(Value::Null);
        fr_workflow::render_result(
            &name,
            agents_started,
            &result,
            state.config.max_result_chars,
        )
    };
    Ok(json!([{ "type": "text", "text": text }])
        .to_string()
        .into_bytes())
}

/// The pending-call presentation endpoint (dsh `presentWorkflowCall`).
fn serve_present_call(payload: &[u8]) -> Result<Vec<u8>, ShellFailure> {
    let frame = decode(payload)?;
    let args = frame.get("args").cloned().unwrap_or(Value::Null);
    let name = args
        .get("meta")
        .and_then(|meta| meta.get("name"))
        .and_then(Value::as_str)
        .unwrap_or("workflow");
    let raw_input = args.get("script").cloned().unwrap_or(Value::Null);
    Ok(json!({
        "card": "generic",
        "title": format!("workflow: {name}"),
        "rawInput": raw_input,
    })
    .to_string()
    .into_bytes())
}

fn dispatch(state: &ShellState, method: u32, payload: &[u8]) -> Result<Vec<u8>, ShellFailure> {
    match method {
        METHOD_EXECUTE => serve_execute(state, payload),
        METHOD_RENDER => serve_render(state, payload),
        METHOD_PRESENT_CALL => serve_present_call(payload),
        other => Err(ShellFailure {
            status: STATUS_FAILED,
            body: body_error(&format!("unknown {PLUGIN_NAME} method {other}")),
        }),
    }
}

pub(crate) unsafe extern "C" fn name(out: *mut u8, cap: usize, len: *mut usize) -> i32 {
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

pub(crate) unsafe extern "C" fn setup(
    host: *const HostExports,
    config: *const u8,
    config_len: usize,
) -> *mut c_void {
    if host.is_null() {
        return std::ptr::null_mut();
    }
    let config_bytes: &[u8] = if config.is_null() {
        b"null"
    } else {
        // SAFETY: the activation contract keeps config readable for this call.
        unsafe { fr_host_link::read_host_slice(config, config_len) }
    };
    let Ok(config_value) = serde_json::from_slice::<Value>(config_bytes) else {
        eprintln!("fr: {PLUGIN_NAME}: activation refused: config is not JSON");
        return std::ptr::null_mut();
    };
    if let Err(error) = fr_schema::validate_plugin_config(PLUGIN_NAME, &config_value) {
        eprintln!("fr: {PLUGIN_NAME}: activation refused: config schema: {error}");
        return std::ptr::null_mut();
    }
    let row = match RowConfig::parse(config_bytes) {
        Ok(row) => row,
        Err(error) => {
            eprintln!("fr: {PLUGIN_NAME}: activation refused: {error}");
            return std::ptr::null_mut();
        }
    };
    // SAFETY: the host exports pointer is valid for setup; the vtable is
    // copied by value.
    let host = HostSeam {
        // SAFETY: the host exports pointer is valid for setup; the vtable
        // is copied by value.
        host: unsafe { *host },
    };
    let state = Box::new(ShellState {
        host,
        config: row,
        tool_id: Mutex::new(None),
        section_name: Mutex::new(None),
        closed: AtomicBool::new(false),
    });
    if let Err(reason) = register_face(&state) {
        eprintln!("fr: {PLUGIN_NAME}: activation refused: {reason}");
        return std::ptr::null_mut();
    }
    Box::into_raw(state).cast::<c_void>()
}

pub(crate) unsafe extern "C" fn call(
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
    // SAFETY: handle came from setup and is live until teardown.
    let state = unsafe { &*handle.cast::<ShellState>() };
    let payload: &[u8] = if in_len == 0 || in_data.is_null() {
        &[]
    } else {
        // SAFETY: valid for in_len bytes per the host contract.
        unsafe { fr_host_link::read_host_slice(in_data, in_len) }
    };
    if state.closed.load(Ordering::Acquire) {
        // SAFETY: host buffer contract.
        let _ = unsafe {
            write_out(
                br#"{"error":{"name":"Error","message":"workflow tool disposed"}}"#,
                out,
                cap,
                out_len,
            )
        };
        return STATUS_FAILED;
    }
    match dispatch(state, method, payload) {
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

pub(crate) unsafe extern "C" fn teardown(handle: *mut c_void) {
    if handle.is_null() {
        return;
    }
    // SAFETY: the handle was produced by setup and torn down exactly once.
    let state = unsafe { Box::from_raw(handle.cast::<ShellState>()) };
    state.closed.store(true, Ordering::Release);
    if let Err(error) = unregister_section(&state) {
        eprintln!("fr: {PLUGIN_NAME}: section unregister failed: {error}");
    }
    let tool_id = state
        .tool_id
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .take();
    if let Some(id) = tool_id {
        let payload = json!({ "id": id }).to_string();
        if let Err((status, body)) =
            state
                .host
                .require(TOOLS_SERVICE, METHOD_UNREGISTER_TOOL, payload.as_bytes())
        {
            eprintln!(
                "fr: {PLUGIN_NAME}: tool unregister failed with status {status}: {}",
                error_message(&body)
            );
        }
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
mod tests {
    use super::*;

    fn test_state(enable_run_in_background: bool) -> ShellState {
        ShellState {
            host: HostSeam {
                host: fr_wire::vtable::inert_host_exports(),
            },
            config: RowConfig {
                enable_run_in_background,
                ..RowConfig::default()
            },
            tool_id: Mutex::new(None),
            section_name: Mutex::new(None),
            closed: AtomicBool::new(false),
        }
    }

    #[test]
    fn section_text_composes_the_generated_template() {
        assert_eq!(
            section_text("workflow"),
            format!(
                "{}workflow{}",
                workflow_texts::WORKFLOW_SECTION_TEXT_HEAD,
                workflow_texts::WORKFLOW_SECTION_TEXT_TAIL
            )
        );
        assert!(section_text("workflow").starts_with("Use the workflow tool ONLY"));
    }

    #[test]
    fn tool_registration_hides_background_when_disabled() {
        let config = RowConfig::default();
        let registration = tool_registration(&config);
        assert_eq!(registration["name"], json!("workflow"));
        assert!(registration["parameters"]["properties"]["run_in_background"]["type"].is_string());
        let disabled = RowConfig {
            enable_run_in_background: false,
            ..RowConfig::default()
        };
        let registration = tool_registration(&disabled);
        assert!(
            registration["parameters"]["properties"]
                .get("run_in_background")
                .is_none()
        );
    }

    #[test]
    fn render_and_present_call_pin_the_two_envelopes() {
        let state = test_state(true);
        let foreground = json!({
            "args": {"meta": {"name": "audit"}, "script": "return 1"},
            "value": {
                "kind": "foreground",
                "runId": "run-1",
                "agentsStarted": 2,
                "result": {"ok": true},
            },
        });
        let rendered: Value = serde_json::from_slice(
            &serve_render(&state, foreground.to_string().as_bytes()).expect("render"),
        )
        .expect("json");
        let text = rendered[0]["text"].as_str().expect("text");
        assert!(text.starts_with("workflow \"audit\" completed (2 agents).\nReturn value:\n"));
        assert!(text.contains("\"ok\": true"));
        let background = json!({
            "args": {"meta": {"name": "audit"}},
            "value": {"kind": "background", "jobId": "workflow-abc", "runId": "run-1"},
        });
        let rendered: Value = serde_json::from_slice(
            &serve_render(&state, background.to_string().as_bytes()).expect("render"),
        )
        .expect("json");
        assert_eq!(
            rendered[0]["text"],
            "workflow \"audit\" started in the background as job workflow-abc. Its return value arrives with the completion notice; check on it with job_output, stop it with job_kill."
        );
        let card: Value = serde_json::from_slice(
            &serve_present_call(
                json!({
                    "args": {
                        "meta": {"name": "audit"},
                        "script": "return 1",
                    },
                })
                .to_string()
                .as_bytes(),
            )
            .expect("present"),
        )
        .expect("json");
        assert_eq!(card["card"], json!("generic"));
        assert_eq!(card["title"], json!("workflow: audit"));
        assert_eq!(card["rawInput"], json!("return 1"));
    }

    #[test]
    fn execute_refuses_missing_agent_and_disabled_background() {
        let state = test_state(true);
        let no_agent = serve_execute(
            &state,
            json!({"call": {"arguments": {}}}).to_string().as_bytes(),
        )
        .expect("reply");
        assert!(
            String::from_utf8_lossy(&no_agent)
                .contains("workflow tool requires a calling agent (exec.agent was undefined)")
        );
        let disabled = test_state(false);
        let reply = serve_execute(
            &disabled,
            json!({
                "call": {
                    "agent": "parent-1",
                    "arguments": {
                        "meta": {"name": "audit", "description": "d"},
                        "script": "return 1",
                        "run_in_background": true,
                    },
                },
            })
            .to_string()
            .as_bytes(),
        )
        .expect("reply");
        assert!(
            String::from_utf8_lossy(&reply).contains("run_in_background is disabled for this tool")
        );
    }

    #[test]
    fn result_mapping_covers_the_three_stop_reasons() {
        let completed = json!({
            "value": {"ok": true},
            "stopReason": "completed",
            "agentsStarted": 2,
        });
        let value = map_result("run-1", &completed).expect("completed");
        assert_eq!(value["kind"], json!("foreground"));
        assert_eq!(value["agentsStarted"], json!(2));
        let cancelled = json!({"value": null, "stopReason": "cancelled", "error": "why"});
        assert_eq!(
            map_result("run-1", &cancelled).unwrap_err(),
            "workflow run was cancelled (why)"
        );
        let failed = json!({"value": null, "stopReason": "error", "error": "boom"});
        assert_eq!(
            map_result("run-1", &failed).unwrap_err(),
            "workflow run failed: boom"
        );
    }
}
