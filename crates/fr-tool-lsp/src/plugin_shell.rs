// Rust guideline compliant 2026-11-14
//! The dylib shell: the `lsp` tool plugin (dsh `tool-lsp` 1:1).
//!
//! `setup` registers the `tool:lsp` prompt section, the tool row (its
//! execute/render/present endpoints ride this plugin's own face), and the
//! grant that lets the tools fabric reach that face. The body forwards to
//! the `lsp` service with the configured timeout budget and the execution
//! token the abort probe reads; `teardown` unregisters the row.

use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};

use dougong_abi::{ABI_VERSION, HostExports, STATUS_CAPACITY, STATUS_FAILED, STATUS_OK, write_out};
use fr_wire::services::lsp::{METHOD_QUERY, SERVICE_NAME as LSP_SERVICE};
use fr_wire::services::system_prompt::{
    METHOD_REGISTER_SECTION, METHOD_UNREGISTER as METHOD_UNREGISTER_SECTION,
    SERVICE_NAME as PROMPT_SERVICE,
};
use fr_wire::services::tools::{
    METHOD_REGISTER as METHOD_REGISTER_TOOL, METHOD_UNREGISTER as METHOD_UNREGISTER_TOOL,
    SERVICE_NAME as TOOLS_SERVICE,
};
use fr_wire::services::working_directory::{
    METHOD_ENSURE, SERVICE_NAME as WORKING_DIRECTORY_SERVICE,
};
use serde_json::{Value, json};

use crate::catalog_gen::{LSP_DESCRIPTION, LSP_SECTION_TEXT};
use crate::render::{self, LSP_ERROR_NAME};
use crate::schema::{lsp_output_schema, lsp_parameters};

/// The plugin name (the loader row's `name` field).
const PLUGIN_NAME: &str = "fr-tool-lsp";

/// The plugin's own endpoint face (the tool row references it).
pub const SERVICE_NAME: &str = "lsp-tool";
/// The tool body endpoint.
pub const METHOD_EXECUTE: u32 = 0;
/// The output render endpoint.
pub const METHOD_RENDER: u32 = 1;
/// The pending-call presentation endpoint.
pub const METHOD_PRESENT_CALL: u32 = 2;

/// The `tool:lsp` prompt-section name and order (dsh `TOOL_LSP`).
const SECTION_NAME: &str = "tool:lsp";
const SECTION_ORDER: f64 = 2200.0;

const DEFAULT_MAX_LOCATIONS: u64 = 100;
const DEFAULT_MAX_RESULT_CHARS: u64 = 16_000;
const DEFAULT_LSP_TIMEOUT_MS: u64 = 60_000;
/// The ABI timer bound, from `fr-timeout`'s single source (2^31-1 is
/// exactly representable as u64).
#[expect(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    reason = "2^31-1 is exactly representable as u64"
)]
const MAX_TIMER_DELAY_MS: u64 = fr_timeout::MAX_TIMER_DELAY_MS as u64;

/// The descriptor: provide the endpoint face, consume the four dsh
/// services (tools for the registration, lsp for the queries,
/// system-prompt for the section, working-directory for the workspace).
const DESCRIPTOR: &str = concat!(
    r#"{"name":"","#,
    r#""version":""#,
    env!("CARGO_PKG_VERSION"),
    r#"","provide":["lsp-tool"],"inject":["tools","lsp","system-prompt","working-directory"]}"#
);

/// The resolved plugin configuration.
#[derive(Debug, Clone, Copy)]
struct Config {
    max_locations: u64,
    max_result_chars: u64,
    timeout_ms: u64,
}

impl Config {
    /// Parses the kebab-case config object, applying the dsh defaults and
    /// the load-time assertions (positive integers, the timer bound).
    fn parse(value: &Value) -> Result<Self, String> {
        let field = |name: &str, default: u64| -> Result<u64, String> {
            let Some(raw) = value.get(name) else {
                return Ok(default);
            };
            let invalid = || format!("{PLUGIN_NAME} config: {name} must be a positive integer");
            let Value::Number(number) = raw else {
                return Err(invalid());
            };
            if let Some(value) = number.as_u64() {
                return if value >= 1 {
                    Ok(value)
                } else {
                    Err(invalid())
                };
            }
            let Some(float) = number.as_f64() else {
                return Err(invalid());
            };
            if float.is_finite() && float.fract() == 0.0 && float >= 1.0 {
                // The integral float prints without a fraction; a value
                // beyond the integer range fails this parse.
                return float
                    .to_string()
                    .parse::<u64>()
                    .map_or_else(|_| Err(invalid()), Ok);
            }
            Err(invalid())
        };
        let max_locations = field("max-locations", DEFAULT_MAX_LOCATIONS)?;
        let max_result_chars = field("max-result-chars", DEFAULT_MAX_RESULT_CHARS)?;
        let timeout_ms = field("timeout-ms", DEFAULT_LSP_TIMEOUT_MS)?;
        if timeout_ms > MAX_TIMER_DELAY_MS {
            return Err(format!(
                "{PLUGIN_NAME} config: timeout-ms must be a positive integer no greater than {MAX_TIMER_DELAY_MS}"
            ));
        }
        Ok(Self {
            max_locations,
            max_result_chars,
            timeout_ms,
        })
    }
}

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
                        br#"{"code":"LSP_INTERNAL","message":"reply exceeds the size ceiling"}"#
                            .to_vec(),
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
    config: Config,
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

