// Rust guideline compliant 2026-11-05
//! The dylib plugin shell: the descriptor, the activation-time
//! registrations, and the service dispatch.
//!
//! The descriptor provides `working-directory`, injects the consumed
//! faces, and declares one listener on the session lifecycle's
//! terminal edge (the per-session entry reclamation); the
//! activation-time registrations cover the durable change vocabulary,
//! the projection fold, and the prompt context.
//!
//! The activation declines fail-closed when any registration refuses
//! (the fr-llm-retry judgment): a half-wired working-directory owner
//! must not exist. The fallback directory reads the row's
//! `default-directory` (validated absolute, the dsh constructor check)
//! and falls back to the launch directory (the dsh
//! `config.defaultDirectory ?? process.cwd()` pair).
//!
//! This module is the crate's only dougong-abi consumer.

use std::sync::Arc;

use dougong_abi::{HostExports, STATUS_CAPACITY, STATUS_FAILED, STATUS_OK, write_out};
use serde_json::{Value, json};

/// The projection's wire view selector (re-exported for the shell tests
/// that pin the registration shape).
pub use crate::core::METHOD_VIEW;
use crate::core::{ColdLog, ProjectionState, WorkingDirectories, fold_from};
use crate::outbound::{
    Outbound, WireAbortProbe, WireAgentInject, WireSessionLog, declare_change_event,
    register_context, register_projection,
};
use crate::wire::{
    METHOD_CONTEXT_TEXT, METHOD_DESCRIBE, METHOD_ENSURE, METHOD_FOLD, METHOD_GET, METHOD_HOST,
    METHOD_SET, METHOD_SET_HOST, PLUGIN_NAME, SERVICE_NAME,
};

/// The descriptor the loader consumes: provides `working-directory`,
/// injects the declared services, one listener on the session
/// lifecycle's terminal edge.
///
/// The dsh `fs` inject rides the owner's D31 grant instead of a
/// declaration: `fs` is provided by fr-tools-builtin, which declares
/// `working-directory` — a declared inject would close the declaration
/// cycle tools-builtin -> working-directory -> fs(provider
/// tools-builtin) and gate both activations (the 2026-11-04 cycle-cut
/// ruling; the fs require passes through the grant, whose target is
/// committed first by this exact declaration edge).
const DESCRIPTOR: &[u8] = concat!(
    "{\"name\":\"fr-working-directory\",\"version\":\"",
    env!("CARGO_PKG_VERSION"),
    "\",\"provide\":[\"working-directory\"],\"inject\":[",
    "\"session-persistence\",\"session-projections\",",
    "\"system-prompt\",\"tools\"],\"listen\":",
    "{\"session/disposed\":1}}"
)
.as_bytes();

/// The `session/disposed` crossing id (the per-session entry reclamation
/// edge; dsh's `WeakMap` counterpart dies with the Session object).
pub const EV_SESSION_DISPOSED: u32 = 1;

/// The shell state: the owned working-directory domain.
pub struct ShellState {
    domain: WorkingDirectories,
}

impl std::fmt::Debug for ShellState {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ShellState").finish_non_exhaustive()
    }
}

impl ShellState {
    /// The shell over one owned domain.
    #[must_use]
    pub const fn new(domain: WorkingDirectories) -> Self {
        Self { domain }
    }

