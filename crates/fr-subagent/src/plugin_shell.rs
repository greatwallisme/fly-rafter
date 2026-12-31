// Rust guideline compliant 2026-11-06
//! The dylib plugin shell: the descriptor, the activation-time
//! registrations, the service dispatch, and the settlement watcher's
//! event entries.
//!
//! The descriptor provides `subagents`, injects the consumed
//! faces, and listens for the two loop events the settlement watcher
//! joins (`agent/status` flips and `agent/error` boundaries). The
//! activation declines fail-closed when any registration refuses (the
//! fr-llm-retry judgment): a half-wired subagent owner must not exist.
//!
//! This module is the crate's only `dougong-abi` consumer.

use std::sync::{Arc, Mutex};

use dougong_abi::{HostExports, STATUS_CAPACITY, STATUS_FAILED, STATUS_OK, write_out};
use serde_json::{Value, json};

use crate::manager::{Config, ConfiguredDepth, Manager, Seams};
use crate::outbound::{Outbound, WireSeams, register_all};
use crate::projection_endpoint::{
    fold_agent_preset_projection, fold_catalog, fold_projection, view_agent_preset, view_catalog,
    view_identity, view_timing,
};
use crate::runtime::Runtime;
use crate::wire;

mod archive_events;
mod config;
mod events;
mod external;
pub(crate) mod providers;
mod tools_face;
use config::{RowConfig, mount_configuration_error};
use providers::{register_builtin_providers, report_diagnostic, require_json};
use tools_face::{tool_error, tool_render};

/// The descriptor the loader consumes.
const DESCRIPTOR: &[u8] = concat!(
    "{\"name\":\"fr-subagent\",\"version\":\"",
    env!("CARGO_PKG_VERSION"),
    "\",\"provide\":[\"subagents\"],\"inject\":[",
    "\"session-persistence\",\"agent\",\"working-directory\",",
    "\"system-prompt\",\"tools\",\"session-projections\",\"session-folds\",\"llm\"],\"listen\":{",
    "\"agent/status\":1,\"agent/error\":2,\"tools/result\":3,",
    "\"subagents/external-settled\":4,\"agent/pre-step\":5,",
    "\"workspace/session-activity\":6,\"workspace/session-stop\":7}}"
)
.as_bytes();

/// Local listen-table id: one `agent/status` flip (the settlement
/// watcher's idle entry).
const EVENT_STATUS_ID: u32 = 1;
/// Local listen-table id: one `agent/error` boundary failure.
const EVENT_ERROR_ID: u32 = 2;
/// Local listen-table id: one `tools/result` authoritative result (the
/// scoped structured-output two-phase commit's observation arm).
const EVENT_TOOLS_RESULT_ID: u32 = 3;
/// Local listen-table id: one external provider run settlement.
const EVENT_EXTERNAL_SETTLED_ID: u32 = 4;

/// The provider the delegation method starts runs on: the configured
/// default for the `subagent` tool, the fixed fork provider for the
/// fork twin.
const fn provider_for(method: u32, default_provider: &str) -> &str {
    if method == wire::METHOD_SUBAGENT_TOOL_EXECUTE {
        default_provider
    } else {
        "fork"
    }
}

/// Builds the `startActivation` body one delegation tool call sends (dsh
/// `tool-subagent`'s request literal).
///
/// The depth cap is the tool's resolved policy, not the model's argument
/// (dsh reads `resolveMaxDepth(config.maxDepth)`): the row's `max-depth`
/// and the host default are the only carriers, and an absent cap
/// (`provider-managed`) omits the key so the provider owns enforcement.
/// Without this the cap reached only the depth-context text and every
/// delegation ran past `resolveChildDepth`'s hard stop.
/// The shell state: the runtime service face over the continuation
/// manager plus the copied outbound seam for the lifecycle emits.
pub struct ShellState {
    runtime: Runtime,
    default_provider: String,
    /// The row's configured delegation-depth policy.
    tool_depth: ConfiguredDepth,
    /// The activation's outbound seam copy (the external provider
    /// registration's start/stop calls).
    outbound: Outbound,
    /// The row's model-facing delegation tool name (the depth context
    /// text names it).
    default_tool_name: String,
    /// The row's concurrency limit (the guidance text reports it).
    max_active: u64,
    /// Whether this instance registers `list_subagent_models`.
    model_discovery: bool,
    /// The delegation tool names the guidance section interpolates
    /// (the configured tool name plus the fixed fork twin).
    delegation_tool_names: Vec<String>,
    /// The default independent child preset (`agent-preset`).
    agent_preset: Option<String>,
    /// The preset-id allowlist exposed as `agent_preset`
    /// (`allowed-agent-presets`).
    allowed_agent_presets: Option<Vec<String>>,
    /// Whether the delegation tool exposes route fields (`model-selection`).
    model_selection: bool,
    /// The configured child `agentOptions` defaults (`agent-options`).
    agent_options: crate::manager::ChildRoute,
    /// The subagent family's activity computed for the in-flight
    /// `workspace/session-activity` waterfall continuation.
    archive_pending: Mutex<Option<Vec<Value>>>,
}

