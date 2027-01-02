// Rust guideline compliant 2026-12-17
//! The dylib shell: the `worktrees` service plugin (dsh
//! `packages/experimental/worktree` 1:1).
//!
//! The descriptor provides `worktrees` and injects the consumed faces:
//! `working-directory`, `fs`, `subprocess`, `sandbox`, `sandbox-policy`,
//! plus `tools` for the fr wire abort-state probe (the lsp-stdio
//! precedent; dsh's in-process `AbortSignal` cannot cross the dynamic
//! channel). The activation validates the row config fail-closed.

use dougong_abi::{HostExports, STATUS_CAPACITY, STATUS_FAILED, STATUS_OK, write_out};
use fr_wire::services::worktrees::{
    CreateWorktreeRequest, EnterWorktreeRequest, METHOD_CLEANUP_OF, METHOD_CREATE, METHOD_DESCRIBE,
    METHOD_ENTER, METHOD_EXIT, SERVICE_NAME,
};
use serde_json::{Value, json};

use crate::config::Config;
use crate::outbound::Outbound;
use crate::service::Worktrees;

/// The plugin name (the loader row's `name` field).
pub const PLUGIN_NAME: &str = "fr-worktree";

/// The descriptor listen id bound to `workspace/session-archived`.
pub const EV_ARCHIVED: u32 = 1;
/// The descriptor listen id bound to `workspace/session-unarchiving`.
pub const EV_UNARCHIVING: u32 = 2;
/// The descriptor listen id bound to `settings/applied` (live row config).
pub const EV_APPLIED: u32 = 3;

/// The descriptor the loader consumes.
const DESCRIPTOR: &str = concat!(
    r#"{"name":"fr-worktree","version":""#,
    env!("CARGO_PKG_VERSION"),
    r#"","provide":["worktrees"],"inject":["working-directory","fs","subprocess","sandbox","sandbox-policy","session-persistence","tools"],"listen":{"workspace/session-archived":1,"workspace/session-unarchiving":2,"settings/applied":3}}"#
);

/// The shell state: the owned worktree domain.
pub struct ShellState {
    service: Worktrees,
}

impl std::fmt::Debug for ShellState {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ShellState")
            .field("service", &self.service)
            .finish()
    }
}

impl ShellState {
    /// Builds a shell over one service (tests drive the export entries
    /// without going through `setup`).
    #[cfg(test)]
    pub(crate) const fn with_service(service: Worktrees) -> Self {
        Self { service }
    }

    /// The hosted service (tests read live config state through it).
    #[cfg(test)]
    pub(crate) const fn service_for_test(&self) -> &Worktrees {
        &self.service
    }