    /// Serves one method invocation.
    ///
    /// # Errors
    ///
    /// The payload decode refusal, an unknown method, or the domain
    /// refusal (the host surfaces it as the `{"error": <text>}`
    /// `STATUS_FAILED` detail the fr-approval carrier spells).
    pub fn serve(&self, method: u32, payload: &[u8]) -> Result<Vec<u8>, String> {
        let request: Value = if payload.is_empty() {
            json!({})
        } else {
            serde_json::from_slice(payload)
                .map_err(|error| format!("working-directory payload must be JSON: {error}"))?
        };
        let reply = match method {
            METHOD_DESCRIBE => json!({
                "name": PLUGIN_NAME,
                "service": SERVICE_NAME,
                "abiVersion": dougong_abi::ABI_VERSION,
            }),
            METHOD_GET => {
                let agent = word(&request, "agent")?;
                json!({ "cwd": self.domain.get(agent)? })
            }
            METHOD_SET => {
                let agent = word(&request, "agent")?;
                let path = request
                    .get("path")
                    .and_then(Value::as_str)
                    .unwrap_or_default();
                let token = optional_token(&request)?;
                json!({ "cwd": self.domain.set_with_token(agent, path, token)? })
            }
            METHOD_ENSURE => {
                let agent = word(&request, "agent")?;
                let token = optional_token(&request)?;
                json!({ "cwd": self.domain.ensure_with_token(agent, token)? })
            }
            METHOD_HOST => {
                let agent = word(&request, "agent")?;
                let host = self.domain.host(agent)?;
                json!({
                    "host": host.as_ref().map(|host| serde_json::json!({
                        "id": host.id,
                        "cwd": host.cwd,
                    })),
                })
            }
            METHOD_SET_HOST => {
                let agent = word(&request, "agent")?;
                let host = match request.get("host") {
                    None | Some(Value::Null) => None,
                    Some(Value::Object(object)) => {
                        let id = object
                            .get("id")
                            .and_then(Value::as_str)
                            .filter(|id| !id.is_empty())
                            .ok_or_else(|| {
                                "working-directory host.id must be a non-empty string".to_owned()
                            })?;
                        let cwd = object.get("cwd").and_then(Value::as_str).ok_or_else(|| {
                            "working-directory host.cwd must be a string".to_owned()
                        })?;
                        Some(crate::wire::ExecutionHost {
                            id: id.to_owned(),
                            cwd: cwd.to_owned(),
                        })
                    }
                    Some(_) => {
                        return Err("working-directory host must be an object or null".to_owned());
                    }
                };
                let token = optional_token(&request)?;
                self.domain.set_host(agent, host, token)?;
                json!({})
            }
            METHOD_FOLD => json!({ "state": fold_log(&request) }),
            crate::core::METHOD_VIEW => json!({
                "value": request.get("state").cloned().unwrap_or(Value::Null),
            }),
            METHOD_CONTEXT_TEXT => {
                // dsh reads `context.agent.session`; the assemble context
                // carries it as `sessionId`, while direct callers may pass
                // the legacy string `agent`. The shared reader refuses a key
                // the context shape does not define (the sandbox twin).
                let agent = fr_wire::context::context_session(&request)?;
                let text = self
                    .domain
                    .context_text(agent.as_deref())
                    .map_err(|error| format!("context-text failure: {error}"))?;
                // The registry's context resolve reads the provider reply
                // as the bare text (the dsh context text fn returns a
                // string; the first real assemble caught the wrap).
                Value::String(text)
            }
            other => {
                return Err(format!(
                    "fr-working-directory provides no service method {other}"
                ));
            }
        };
        serde_json::to_vec(&reply).map_err(|error| format!("reply encode failed: {error}"))
    }
}

/// The deployment fallback directory (the dsh
/// `config.defaultDirectory ?? process.cwd()` pair): the row's
/// `default-directory` wins when present (the caller already validated
/// it absolute), else the launch directory.
///
/// The caller settles the launch read: a present row makes the launch
/// directory irrelevant, so this function has no failure of its own.
fn default_directory_from(config: &Value, launch: std::io::Result<std::path::PathBuf>) -> String {
    if let Some(directory) = config.get("default-directory").and_then(Value::as_str) {
        return directory.to_owned();
    }
    launch.map_or_else(|_| String::new(), |dir| dir.to_string_lossy().into_owned())
}

/// Reads one required string field (the wire request contract).
fn word<'a>(request: &'a Value, field: &'a str) -> Result<&'a str, String> {
    request
        .get(field)
        .and_then(Value::as_str)
        .ok_or_else(|| format!("working-directory payload requires {field}"))
}

/// Reads the optional caller cancellation token. A present non-integer
/// token is refused instead of silently falling back to the
/// uncancellable `None` arm.
fn optional_token(request: &Value) -> Result<Option<u64>, String> {
    match request.get("token") {
        None | Some(Value::Null) => Ok(None),
        Some(Value::Number(number)) => number.as_u64().map(Some).ok_or_else(|| {
            "working-directory payload token must be an unsigned integer".to_owned()
        }),
        Some(_) => Err("working-directory payload token must be an unsigned integer".to_owned()),
    }
}