impl std::fmt::Debug for ShellState {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ShellState").finish_non_exhaustive()
    }
}

impl ShellState {
    /// Serves one `subagents` method invocation.
    ///
    /// # Errors
    ///
    /// The payload decode refusal, an unknown method, or the coded
    /// domain refusal (the host surfaces it as the `STATUS_FAILED`
    /// `{"error": <text>}` detail).
    ///
    /// # Panics
    ///
    /// Panics when a scoped structured runtime's lock is poisoned; the
    /// runtime is scoped to one child and never holds the lock across a
    /// blocking call, so poisoning indicates a prior panic escaping a
    /// guard body.
    pub fn serve(&self, method: u32, payload: &[u8]) -> Result<Vec<u8>, String> {
        let request: Value = if payload.is_empty() {
            json!({})
        } else {
            serde_json::from_slice(payload)
                .map_err(|error| format!("subagents payload must be JSON: {error}"))?
        };
        let reply = self.dispatch(method, &request)?;
        serde_json::to_vec(&reply).map_err(|error| format!("reply encode failed: {error}"))
    }

    /// Routes one decoded request to its method arm.
    #[expect(
        clippy::too_many_lines,
        reason = "the service method table mirrors the dsh seam one arm per method"
    )]
    fn dispatch(&self, method: u32, request: &Value) -> Result<Value, String> {
        match method {
            wire::METHOD_DESCRIBE => Ok(json!({
                "name": wire::PLUGIN_NAME,
                "service": wire::SERVICE_NAME,
                "abiVersion": dougong_abi::ABI_VERSION,
            })),
            wire::METHOD_START => self
                .runtime
                .start(request)
                .map_err(|error| error_text(&error)),
            wire::METHOD_INTERRUPT => self
                .runtime
                .interrupt(request)
                .map_err(|error| error_text(&error)),
            wire::METHOD_SEND => self
                .runtime
                .send(request)
                .map_err(|error| error_text(&error)),
            wire::METHOD_WAIT_FOR_CHILDREN => Ok(self.runtime.wait_for_children(request)),
            wire::METHOD_LIST_CHILDREN => self
                .runtime
                .list_children(request)
                .map_err(|error| error_text(&error)),
            wire::METHOD_LIST_DESCENDANTS => self
                .runtime
                .list_descendants(request)
                .map_err(|error| error_text(&error)),
            wire::METHOD_ROOT_OF => self
                .runtime
                .root_of(request)
                .map_err(|error| error_text(&error)),
            wire::METHOD_REGISTER_EXTERNAL => self.register_external(request),
            wire::METHOD_DRAIN_DESCENDANTS => self.drain_descendants(request),
            wire::METHOD_PROVIDER_EXISTS => self
                .runtime
                .provider_exists(request)
                .map_err(|error| error_text(&error)),
            wire::METHOD_ACTIVATION_RESULT => self
                .runtime
                .activation_result(request)
                .map_err(|error| error_text(&error)),
            wire::METHOD_ACTIVATION_DISPOSE => self
                .runtime
                .activation_dispose(request)
                .map_err(|error| error_text(&error)),
            wire::METHOD_SELECT_MODEL => self
                .runtime
                .select_model(request)
                .map_err(|error| error_text(&error)),
            wire::METHOD_SELECT_MODEL_BY_USER => self
                .runtime
                .select_model_by_user(request)
                .map_err(|error| error_text(&error)),
            wire::METHOD_SUBAGENT_TOOL_EXECUTE
            | wire::METHOD_SUBAGENT_FORK_TOOL_EXECUTE
            | wire::METHOD_SEND_MESSAGE_TOOL_EXECUTE
            | wire::METHOD_INTERRUPT_TOOL_EXECUTE => self.tool_execute(method, request),
            wire::METHOD_LIST_AGENTS_TOOL_EXECUTE => {
                // The tools pipeline's execute frame is `{call:
                // WireExecution}` — the same shape `tool_execute` unwraps.
                // The reply carries the pipeline's `WireBodyReply` value
                // arm around the capacity + agents object.
                let call = request
                    .get("call")
                    .ok_or_else(|| "subagent tool execute frame requires call".to_owned())?;
                let caller = call
                    .get("agent")
                    .and_then(Value::as_str)
                    .ok_or_else(|| "subagent tool requires a calling agent".to_owned())?;
                match self
                    .runtime
                    .list_agents_execute(&json!({ "agent": caller }))
                {
                    Ok(value) => Ok(json!({ "value": value })),
                    Err(error) => Ok(tool_error(&error)),
                }
            }
            wire::METHOD_LIST_SUBAGENT_MODELS_TOOL_EXECUTE => {
                if !self.model_discovery {
                    return Ok(tool_error(&crate::domain::SubagentError::new(
                        "MODEL_SELECTION_DISABLED",
                        "list_subagent_models requires the model-discovery setting",
                    )));
                }
                let call = request
                    .get("call")
                    .ok_or_else(|| "subagent tool execute frame requires call".to_owned())?;
                let caller = call
                    .get("agent")
                    .and_then(Value::as_str)
                    .ok_or_else(|| "subagent tool requires a calling agent".to_owned())?;
                let arguments = call.get("arguments").cloned().unwrap_or_else(|| json!({}));
                let routes = match self.runtime.settings().allowed_routes() {
                    Ok(routes) => routes,
                    Err(error) => return Ok(tool_error(&error)),
                };
                let parent = self.runtime.manager.model_selection_of(caller);
                let outbound = self.outbound;
                match crate::tools::list_subagent_models(
                    &|service, method, body| require_json(outbound, service, method, body),
                    &arguments,
                    routes.as_deref(),
                    parent.as_ref(),
                ) {
                    Ok(text) => Ok(json!({ "value": text })),
                    Err(error) => Ok(tool_error(&error)),
                }
            }
            wire::METHOD_SUBAGENT_TOOL_RENDER
            | wire::METHOD_SUBAGENT_FORK_TOOL_RENDER
            | wire::METHOD_SEND_MESSAGE_TOOL_RENDER
            | wire::METHOD_INTERRUPT_TOOL_RENDER
            | wire::METHOD_LIST_AGENTS_TOOL_RENDER
            | wire::METHOD_WAIT_AGENT_TOOL_RENDER => Ok(tool_render(method, request)),
            wire::METHOD_FOLD_CATALOG => Ok(fold_catalog(request)),
            wire::METHOD_VIEW_CATALOG => Ok(view_catalog(request)),
            wire::METHOD_VIEW_TIMING => Ok(view_timing(request)),
            wire::METHOD_VIEW_IDENTITY => Ok(view_identity(request)),
            wire::METHOD_VIEW_AGENT_PRESET => Ok(view_agent_preset(request)),
            wire::METHOD_FOLD_TIMING => {
                Ok(fold_projection(request, crate::projection::fold_timing))
            }
            wire::METHOD_FOLD_IDENTITY => {
                Ok(fold_projection(request, crate::projection::fold_identity))
            }
            wire::METHOD_FOLD_AGENT_PRESET => Ok(fold_agent_preset_projection(request)),
            wire::METHOD_CONTEXT_DEPTH_TEXT => self.depth_context_text(request),
            wire::METHOD_CONTEXT_DELEGATION_TEXT => self.delegation_context_text(request),
            wire::METHOD_CONTEXT_IDENTITY_TEXT => self.identity_context_text(request),
            wire::METHOD_SECTION_STRUCTURED_TEXT => self.structured_section_text(request),
            wire::METHOD_SECTION_DELEGATION_TEXT => self.delegation_section_text(request),
            wire::METHOD_STRUCTURED_OUTPUT_TOOL_EXECUTE => {
                self.structured_output_tool_execute(request)
            }
            wire::METHOD_STRUCTURED_OUTPUT_TOOL_RENDER => {
                Ok(json!(crate::structured::render_recorded()))
            }
            other => Err(format!("fr-subagent provides no service method {other}")),
        }
    }

    /// The `tool:subagent:depth` context provider arm: the calling
    /// session's persisted depth against the resolved cap.
    ///
    /// # Errors
    ///
    /// The assemble-context shape refusal from the shared session reader.
    fn depth_context_text(&self, request: &Value) -> Result<Value, String> {
        // The assemble context carries the session id as top-level
        // `sessionId`; the shared reader rejects unknown keys instead of
        // silently degrading to an agentless assembly.
        let session_id = fr_wire::context::context_session(request)?;
        let depth = match session_id
            .as_deref()
            .map(|id| self.runtime.manager.header_depth(id))
        {
            // The persisted header is authoritative: its depth is what the
            // manager's cap admission compares against.
            Some(Ok(depth)) => depth,
            // A refused header read is not "depth zero": reporting zero at
            // a hard cap would tell the model it still has headroom and
            // earn an unexplained runtime refusal later. Suppress the text
            // and leave the failure visible on the diagnostic sink.
            Some(Err(error)) => {
                report_diagnostic(&format!("depth context read failed: {error}"));
                return Ok(Value::String(String::new()));
            }
            // No agent/session id at all is the dsh `context.agent ===
            // undefined` arm: quiet. Reporting depth zero here would let a
            // zero cap announce "current 0, maximum 0" to an unrelated
            // context.
            None => return Ok(Value::String(String::new())),
        };
        let max_depth = self.runtime.resolve_max_depth();
        Ok(Value::String(crate::tools::depth_context_text(
            &self.default_tool_name,
            depth,
            max_depth,
        )))
    }

    /// The `subagent:delegation` context provider arm: the verbatim
    /// delegation statement for resident delegated children only.
    ///
    /// # Errors
    ///
    /// The assemble-context shape refusal from the shared session reader.
    fn delegation_context_text(&self, request: &Value) -> Result<Value, String> {
        let session_id = fr_wire::context::context_session(request)?;
        let delegated = session_id
            .as_deref()
            .is_some_and(|id| self.runtime.manager.is_delegated_child(id));
        Ok(Value::String(if delegated {
            crate::domain::SUBAGENT_DELEGATION_CONTEXT.to_owned()
        } else {
            String::new()
        }))
    }

    /// The structured section provider arm: the verbatim instruction
    /// while the session owns a scoped structured runtime.
    ///
    /// # Errors
    ///
    /// The assemble-context shape refusal from the shared session reader.
    fn structured_section_text(&self, request: &Value) -> Result<Value, String> {
        let session_id = fr_wire::context::context_session(request)?;
        let structured = session_id
            .as_deref()
            .and_then(|id| self.runtime.manager.structured_runtime(id));
        Ok(Value::String(match structured {
            Some(_) => crate::structured::STRUCTURED_OUTPUT_INSTRUCTION.to_owned(),
            None => String::new(),
        }))
    }

    /// The scoped `structured_output` tool body (dsh
    /// `attachStructuredRuntime`'s capture arm): validates the model
    /// arguments, stages them for the authoritative `tools/result`
    /// commit, and concludes the child's turn.
    ///
    /// # Errors
    ///
    /// The malformed execute frame or the turn-conclusion transport
    /// refusal.
    ///
    /// # Panics
    ///
    /// Panics when the scoped runtime's lock is poisoned; see
    /// [`ShellState::serve`].
    fn structured_output_tool_execute(&self, request: &Value) -> Result<Value, String> {
        let call = request
            .get("call")
            .ok_or_else(|| "structured_output tool execute frame requires call".to_owned())?;
        let agent = call
            .get("agent")
            .and_then(Value::as_str)
            .ok_or_else(|| "structured_output tool requires a calling agent".to_owned())?;
        let token = call
            .get("token")
            .and_then(Value::as_u64)
            .ok_or_else(|| "structured_output tool requires an execution token".to_owned())?;
        let runtime = self
            .runtime
            .manager
            .structured_runtime(agent)
            .ok_or_else(|| "structured_output is not active for this session".to_owned())?;
        let args = call.get("arguments").cloned().unwrap_or(Value::Null);
        {
            let mut structured = runtime
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            if let Some(denial) = structured.guard() {
                return Ok(json!({
                    "error": {
                        "name": "Error",
                        "message": denial,
                    },
                }));
            }
            let violations = structured.validate(&args);
            if !violations.is_empty() {
                return Ok(json!({
                    "error": {
                        "code": "INVALID_ARGS",
                        "name": "ToolArgsError",
                        "message": format!("invalid arguments: {}", violations.join("; ")),
                    },
                }));
            }
            structured.stage(&token.to_string(), args);
        }
        if let Err(error) = require_json(
            self.outbound,
            fr_wire::services::tools::SERVICE_NAME,
            wire::METHOD_TOOLS_DEFER_CONTEXTS,
            &json!({ "token": token, "contexts": [], "concludesTurn": true }),
        ) {
            runtime
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .discard(&token.to_string());
            return Err(format!("structured_output conclude failed: {error}"));
        }
        Ok(json!({ "value": { "recorded": true } }))
    }
}