    /// Serves one method invocation.
    ///
    /// # Errors
    ///
    /// Returns the payload decode refusal, the missing required field,
    /// an unknown method, or the domain creation refusal (the enter and
    /// exit refusals carry their dsh code as a `"<CODE>: "` prefix).
    pub fn serve(&self, method: u32, payload: &[u8]) -> Result<Vec<u8>, String> {
        let request: Value = if payload.is_empty() {
            json!({})
        } else {
            serde_json::from_slice(payload)
                .map_err(|error| format!("worktrees payload must be JSON: {error}"))?
        };
        let reply = match method {
            METHOD_DESCRIBE => json!({
                "name": PLUGIN_NAME,
                "service": SERVICE_NAME,
                "abiVersion": dougong_abi::ABI_VERSION,
                "methods": ["describe", "create", "enter", "exit", "cleanupOf"],
            }),
            METHOD_CREATE => {
                let agent = request
                    .get("agent")
                    .and_then(Value::as_str)
                    .ok_or_else(|| "worktrees create payload requires agent".to_owned())?;
                let create_request = match request.get("request").filter(|value| !value.is_null()) {
                    None => CreateWorktreeRequest::default(),
                    Some(value) => serde_json::from_value(value.clone()).map_err(|error| {
                        format!("worktrees create request decode failed: {error}")
                    })?,
                };
                let token = request.get("token").and_then(Value::as_u64);
                let tool_call = request.get("tool_call").filter(|value| value.is_object());
                let created = self
                    .service
                    .create(agent, &create_request, token, tool_call)?;
                serde_json::to_value(created)
                    .map_err(|error| format!("worktrees create reply encode failed: {error}"))?
            }
            METHOD_ENTER => {
                let agent = request
                    .get("agent")
                    .and_then(Value::as_str)
                    .ok_or_else(|| "worktrees enter payload requires agent".to_owned())?;
                let enter_request: EnterWorktreeRequest = request
                    .get("request")
                    .cloned()
                    .ok_or_else(|| "worktrees enter payload requires request".to_owned())
                    .and_then(|value| {
                        serde_json::from_value(value).map_err(|error| {
                            format!("worktrees enter request decode failed: {error}")
                        })
                    })?;
                let token = request.get("token").and_then(Value::as_u64);
                let tool_call = request.get("tool_call").filter(|value| value.is_object());
                let entered = self
                    .service
                    .enter(agent, &enter_request, token, tool_call)
                    .map_err(|error| format!("{}: {}", error.code, error.message))?;
                serde_json::to_value(entered)
                    .map_err(|error| format!("worktrees enter reply encode failed: {error}"))?
            }
            METHOD_EXIT => {
                let agent = request
                    .get("agent")
                    .and_then(Value::as_str)
                    .ok_or_else(|| "worktrees exit payload requires agent".to_owned())?;
                let token = request.get("token").and_then(Value::as_u64);
                let tool_call = request.get("tool_call").filter(|value| value.is_object());
                let exited = self
                    .service
                    .exit(agent, token, tool_call)
                    .map_err(|error| format!("{}: {}", error.code, error.message))?;
                serde_json::to_value(exited)
                    .map_err(|error| format!("worktrees exit reply encode failed: {error}"))?
            }
            METHOD_CLEANUP_OF => {
                let session_id = request
                    .get("sessionId")
                    .and_then(Value::as_str)
                    .filter(|value| !value.is_empty())
                    .ok_or_else(|| "worktrees cleanupOf payload requires sessionId".to_owned())?;
                let revision = match request.get("revision") {
                    None | Some(Value::Null) => None,
                    Some(value) => match value.as_u64() {
                        Some(revision) => Some(revision),
                        None => {
                            return Err(
                                "worktrees cleanupOf revision must be a non-negative integer or null"
                                    .to_owned(),
                            );
                        }
                    },
                };
                let cleanup = self.service.cleanup_of(session_id, revision);
                json!({ "cleanup": cleanup })
            }
            other => {
                return Err(format!("{PLUGIN_NAME} provides no service method {other}"));
            }
        };
        serde_json::to_vec(&reply)
            .map_err(|error| format!("worktrees reply encode failed: {error}"))
    }
}

/// Writes one activation refusal where an operator can read it (the loader
/// only reports that setup returned null).
fn report_setup_failure(message: &str) {
    eprintln!("fr: {PLUGIN_NAME}: {message}");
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
    let config = match Config::parse(&config_value) {
        Ok(config) => config,
        Err(reason) => {
            report_setup_failure(&reason);
            return std::ptr::null_mut();
        }
    };
    // SAFETY: the host exports pointer is valid for the duration of setup;
    // the vtable is copied by value.
    let host = unsafe { *host };
    let service = Worktrees::new(Outbound::new(host), config);
    Box::into_raw(Box::new(ShellState { service })).cast::<std::ffi::c_void>()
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
    let payload: &[u8] = if in_len == 0 || in_data.is_null() {
        &[]
    } else {
        // SAFETY: the host contract delivers `in_data` valid for `in_len`
        // readable bytes.
        unsafe { fr_host_link::read_host_slice(in_data, in_len) }
    };
    // SAFETY: the handle was produced by `setup` and is valid until the
    // matching `teardown`; the host serializes calls per the export-table
    // contract.
    let state = unsafe { &*(handle.cast::<ShellState>()) };
    match state.serve(method, payload) {
        Ok(reply) => {
            // SAFETY: host buffer contract.
            if unsafe { write_out(&reply, out, cap, out_len) } {
                STATUS_OK
            } else {
                STATUS_CAPACITY
            }
        }
        Err(text) => {
            let body = json!({ "error": text }).to_string();
            // SAFETY: host buffer contract.
            let _ = unsafe { write_out(body.as_bytes(), out, cap, out_len) };
            STATUS_FAILED
        }
    }
}