/// Projects the cold log onto the committed directory (the dsh
/// `workingDirectory` fold the relay calls; the request is the
/// persistence read shape).
fn fold_log(request: &Value) -> Value {
    let seed = request.get("seed").filter(|value| !value.is_null());
    let from_seq = request.get("fromSeq").and_then(Value::as_i64);
    let events = request
        .get("events")
        .cloned()
        .unwrap_or(Value::Array(Vec::new()));
    let log = ColdLog {
        header: request.get("header").cloned().unwrap_or(Value::Null),
        inherited_event_count: request
            .get("inheritedEventCount")
            .and_then(Value::as_u64)
            .unwrap_or_default(),
        total: events
            .as_array()
            .and_then(|items| u64::try_from(items.len()).ok()),
        events,
    };
    match fold_from(seed, from_seq, &log) {
        ProjectionState::At(cwd) => Value::String(cwd),
        ProjectionState::Null => Value::Null,
    }
}

pub(crate) unsafe extern "C" fn plugin_name(out: *mut u8, cap: usize, len: *mut usize) -> i32 {
    // SAFETY: the host guarantees a cap-sized out-buffer and a writable
    // len slot (export-table contract).
    if unsafe { write_out(PLUGIN_NAME.as_bytes(), out, cap, len) } {
        STATUS_OK
    } else {
        STATUS_CAPACITY
    }
}

pub(crate) unsafe extern "C" fn descriptor(out: *mut u8, cap: usize, len: *mut usize) -> i32 {
    // SAFETY: same host buffer contract as plugin_name.
    if unsafe { write_out(DESCRIPTOR, out, cap, len) } {
        STATUS_OK
    } else {
        STATUS_CAPACITY
    }
}

pub(crate) unsafe extern "C" fn setup(
    host: *const HostExports,
    config: *const u8,
    config_len: usize,
) -> *mut std::os::raw::c_void {
    let config_value = if host.is_null() {
        Value::Null
    } else {
        let config_bytes: &[u8] = if config.is_null() {
            b"null"
        } else {
            // SAFETY: the activation contract keeps `config` readable
            // for this call; absent config arrives as null.
            unsafe { fr_host_link::read_host_slice(config, config_len) }
        };
        let Ok(parsed_config) = serde_json::from_slice::<serde_json::Value>(config_bytes) else {
            return std::ptr::null_mut();
        };
        if fr_schema::validate_plugin_config("fr-working-directory", &parsed_config).is_err() {
            return std::ptr::null_mut();
        }
        // The dsh constructor's absolute check (index.ts:78): a relative
        // deployment fallback is a configuration error, not a hint.
        if let Some(directory) = parsed_config
            .get("default-directory")
            .and_then(Value::as_str)
            && !std::path::Path::new(directory).is_absolute()
        {
            eprintln!("fr: working-directory: default-directory must be absolute: {directory}");
            return std::ptr::null_mut();
        }
        parsed_config
    };
    if host.is_null() {
        return std::ptr::null_mut();
    }
    // SAFETY: the host exports pointer is valid for the duration of
    // setup; the vtable is copied by value (v3 contract).
    let host = unsafe { *host };
    let outbound = Outbound::new(host);
    // The activation-time registrations, each fail-closed (a duplicate
    // or refusal declines the activation — the fr-tools-builtin
    // judgment).
    // The D31 grants (the registered endpoints are required on the
    // consumers' own vtables: the prompt registry calls the context
    // textProvider, the projection relay calls the fold; neither
    // consumer may declare an inject on this plugin without closing a
    // declaration cycle). Both targets are committed here: this plugin
    // injects them.
    for target in ["system-prompt", "session-projections"] {
        if let Err(error) = outbound.grant(target, SERVICE_NAME) {
            eprintln!("fr: working-directory: {error}");
            return std::ptr::null_mut();
        }
    }
    if let Err(error) = declare_change_event(&outbound) {
        eprintln!("fr: working-directory: {error}");
        return std::ptr::null_mut();
    }
    if let Err(error) = register_projection(&outbound) {
        eprintln!("fr: working-directory: {error}");
        return std::ptr::null_mut();
    }
    let context_required = config_value
        .get("required")
        .and_then(Value::as_bool)
        .unwrap_or(true);
    if let Err(error) = register_context(&outbound, context_required) {
        eprintln!("fr: working-directory: {error}");
        return std::ptr::null_mut();
    }
    // The dsh `config.defaultDirectory ?? process.cwd()` pair: the row
    // wins when present (already validated absolute), else the launch
    // directory.
    let launch = std::env::current_dir();
    if config_value.get("default-directory").is_none() && launch.is_err() {
        if let Err(error) = launch {
            eprintln!("fr: working-directory: launch directory: {error}");
        }
        return std::ptr::null_mut();
    }
    let default_dir = default_directory_from(&config_value, launch);
    let domain = WorkingDirectories::new(
        Arc::new(WireSessionLog::new(outbound)),
        Arc::new(crate::core::LocalDirectoryLeg),
        Arc::new(WireAgentInject::new(outbound)),
        default_dir,
    )
    .with_abort_probe(Arc::new(WireAbortProbe::new(outbound)))
    .with_access(Arc::new(crate::outbound::WireAccess::new(outbound)));
    Box::into_raw(Box::new(ShellState::new(domain))).cast::<std::ffi::c_void>()
}