/// The coded refusal's message text (the dynamic-channel carrier).
fn error_text(error: &crate::domain::SubagentError) -> String {
    format!("{}: {}", error.code, error.message)
}

pub(crate) unsafe extern "C" fn plugin_name(out: *mut u8, cap: usize, len: *mut usize) -> i32 {
    // SAFETY: the host guarantees a cap-sized out-buffer and a writable
    // len slot (export-table contract).
    if unsafe { write_out(wire::PLUGIN_NAME.as_bytes(), out, cap, len) } {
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
    if host.is_null() {
        return std::ptr::null_mut();
    }
    let config_bytes: &[u8] = if config.is_null() {
        b"null"
    } else {
        // SAFETY: the activation contract keeps `config` readable for
        // this call; absent config arrives as null (the fr-ptc judgment).
        unsafe { fr_host_link::read_host_slice(config, config_len) }
    };
    let Ok(config_value) = serde_json::from_slice::<serde_json::Value>(config_bytes) else {
        return std::ptr::null_mut();
    };
    if fr_schema::validate_plugin_config("fr-subagent", &config_value).is_err() {
        return std::ptr::null_mut();
    }
    let Ok(row) = RowConfig::parse(config_bytes) else {
        // A row without a known provider declines activation fail-closed.
        return std::ptr::null_mut();
    };
    // SAFETY: the host exports pointer is valid for the duration of
    // setup; the vtable is copied by value (v3 contract).
    let host = unsafe { *host };
    let outbound = Outbound::new(host);
    let seams: Arc<dyn Seams> = Arc::new(WireSeams::new(outbound));
    let manager = Arc::new(Manager::new(
        Arc::clone(&seams),
        Config {
            max_depth: 1,
            max_active: row.max_active,
        },
    ));
    if let Err(error) = register_builtin_providers(&manager) {
        report_diagnostic(&error);
        return std::ptr::null_mut();
    }
    let (inherits_parent_context, continuable) = manager.provider_description_facts(&row.provider);
    if let Some(error) = mount_configuration_error(&manager, &row) {
        report_diagnostic(&error);
        return std::ptr::null_mut();
    }
    let settings = crate::model_selection::ModelSelectionSettings::load();
    let model_discovery = row.model_discovery;
    let delegation_spec = crate::tools::DelegationSpec {
        name: &row.tool_name,
        fork: false,
        inherits_parent_context,
        continuable,
        model_selection: row.model_selection,
        model_discovery,
        preset_choices: row.allowed_agent_presets.as_deref(),
        preset_default: row.agent_preset.as_deref(),
    };
    if let Err(error) = register_all(&outbound, &manager, &delegation_spec, row.interrupt) {
        report_diagnostic(&error);
        return std::ptr::null_mut();
    }
    let mut delegation_tool_names = vec![row.tool_name.clone()];
    if row.tool_name != "subagent_fork" {
        delegation_tool_names.push("subagent_fork".to_owned());
    }
    // The runtime owns the manager by value; the shell reaches the
    // manager's watch-face methods through the runtime.
    let Ok(manager) = Arc::try_unwrap(manager) else {
        report_diagnostic("manager Arc held during setup");
        return std::ptr::null_mut();
    };
    let runtime = Runtime::new(
        manager,
        row.tool_depth,
        row.model_selection,
        model_discovery,
        settings,
    );
    Box::into_raw(Box::new(ShellState {
        runtime,
        default_provider: row.provider,
        tool_depth: row.tool_depth,
        outbound,
        default_tool_name: row.tool_name,
        max_active: row.max_active,
        model_discovery,
        delegation_tool_names,
        agent_preset: row.agent_preset,
        allowed_agent_presets: row.allowed_agent_presets,
        model_selection: row.model_selection,
        agent_options: row.agent_options,
        archive_pending: Mutex::new(None),
    }))
    .cast::<std::ffi::c_void>()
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
    next_available: u32,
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
        // SAFETY: same host contract as `call`.
        unsafe { fr_host_link::read_host_slice(in_data, in_len) }
    };
    // SAFETY: same handle contract as `call`.
    let state = unsafe { &*(handle.cast::<ShellState>()) };
    if event == archive_events::EVENT_ARCHIVE_ACTIVITY_ID {
        // SAFETY: host buffer contract for `out`/`cap`/`out_len`.
        return unsafe {
            archive_events::on_activity_event(state, payload, next_available, out, cap, out_len)
        };
    }
    if event == archive_events::EVENT_ARCHIVE_STOP_ID {
        // SAFETY: host buffer contract for `out`/`cap`/`out_len`.
        return unsafe { archive_events::on_stop_event(state, payload, out, cap, out_len) };
    }
    if event == archive_events::EVENT_PRE_STEP_ID {
        // SAFETY: host buffer contract for `out`/`cap`/`out_len`.
        return unsafe {
            archive_events::on_pre_step_event(state, payload, next_available, out, cap, out_len)
        };
    }
    match event {
        EVENT_STATUS_ID => state.on_status(payload),
        EVENT_ERROR_ID => state.on_error(payload),
        EVENT_TOOLS_RESULT_ID => state.on_tools_result(payload),
        EVENT_EXTERNAL_SETTLED_ID => state.on_external_settled(payload),
        _ => {}
    }
    let body = b"{}";
    // SAFETY: host buffer contract.
    if unsafe { write_out(body, out, cap, out_len) } {
        STATUS_OK
    } else {
        STATUS_CAPACITY
    }
}