impl ShellFailure {
    fn coded(status: i32, code: &str, message: &str) -> Self {
        Self {
            status,
            body: json!({ "code": code, "message": message })
                .to_string()
                .into_bytes(),
        }
    }
}

/// The tool row this plugin registers (dsh `ctx.tools.register`).
fn tool_registration(config: Config) -> Value {
    json!({
        "name": "lsp",
        "description": LSP_DESCRIPTION,
        "parameters": lsp_parameters(),
        "output": {
            "schema": lsp_output_schema(),
            "render": { "service": SERVICE_NAME, "method": METHOD_RENDER },
        },
        "execute": { "service": SERVICE_NAME, "method": METHOD_EXECUTE },
        "presentCall": { "service": SERVICE_NAME, "method": METHOD_PRESENT_CALL },
        "timeoutMs": config.timeout_ms,
    })
}

/// Decodes one frame.
fn decode(payload: &[u8]) -> Result<Value, ShellFailure> {
    serde_json::from_slice(payload).map_err(|error| {
        ShellFailure::coded(
            STATUS_FAILED,
            "LSP_BAD_REQUEST",
            &format!("frame decode failed: {error}"),
        )
    })
}

/// The tool body: parse → workspace ensure → `lsp` query → value/error.
fn serve_execute(shared: &Shared, payload: &[u8]) -> Result<Vec<u8>, ShellFailure> {
    let frame = decode(payload)?;
    let call = frame.get("call").cloned().unwrap_or(Value::Null);
    let arguments = call.get("arguments").cloned().unwrap_or(Value::Null);
    let input = match render::parse_args(&arguments) {
        Ok(input) => input,
        Err(error) => return Ok(body_error(error.code, &error.message)),
    };
    // No token is `None`, not `0`: 0 is a real dispatch slot id, so a
    // defaulted 0 made "no token" probe slot 0 (session.md item 54).
    let token = call.get("token").and_then(Value::as_u64);
    let Some(agent) = call.get("agent").and_then(Value::as_str) else {
        return Ok(body_error(
            "LSP_WORKSPACE_REQUIRED",
            "the lsp tool requires a session workspace cwd",
        ));
    };
    let ensure = shared
        .host
        .require(
            WORKING_DIRECTORY_SERVICE,
            METHOD_ENSURE,
            json!({ "agent": agent }).to_string().as_bytes(),
        )
        .map_err(|(status, body)| ShellFailure { status, body })?;
    let cwd = serde_json::from_slice::<Value>(&ensure)
        .ok()
        .and_then(|doc| doc.get("cwd").and_then(Value::as_str).map(str::to_owned));
    let Some(workspace_root) = cwd else {
        return Ok(body_error(
            "LSP_WORKSPACE_REQUIRED",
            "the lsp tool requires a session workspace cwd",
        ));
    };
    let query = json!({
        "operation": input.operation,
        "file_path": input.file_path,
        "position": { "line": input.line, "character": input.character },
        "workspace_root": workspace_root,
        "timeout_ms": shared.config.timeout_ms,
        "abort_token": token,
    });
    match shared
        .host
        .require(LSP_SERVICE, METHOD_QUERY, query.to_string().as_bytes())
    {
        Ok(body) => {
            let value: Value = serde_json::from_slice(&body).map_err(|error| {
                ShellFailure::coded(
                    STATUS_FAILED,
                    "LSP_INTERNAL",
                    &format!("lsp result decode failed: {error}"),
                )
            })?;
            let reply = json!({ "value": value });
            Ok(reply.to_string().into_bytes())
        }
        Err((status, body)) => {
            // The provider's status and body are kept: a body that does not
            // decode is still evidence, and collapsing it to the generic
            // unavailable text hides which provider refused and why
            // (session.md item 46).
            let doc: Option<Value> = serde_json::from_slice(&body).ok();
            let raw = String::from_utf8_lossy(&body);
            let code = doc
                .as_ref()
                .and_then(|doc| doc.get("code"))
                .and_then(Value::as_str)
                .unwrap_or("LSP_INTERNAL");
            let message = doc
                .as_ref()
                .and_then(|doc| doc.get("message"))
                .and_then(Value::as_str)
                .map_or_else(
                    || {
                        format!(
                            "lsp query failed with status {status}: {}",
                            truncate_for_message(&raw)
                        )
                    },
                    str::to_owned,
                );
            Ok(body_error(code, &message))
        }
    }
}