pub(crate) unsafe extern "C" fn call(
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
    // The host contract delivers `in_data` valid for `in_len` readable
    // bytes; an empty payload arrives as null/0.
    let payload: &[u8] = if in_len == 0 || in_data.is_null() {
        &[]
    } else {
        // SAFETY: `in_len` is nonzero and `in_data` non-null here, valid
        // for `in_len` readable bytes per the host contract.
        unsafe { fr_host_link::read_host_slice(in_data, in_len) }
    };
    // SAFETY: the handle was produced by `setup` and is valid until the
    // matching `teardown`; the host serializes calls per the
    // export-table contract.
    let state = unsafe { &*(handle.cast::<ShellState>()) };
    let reply = match state.serve(method, payload) {
        Ok(reply) => reply,
        Err(text) => {
            let body = serde_json::json!({ "error": text }).to_string();
            // SAFETY: host buffer contract.
            let _ = unsafe { write_out(body.as_bytes(), out, cap, out_len) };
            return STATUS_FAILED;
        }
    };
    // SAFETY: host buffer contract.
    if unsafe { write_out(&reply, out, cap, out_len) } {
        STATUS_OK
    } else {
        STATUS_CAPACITY
    }
}

pub(crate) unsafe extern "C" fn on_event(
    handle: *mut std::os::raw::c_void,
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
        // SAFETY: `in_len` is nonzero and `in_data` non-null here, valid
        // for `in_len` readable bytes per the host contract.
        unsafe { fr_host_link::read_host_slice(in_data, in_len) }
    };
    // SAFETY: the handle was produced by `setup` and is valid until the
    // matching `teardown`; the host serializes events against calls.
    let state = unsafe { &*(handle.cast::<ShellState>()) };
    let outcome = match event {
        EV_SESSION_DISPOSED => handle_session_disposed(state, payload),
        other => Err(format!("unknown working-directory event {other}")),
    };
    let (status, body) = match outcome {
        Ok(()) => (STATUS_OK, b"{}".to_vec()),
        Err(message) => (
            STATUS_FAILED,
            serde_json::json!({ "error": message })
                .to_string()
                .into_bytes(),
        ),
    };
    // SAFETY: host buffer contract.
    if unsafe { write_out(&body, out, cap, out_len) } {
        status
    } else {
        STATUS_CAPACITY
    }
}

/// Handles one `session/disposed` crossing: the session's entry (gate
/// and fold watermark) leaves with it, so a long-lived process does not
/// accumulate one entry per session ever seen.
fn handle_session_disposed(state: &ShellState, payload: &[u8]) -> Result<(), String> {
    let session = serde_json::from_slice::<Value>(payload)
        .map_err(|error| format!("session/disposed payload is invalid: {error}"))?
        .get("sessionId")
        .and_then(Value::as_str)
        .ok_or_else(|| "session/disposed payload requires sessionId".to_owned())?
        .to_owned();
    state.domain.forget_session(&session);
    Ok(())
}