/// Writes one JSON error reply and returns `STATUS_FAILED`.
///
/// # Safety
///
/// `out`/`cap`/`out_len` follow the host buffer contract.
unsafe fn fail_out(out: *mut u8, cap: usize, out_len: *mut usize, message: &str) -> i32 {
    let body = json!({ "error": message }).to_string();
    // SAFETY: host buffer contract.
    let _ = unsafe { write_out(body.as_bytes(), out, cap, out_len) };
    STATUS_FAILED
}

/// Writes one JSON error reply through the host buffer contract.
fn fail(out: *mut u8, cap: usize, out_len: *mut usize, message: &str) -> i32 {
    // SAFETY: callers pass the host-provided output buffer and length slot.
    unsafe { fail_out(out, cap, out_len, message) }
}

/// Parses one event payload document.
fn event_payload(payload: &[u8], event: &str) -> Result<Value, String> {
    serde_json::from_slice(payload).map_err(|error| format!("{event} payload is not JSON: {error}"))
}

/// Reads an optional archived-session-id snapshot from an archive event.
fn archived_ids(parsed: &Value) -> Result<Option<Vec<String>>, String> {
    let Some(values) = parsed.get("archivedSessionIds") else {
        return Ok(None);
    };
    if values.is_null() {
        return Ok(None);
    }
    let Some(entries) = values.as_array() else {
        return Err("workspace/session-archived archivedSessionIds must be an array".to_owned());
    };
    let mut ids = Vec::with_capacity(entries.len());
    for entry in entries {
        let Some(id) = entry.as_str() else {
            return Err(
                "workspace/session-archived archivedSessionIds must contain strings".to_owned(),
            );
        };
        ids.push(id.to_owned());
    }
    Ok(Some(ids))
}

pub(crate) unsafe extern "C" fn on_event(
    handle: *mut std::ffi::c_void,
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
    let payload: &[u8] = if in_len == 0 || in_data.is_null() {
        &[]
    } else {
        // SAFETY: `in_data` is valid for `in_len` readable bytes per the
        // host contract.
        unsafe { fr_host_link::read_host_slice(in_data, in_len) }
    };
    // SAFETY: the handle was produced by `setup` and is valid until teardown.
    let state = unsafe { &*(handle.cast::<ShellState>()) };
    match event {
        EV_ARCHIVED => {
            let parsed = match event_payload(payload, "workspace/session-archived") {
                Ok(value) => value,
                Err(message) => return fail(out, cap, out_len, &message),
            };
            let Some(session_id) = parsed.get("sessionId").and_then(Value::as_str) else {
                return fail(
                    out,
                    cap,
                    out_len,
                    "workspace/session-archived payload requires sessionId",
                );
            };
            let archived = match archived_ids(&parsed) {
                Ok(ids) => ids,
                Err(message) => return fail(out, cap, out_len, &message),
            };
            state
                .service
                .reclamation()
                .on_archived(session_id, archived.as_deref());
        }
        EV_UNARCHIVING => {
            let parsed = match event_payload(payload, "workspace/session-unarchiving") {
                Ok(value) => value,
                Err(message) => return fail(out, cap, out_len, &message),
            };
            let Some(session_id) = parsed.get("sessionId").and_then(Value::as_str) else {
                return fail(
                    out,
                    cap,
                    out_len,
                    "workspace/session-unarchiving payload requires sessionId",
                );
            };
            state.service.reclamation().on_unarchiving(session_id);
        }
        EV_APPLIED => {
            let parsed = match event_payload(payload, fr_wire::services::settings::EVENT_APPLIED) {
                Ok(value) => value,
                Err(message) => return fail(out, cap, out_len, &message),
            };
            if parsed.get("name").and_then(Value::as_str) == Some(PLUGIN_NAME) {
                let value = parsed.get("value").cloned().unwrap_or(Value::Null);
                if let Err(message) = state.service.apply_config(&value) {
                    eprintln!("fr: {PLUGIN_NAME}: ignored invalid settings update: {message}");
                }
            }
        }
        other => {
            return fail(
                out,
                cap,
                out_len,
                &format!("unknown {PLUGIN_NAME} event {other}"),
            );
        }
    }
    // SAFETY: host buffer contract; an empty JSON object reply.
    if unsafe { write_out(b"{}", out, cap, out_len) } {
        STATUS_OK
    } else {
        STATUS_CAPACITY
    }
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
    // No waterfall listener is declared.
    STATUS_FAILED
}