/// A bounded spelling of an undecodable provider body for the error text.
fn truncate_for_message(raw: &str) -> String {
    const MAX: usize = 300;
    let mut text: String = raw.chars().take(MAX).collect();
    if raw.chars().count() > MAX {
        text.push('…');
    }
    if text.is_empty() {
        "(empty body)".to_owned()
    } else {
        text
    }
}

/// The tool body failure envelope (`{error: {code, message, name}}`).
fn body_error(code: &str, message: &str) -> Vec<u8> {
    json!({
        "error": { "code": code, "message": message, "name": LSP_ERROR_NAME },
    })
    .to_string()
    .into_bytes()
}

/// The render endpoint: the two closed union arms over the config caps.
fn serve_render(shared: &Shared, payload: &[u8]) -> Result<Vec<u8>, ShellFailure> {
    let frame = decode(payload)?;
    let value = frame.get("value").cloned().unwrap_or(Value::Null);
    // The union is closed: a missing or unknown `kind` is a malformed
    // provider value, not a hover (falling through to hover rendered
    // "No hover information." for every typo).
    let text = match value.get("kind").and_then(Value::as_str) {
        Some("locations") => render::format_locations(
            value
                .get("locations")
                .cloned()
                .unwrap_or(Value::Array(Vec::new())),
            value
                .get("resolvedWorkspaceUri")
                .and_then(Value::as_str)
                .unwrap_or_default(),
            shared.config.max_locations,
            shared.config.max_result_chars,
        ),
        Some("hover") => render::format_hover(value.get("hover"), shared.config.max_result_chars),
        other => {
            return Err(ShellFailure::coded(
                STATUS_FAILED,
                "LSP_MALFORMED_RESPONSE",
                &format!(
                    "render needs a \"locations\" or \"hover\" value, got {}",
                    other.map_or_else(|| "no kind".to_owned(), |kind| format!("\"{kind}\"")),
                ),
            ));
        }
    };
    Ok(json!([{ "type": "text", "text": text }])
        .to_string()
        .into_bytes())
}

/// The pending-call presentation endpoint.
fn serve_present_call(payload: &[u8]) -> Result<Vec<u8>, ShellFailure> {
    let frame = decode(payload)?;
    let arguments = frame.get("args").cloned().unwrap_or(Value::Null);
    Ok(render::present_call(&arguments).to_string().into_bytes())
}