pub(crate) const unsafe extern "C" fn on_next(
    _handle: *mut std::os::raw::c_void,
    _event: u32,
    _chain_status: i32,
    _data: *const u8,
    _len: usize,
    _out: *mut u8,
    _cap: usize,
    _out_len: *mut usize,
) -> i32 {
    // The declared listener runs to completion inside `on_event`; the
    // host never routes a chain continuation here (the fr-system-prompt
    // listener shape).
    STATUS_FAILED
}

pub(crate) unsafe extern "C" fn teardown(handle: *mut std::os::raw::c_void) {
    if handle.is_null() {
        return;
    }
    // SAFETY: the handle was produced by `setup` and torn down exactly
    // once. No plugin-owned threads exist to join.
    drop(unsafe { Box::from_raw(handle.cast::<ShellState>()) });
}

#[cfg(test)]
mod tests {
    use crate::core::WorkingDirectories;
    use crate::core::test_support::{FakeInject, FakeLog, Scratch, StdLeg};
    use crate::outbound::{
        Outbound, context_registration_bytes, context_registration_spec,
        declared_event_types_bytes, projection_registration_bytes, projection_registration_spec,
    };
    use crate::wire::{
        METHOD_CONTEXT_TEXT, METHOD_DESCRIBE, METHOD_ENSURE, METHOD_FOLD, METHOD_GET, METHOD_SET,
    };
    use dougong_abi::HostExports;
    use serde_json::{Value, json};

    /// Decodes the descriptor literal.
    fn descriptor_value() -> Value {
        serde_json::from_slice(super::DESCRIPTOR).expect("descriptor JSON")
    }

    /// The shell over the std-fs test seams rooted at a scratch.
    fn state() -> (super::ShellState, Scratch) {
        let scratch = Scratch::new("shell");
        let domain = WorkingDirectories::new(
            std::sync::Arc::new(FakeLog::default()),
            std::sync::Arc::new(StdLeg),
            std::sync::Arc::new(FakeInject::default()),
            scratch.path("launch"),
        );
        (super::ShellState::new(domain), scratch)
    }

    /// The pinned registration payloads agree with the registration
    /// bytes (the byte builders wrap the specs).
    #[test]
    fn registration_bytes_round_trip_the_specs() {
        let projection: Value =
            serde_json::from_slice(&projection_registration_bytes()).expect("projection bytes");
        assert_eq!(projection, projection_registration_spec());
        let context: Value =
            serde_json::from_slice(&context_registration_bytes(true)).expect("context bytes");
        assert_eq!(context, context_registration_spec(true));
        let types: Value =
            serde_json::from_slice(&declared_event_types_bytes()).expect("declare bytes");
        assert_eq!(
            types["types"],
            json!(["workspace-root/change", "working-directory/change"])
        );
    }

    /// The spec-bound face pin: the descriptor declares the plugin and
    /// service faces, the registration payloads point the fold and
    /// context endpoints at the plugin's own service, and the change
    /// vocabulary is declared (the builtin-tools contract's
    /// working-directory service-face clause).
    #[test]
    fn working_directory_service_pins_the_descriptor_and_registrations() {
        let descriptor = descriptor_value();
        assert_eq!(descriptor["name"], json!("fr-working-directory"));
        assert_eq!(descriptor["provide"], json!(["working-directory"]));
        assert_eq!(
            descriptor["inject"],
            json!([
                "session-persistence",
                "session-projections",
                "system-prompt",
                "tools"
            ])
        );
        assert_eq!(descriptor["listen"], json!({ "session/disposed": 1 }));
        assert_eq!(super::EV_SESSION_DISPOSED, 1);

        let projection = projection_registration_spec();
        assert_eq!(projection["key"], json!("workingDirectory"));
        assert_eq!(projection["stateVersion"], json!(1));
        assert_eq!(
            projection["fold"],
            json!({ "service": "working-directory", "method": 900 })
        );

        let context = context_registration_spec(true);
        assert_eq!(context["name"], json!("working-directory:current"));
        assert_eq!(context["order"], json!(100.0));
        assert_eq!(context["interpolate"], json!(false));
        assert_eq!(context["required"], json!(true));
        assert_eq!(
            context["text"]["textProvider"],
            json!({ "service": "working-directory", "method": 906 })
        );
    }