pub(crate) unsafe extern "C" fn on_next(
    handle: *mut std::os::raw::c_void,
    event: u32,
    chain_status: i32,
    data: *const u8,
    len: usize,
    out: *mut u8,
    cap: usize,
    out_len: *mut usize,
) -> i32 {
    if handle.is_null() {
        return STATUS_FAILED;
    }
    // SAFETY: live handle per the export-table contract.
    let state = unsafe { &*(handle.cast::<ShellState>()) };
    if event == archive_events::EVENT_PRE_STEP_ID {
        // SAFETY: host buffer contract for `out`/`cap`/`out_len`.
        return unsafe {
            archive_events::on_pre_step_next(chain_status, data, len, out, cap, out_len)
        };
    }
    if event == archive_events::EVENT_ARCHIVE_ACTIVITY_ID {
        // SAFETY: host buffer contract for `out`/`cap`/`out_len`.
        return unsafe {
            archive_events::on_activity_next(state, chain_status, data, len, out, cap, out_len)
        };
    }
    STATUS_FAILED
}

pub(crate) unsafe extern "C" fn teardown(handle: *mut std::os::raw::c_void) {
    if handle.is_null() {
        return;
    }
    // SAFETY: the handle was produced by `setup` and is torn down
    // exactly once. No plugin-owned threads exist to join.
    drop(unsafe { Box::from_raw(handle.cast::<ShellState>()) });
}

#[cfg(test)]
mod tests;

/// The catalogue view materializes the chunked-list state into direct-child
/// rows (dsh `view: subagentCatalogEntries`).
#[cfg(test)]
mod view_tests;