pub(crate) unsafe extern "C" fn teardown(handle: *mut std::ffi::c_void) {
    if handle.is_null() {
        return;
    }
    // SAFETY: the handle was produced by `setup` and torn down exactly once.
    let state = unsafe { Box::from_raw(handle.cast::<ShellState>()) };
    state.service.dispose();
    drop(state);
}

#[cfg(test)]
mod tests {
    use super::*;

    fn state() -> ShellState {
        ShellState {
            service: Worktrees::new(
                Outbound::new(fr_wire::vtable::inert_host_exports()),
                Config::default(),
            ),
        }
    }

    /// The descriptor provides `worktrees` and injects the dsh faces plus
    /// the abort-state probe carrier.
    #[test]
    fn descriptor_pins_the_service_face_and_injects() {
        let descriptor: Value = serde_json::from_str(DESCRIPTOR).expect("descriptor JSON");
        assert_eq!(descriptor["name"], json!("fr-worktree"));
        assert_eq!(descriptor["provide"], json!(["worktrees"]));
        assert_eq!(
            descriptor["inject"],
            json!([
                "working-directory",
                "fs",
                "subprocess",
                "sandbox",
                "sandbox-policy",
                "session-persistence",
                "tools"
            ])
        );
        assert_eq!(
            descriptor["listen"],
            json!({
                "workspace/session-archived": 1,
                "workspace/session-unarchiving": 2,
                "settings/applied": 3
            })
        );
    }

    /// Describe echoes the small-provider metadata triple and the method
    /// list.
    #[test]
    fn describe_reports_the_service_metadata() {
        let state = state();
        let reply: Value =
            serde_json::from_slice(&state.serve(METHOD_DESCRIBE, b"{}").expect("describe"))
                .expect("describe JSON");
        assert_eq!(reply["name"], json!("fr-worktree"));
        assert_eq!(reply["service"], json!("worktrees"));
        assert_eq!(
            reply["methods"],
            json!(["describe", "create", "enter", "exit", "cleanupOf"])
        );
    }

    /// A create without the calling agent refuses through the error
    /// channel before touching any dependency.
    #[test]
    fn create_requires_the_calling_agent() {
        let state = state();
        let error = state.serve(METHOD_CREATE, b"{}").unwrap_err();
        assert_eq!(error, "worktrees create payload requires agent");
    }

    /// The wire selectors stay equal to the shared fr-wire constants.
    #[test]
    fn selectors_pin_the_fr_wire_constants() {
        assert_eq!(SERVICE_NAME, fr_wire::services::worktrees::SERVICE_NAME);
        assert_eq!(
            METHOD_DESCRIBE,
            fr_wire::services::worktrees::METHOD_DESCRIBE
        );
        assert_eq!(METHOD_CREATE, fr_wire::services::worktrees::METHOD_CREATE);
    }
}