    /// The describe face echoes the small-provider metadata triple.
    #[test]
    fn describe_reports_the_plugin_metadata() {
        let (state, _scratch) = state();
        let reply: Value =
            serde_json::from_slice(&state.serve(METHOD_DESCRIBE, b"{}").expect("describe"))
                .expect("describe JSON");
        assert_eq!(reply["name"], json!("fr-working-directory"));
        assert_eq!(reply["service"], json!("working-directory"));
    }

    /// GET reads the committed directory (the default before any
    /// change).
    #[test]
    fn serve_get_reports_the_default_directory() {
        let (state, scratch) = state();
        let reply: Value = serde_json::from_slice(
            &state
                .serve(
                    METHOD_GET,
                    serde_json::to_vec(&json!({ "agent": "s1" }))
                        .unwrap()
                        .as_slice(),
                )
                .expect("get"),
        )
        .expect("get JSON");
        assert_eq!(reply["cwd"], json!(scratch.path("launch")));
    }

    /// A present non-integer token is refused instead of disabling the
    /// cancellation probe.
    #[test]
    fn optional_token_refuses_present_non_integer_values() {
        assert_eq!(super::optional_token(&json!({})).expect("absent"), None);
        assert_eq!(
            super::optional_token(&json!({ "token": null })).expect("null"),
            None
        );
        assert_eq!(
            super::optional_token(&json!({ "token": 7 })).expect("integer"),
            Some(7)
        );
        for bad in [
            json!({ "token": "7" }),
            json!({ "token": -1 }),
            json!({ "token": 7.5 }),
            json!({ "token": 7.0 }),
        ] {
            let error = super::optional_token(&bad).expect_err("malformed token refused");
            assert!(error.contains("unsigned integer"), "{error}");
        }
    }

    /// SET commits the change and refuses the empty path with the dsh
    /// text (the error channel carries the message verbatim).
    #[test]
    fn serve_set_round_trips_and_refuses_with_the_dsh_text() {
        let (state, scratch) = state();
        let _ = scratch.make("target");
        let reply: Value = serde_json::from_slice(
            &state
                .serve(
                    METHOD_SET,
                    serde_json::to_vec(&json!({ "agent": "s1", "path": scratch.path("target") }))
                        .unwrap()
                        .as_slice(),
                )
                .expect("set"),
        )
        .expect("set JSON");
        assert_eq!(reply["cwd"], json!(scratch.path("target")));
        let error = state
            .serve(
                METHOD_SET,
                serde_json::to_vec(&json!({ "agent": "s1", "path": "" }))
                    .unwrap()
                    .as_slice(),
            )
            .unwrap_err();
        assert_eq!(error, "working-directory: cd must not be empty");
    }

    /// ENSURE passes the existing directory through.
    #[test]
    fn serve_ensure_passes_through_the_existing_directory() {
        let (state, scratch) = state();
        let _ = scratch.make("launch");
        let reply: Value = serde_json::from_slice(
            &state
                .serve(
                    METHOD_ENSURE,
                    serde_json::to_vec(&json!({ "agent": "s1" }))
                        .unwrap()
                        .as_slice(),
                )
                .expect("ensure"),
        )
        .expect("ensure JSON");
        assert_eq!(reply["cwd"], json!(scratch.path("launch")));
    }

    /// FOLD projects the relay's cold-log request onto the committed
    /// directory (string) or the empty state (null).
    #[test]
    fn serve_fold_projects_the_cold_log() {
        let (state, _scratch) = state();
        let request = json!({
            "header": { "cwd": "/repo" },
            "inheritedEventCount": 0,
            "events": [
                { "type": "workspace-root/change", "data": { "cwd": "/next" } }
            ],
        });
        let reply: Value = serde_json::from_slice(
            &state
                .serve(
                    METHOD_FOLD,
                    serde_json::to_vec(&request).unwrap().as_slice(),
                )
                .expect("fold"),
        )
        .expect("fold JSON");
        assert_eq!(reply["state"], json!("/next"));
        let bare = json!({ "header": {}, "inheritedEventCount": 0, "events": [] });
        let reply: Value = serde_json::from_slice(
            &state
                .serve(METHOD_FOLD, serde_json::to_vec(&bare).unwrap().as_slice())
                .expect("bare fold"),
        )
        .expect("bare fold JSON");
        assert_eq!(reply["state"], Value::Null);
    }