fn dispatch(shared: &Shared, method: u32, payload: &[u8]) -> Result<Vec<u8>, ShellFailure> {
    match method {
        METHOD_EXECUTE => serve_execute(shared, payload),
        METHOD_RENDER => serve_render(shared, payload),
        METHOD_PRESENT_CALL => serve_present_call(payload),
        other => Err(ShellFailure::coded(
            STATUS_FAILED,
            "LSP_BAD_REQUEST",
            &format!("unknown {PLUGIN_NAME} method {other}"),
        )),
    }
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

/// Registers the section, the tool row, and the face grant; any failure
/// fails the activation (fail-closed).
///
/// A failure after the section registration rolls that section back: the
/// activation will never tear down (setup returns null), so a leftover
/// section would keep telling the model about a tool that does not exist.
fn register_face(
    host: &HostSeam,
    config: Config,
    tool_id: &Mutex<Option<String>>,
) -> Result<(), String> {
    let section = json!({
        "name": SECTION_NAME,
        "order": SECTION_ORDER,
        "text": LSP_SECTION_TEXT,
    });
    host.require(
        PROMPT_SERVICE,
        METHOD_REGISTER_SECTION,
        section.to_string().as_bytes(),
    )
    .map_err(|(status, body)| {
        format!(
            "{PLUGIN_NAME}: section registration failed with status {status}: {}",
            String::from_utf8_lossy(&body)
        )
    })?;
    match register_tool_and_grant(host, config, tool_id) {
        Ok(()) => Ok(()),
        Err(error) => {
            unregister_section(host);
            Err(error)
        }
    }
}

/// The tool row registration and the face grant (see [`register_face`] for
/// the rollback).
fn register_tool_and_grant(
    host: &HostSeam,
    config: Config,
    tool_id: &Mutex<Option<String>>,
) -> Result<(), String> {
    let mut registration = tool_registration(config);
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
    let id = serde_json::from_slice::<Value>(&reply)
        .ok()
        .and_then(|doc| doc.get("id").and_then(Value::as_str).map(str::to_owned));
    let Some(id) = id else {
        return Err(format!(
            "{PLUGIN_NAME}: tool registration reply carries no id"
        ));
    };
    *lock_tool_id(tool_id) = Some(id.clone());
    let granted = host.grant(TOOLS_SERVICE, SERVICE_NAME);
    if granted != STATUS_OK {
        // The row exists but the fabric cannot reach this face; retire it so
        // the refusal does not leave a callable tool pointing at nothing.
        let payload = json!({ "id": id }).to_string();
        let _ = host.require(TOOLS_SERVICE, METHOD_UNREGISTER_TOOL, payload.as_bytes());
        return Err(format!(
            "{PLUGIN_NAME}: grant {SERVICE_NAME} to {TOOLS_SERVICE} failed with status {granted}"
        ));
    }
    Ok(())
}

/// Takes the tool-id lock, tolerating a poisoned holder (plain `Option`
/// state; a panic must not escape an `extern "C"` entry and abort the host).
fn lock_tool_id(tool_id: &Mutex<Option<String>>) -> std::sync::MutexGuard<'_, Option<String>> {
    tool_id
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

/// Unregisters the `tool:lsp` prompt section (the setup rollback).
fn unregister_section(host: &HostSeam) {
    let section = json!({ "kind": "section", "name": SECTION_NAME }).to_string();
    let _ = host.require(
        PROMPT_SERVICE,
        METHOD_UNREGISTER_SECTION,
        section.as_bytes(),
    );
}

/// Writes one activation refusal where an operator can read it (the loader's
/// own message carries no reason).
fn report_setup_failure(message: &str) {
    use std::io::Write as _;
    let _ = writeln!(std::io::stderr(), "fr: {PLUGIN_NAME}: {message}");
}

unsafe extern "C" fn setup(
    host: *const HostExports,
    config: *const u8,
    config_len: usize,
) -> *mut std::os::raw::c_void {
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
    // The loader can only report "setup returned null", which carries no
    // reason, so every refusal writes its text to the diagnostic sink —
    // `Config::parse` in particular names the exact field and bound.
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
    let config = match Config::parse(&config_value) {
        Ok(config) => config,
        Err(reason) => {
            report_setup_failure(&reason);
            return std::ptr::null_mut();
        }
    };
    let host = HostSeam {
        // SAFETY: the host exports pointer is valid for the duration of
        // `setup`; the vtable is copied by value.
        host: unsafe { *host },
    };
    let tool_id = Mutex::new(None);
    if let Err(reason) = register_face(&host, config, &tool_id) {
        report_setup_failure(&reason);
        return std::ptr::null_mut();
    }
    Box::into_raw(Box::new(ShellState {
        shared: Shared {
            host,
            config,
            tool_id,
            closed: AtomicBool::new(false),
        },
    }))
    .cast::<std::os::raw::c_void>()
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
        let _ = unsafe { write_out(br#"{"code":"LSP_DISPOSED"}"#, out, cap, out_len) };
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

unsafe extern "C" fn teardown(handle: *mut std::os::raw::c_void) {
    if handle.is_null() {
        return;
    }
    // SAFETY: the handle was produced by `setup` and torn down exactly once.
    let state = unsafe { Box::from_raw(handle.cast::<ShellState>()) };
    state.shared.closed.store(true, Ordering::Release);
    let tool_id = lock_tool_id(&state.shared.tool_id).take();
    if let Some(id) = tool_id {
        let payload = json!({ "id": id }).to_string();
        let _ =
            state
                .shared
                .host
                .require(TOOLS_SERVICE, METHOD_UNREGISTER_TOOL, payload.as_bytes());
    }
    // The section and the grant die with this activation (the kernel
    // revokes grants at teardown; the section is unregistered explicitly).
    let section = json!({ "kind": "section", "name": SECTION_NAME }).to_string();
    let _ = state.shared.host.require(
        PROMPT_SERVICE,
        METHOD_UNREGISTER_SECTION,
        section.as_bytes(),
    );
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
    // No listeners are declared; the host never routes events here.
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
    // No waterfall is declared.
    STATUS_FAILED
}

mod export;

#[cfg(test)]
mod tests;