    /// The context-text selector replies the bare string (the
    /// registry reads it as the text; the wrap caught the first real
    /// assemble).
    #[test]
    fn serve_context_text_returns_the_bare_string() {
        let (state, scratch) = state();
        let _ = scratch.make("launch");
        let reply: Value = serde_json::from_slice(
            &state
                .serve(
                    METHOD_CONTEXT_TEXT,
                    serde_json::to_vec(&json!({ "agent": "s1" }))
                        .unwrap()
                        .as_slice(),
                )
                .expect("context"),
        )
        .expect("context JSON");
        assert!(reply.is_string());
        assert_eq!(
            reply,
            json!(format!(
                "Current working directory: {}.",
                json!(scratch.path("launch"))
            ))
        );
        let empty: Value = serde_json::from_slice(
            &state
                .serve(METHOD_CONTEXT_TEXT, b"{}")
                .expect("empty context"),
        )
        .expect("empty context JSON");
        assert_eq!(empty, json!(""));
        // The canonical carrier resolves the same text; an undefined key
        // refuses instead of reading agentless (the `fr_wire::context`
        // shared reader).
        let canonical: Value = serde_json::from_slice(
            &state
                .serve(
                    METHOD_CONTEXT_TEXT,
                    serde_json::to_vec(&json!({ "sessionId": "s1" }))
                        .unwrap()
                        .as_slice(),
                )
                .expect("canonical context"),
        )
        .expect("canonical context JSON");
        assert_eq!(canonical, reply);
        let error = state
            .serve(
                METHOD_CONTEXT_TEXT,
                serde_json::to_vec(&json!({ "environment": "s1" }))
                    .unwrap()
                    .as_slice(),
            )
            .expect_err("an unknown carrier refuses");
        assert!(error.contains("unknown key \"environment\""), "{error}");
    }

    /// An unknown method refuses (the describe triple is the only
    /// unnamed face).
    #[test]
    fn serve_unknown_method_refuses() {
        let (state, _scratch) = state();
        let error = state.serve(4242, b"{}").unwrap_err();
        assert!(error.contains("4242"), "names the method: {error}");
    }

    /// The outbound refusal detail carries the `{"error"}` message
    /// body verbatim, through the host's prefixed require line too
    /// (the fr-approval carrier spelling).
    #[test]
    fn outbound_message_extracts_the_error_body() {
        assert_eq!(
            fr_wire::outbound::error_message(
                "{\"error\":\"working-directory: cd must not be empty\"}"
            ),
            "working-directory: cd must not be empty"
        );
        assert_eq!(
            fr_wire::outbound::error_message(
                "require working-directory.2 failed with host status 2: {\"error\":\"working-directory: cd must not be empty\"}"
            ),
            "working-directory: cd must not be empty"
        );
        assert_eq!(
            fr_wire::outbound::error_message("plain transport text"),
            "plain transport text"
        );
    }

    /// The host-side vtable doubles: every arm fails loudly (the serve
    /// tests never touch the outbound faces; only the shapes bind).
    #[cfg(test)]
    unsafe extern "C" fn failing_require(
        _host: *mut std::ffi::c_void,
        _service: *const u8,
        _service_len: usize,
        _method: u32,
        _payload: *const u8,
        _payload_len: usize,
        _out: *mut u8,
        _cap: usize,
        _out_len: *mut usize,
    ) -> i32 {
        dougong_abi::STATUS_FAILED
    }

    #[cfg(test)]
    unsafe extern "C" fn failing_emit(
        _host: *mut std::ffi::c_void,
        _event: *const u8,
        _event_len: usize,
        _payload: *const u8,
        _payload_len: usize,
    ) -> i32 {
        dougong_abi::STATUS_FAILED
    }

    #[cfg(test)]
    unsafe extern "C" fn failing_grant(
        _host: *mut std::ffi::c_void,
        _target: *const u8,
        _target_len: usize,
        _granted: *const u8,
        _granted_len: usize,
    ) -> i32 {
        dougong_abi::STATUS_FAILED
    }

    #[cfg(test)]
    unsafe extern "C" fn failing_dispatch(
        _host: *mut std::ffi::c_void,
        _event: *const u8,
        _event_len: usize,
        _mode: u32,
        _payload: *const u8,
        _payload_len: usize,
        _out: *mut u8,
        _cap: usize,
        _out_len: *mut usize,
    ) -> i32 {
        dougong_abi::STATUS_FAILED
    }

    /// The copied vtable shape stays constructible for the outbound
    /// wrapper (the fr-approval fake-host discipline; only the far
    /// side is scripted).
    #[test]
    fn outbound_wraps_the_copied_vtable() {
        let host = HostExports {
            host_handle: std::ptr::null_mut(),
            require: failing_require,
            emit: failing_emit,
            grant: failing_grant,
            dispatch: failing_dispatch,
            realm_spawn: fr_wire::vtable::realm_stubs::spawn,
            realm_retire: fr_wire::vtable::realm_stubs::retire,
            realm_require: fr_wire::vtable::realm_stubs::require,
            ..fr_wire::vtable::inert_host_exports()
        };
        let _outbound = Outbound::new(host);
    }

    /// The `session/disposed` crossing forgets the session's entry: the
    /// next read re-folds from the start, which is what a resumed
    /// session under a fresh log needs, and the table stops growing with
    /// every session the process has ever served (session.md items 5/7).
    #[test]
    fn session_disposed_forgets_the_entry() {
        let (state, _scratch) = state();
        // One get creates the entry and folds the (empty) log.
        let _: Value = serde_json::from_slice(
            &state
                .serve(
                    METHOD_GET,
                    serde_json::to_vec(&json!({ "agent": "s1" }))
                        .unwrap()
                        .as_slice(),
                )
                .expect("get"),
        )
        .expect("get JSON");
        assert!(state.domain.session_count() >= 1);
        let payload = br#"{"sessionId":"s1"}"#;
        let handle = Box::into_raw(Box::new(state));
        let mut out = vec![0_u8; 64];
        let mut out_len = 0_usize;
        // SAFETY: `handle` is the live shell state this test owns, and the
        // buffers follow the export-table contract.
        let status = unsafe {
            super::on_event(
                handle.cast::<std::os::raw::c_void>(),
                super::EV_SESSION_DISPOSED,
                0,
                payload.as_ptr(),
                payload.len(),
                0,
                out.as_mut_ptr(),
                out.len(),
                &raw mut out_len,
            )
        };
        assert_eq!(status, dougong_abi::STATUS_OK);
        // SAFETY: the handle came from `Box::into_raw` above and this is
        // its single reclaim.
        let state = unsafe { *Box::from_raw(handle) };
        assert_eq!(state.domain.session_count(), 0);
    }

    /// A disposed crossing without a session id refuses rather than
    /// silently forgetting nothing.
    #[test]
    fn session_disposed_requires_the_session_id() {
        let (state, _scratch) = state();
        let error = super::handle_session_disposed(&state, b"{}").unwrap_err();
        assert!(
            error.contains("sessionId"),
            "names the missing key: {error}"
        );
    }

    /// The row's `default-directory` wins over the launch directory; an
    /// omitted key falls back to it (the dsh
    /// `config.defaultDirectory ?? process.cwd()` pair). The old code
    /// validated the key and then ignored it, so a patched
    /// `default-directory` never took effect (session.md item 11).
    #[test]
    fn default_directory_reads_the_row_then_the_launch_directory() {
        let launch = || Ok(std::path::PathBuf::from("/launch/dir"));
        assert_eq!(
            super::default_directory_from(&json!({ "default-directory": "/deploy/dir" }), launch()),
            "/deploy/dir",
            "the row wins over the launch directory"
        );
        assert_eq!(
            super::default_directory_from(&json!({}), launch()),
            "/launch/dir",
            "an omitted key falls back to the launch directory"
        );
    }
}
