// Rust guideline compliant 2026-11-06
//! The dylib plugin shell: the descriptor, the activation-time
//! registrations, the service dispatch, and the settlement watcher's
//! event entries.
//!
//! The descriptor provides `subagents`, injects the seven consumed
//! faces, and listens for the two loop events the settlement watcher
//! joins (`agent/status` flips and `agent/error` boundaries). The
//! activation declines fail-closed when any registration refuses (the
//! fr-llm-retry judgment): a half-wired subagent owner must not exist.
//!
//! This module is the crate's only `dougong-abi` consumer.

use std::io::Write;
use std::sync::{Arc, Mutex};

use dougong_abi::{HostExports, STATUS_CAPACITY, STATUS_FAILED, STATUS_OK, write_out};
use serde_json::{Value, json};

use crate::domain::SubagentError;
use crate::manager::{
    Capabilities, Config, ConfiguredDepth, ExternalRun, Manager, Provider, ProviderKind, Seams,
    StartFn,
};
use crate::outbound::{Outbound, WireSeams, register_all};
use crate::runtime::Runtime;
use crate::wire;

/// The descriptor the loader consumes.
const DESCRIPTOR: &[u8] = concat!(
    "{\"name\":\"fr-subagent\",\"version\":\"",
    env!("CARGO_PKG_VERSION"),
    "\",\"provide\":[\"subagents\"],\"inject\":[",
    "\"session-persistence\",\"agent\",\"working-directory\",",
    "\"system-prompt\",\"tools\",\"session-projections\",\"llm\"],\"listen\":{",
    "\"agent/status\":1,\"agent/error\":2,\"tools/result\":3,",
    "\"subagents/external-settled\":4}}"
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

/// The parsed row config (the fr-subagent rail vocabulary): the
/// provider the `subagent` tool starts runs on. The single fr row
/// mounts both in-process providers; the fork twin stays fixed
/// (PRD 19.2 item 41). Any registered name is accepted (Q7A); an
/// unregistered name fails closed at delegation.
struct RowConfig {
    provider: String,
    /// The configured delegation-depth policy (`max-depth`).
    tool_depth: ConfiguredDepth,
    /// Whether the advisory `list_subagent_models` tool mounts.
    model_selection: bool,
    /// The model-facing delegation tool name (`tool-name`).
    tool_name: String,
    /// Maximum live children sharing continuable parent links
    /// (`max-active-subagents`).
    max_active: u64,
}

impl RowConfig {
    /// Parses the ABI v7 config bytes; the provider is required
    /// (fail-closed, mirroring the rail), absent or JSON `null` is a
    /// refusal.
    fn parse(bytes: &[u8]) -> Result<Self, String> {
        if bytes.is_empty() {
            return Err("fr-subagent config: provider is required".to_owned());
        }
        let value: serde_json::Value = serde_json::from_slice(bytes)
            .map_err(|error| format!("fr-subagent config: {error}"))?;
        if value.is_null() {
            return Err("fr-subagent config: provider is required".to_owned());
        }
        let provider = match value.get("provider") {
            Some(serde_json::Value::String(provider)) if !provider.is_empty() => provider.clone(),
            Some(_) => return Err("fr-subagent config: provider must be a string".to_owned()),
            None => return Err("fr-subagent config: provider is required".to_owned()),
        };
        // An explicit `null` is the schema's "key omitted" spelling (the
        // union admits it), so it takes the same arm as an absent key.
        let tool_depth = match value.get("max-depth") {
            None | Some(serde_json::Value::Null) => ConfiguredDepth::HostDefault,
            Some(serde_json::Value::String(word)) if word == "provider-managed" => {
                ConfiguredDepth::ProviderManaged
            }
            Some(value) => {
                // The same safe-integer check the wire `maxDepth` takes:
                // a bare `as_u64` would accept values past
                // `MAX_SAFE_INTEGER` that the rail's integer bound
                // refuses, so a patch could install a cap no delegation
                // can express.
                let depth =
                    crate::depth::assert_max_depth(Some(value)).map_err(|_wire_refusal| {
                        // The row spells the same refusal in its own key
                        // vocabulary (the wire text names `maxDepth`).
                        "fr-subagent config: max-depth must be a non-negative integer or \
                         \"provider-managed\""
                            .to_owned()
                    })?;
                depth.map_or(ConfiguredDepth::HostDefault, ConfiguredDepth::Numeric)
            }
        };
        let model_selection = match value.get("model-selection") {
            None => false,
            Some(serde_json::Value::Bool(enabled)) => *enabled,
            Some(_) => {
                return Err("fr-subagent config: model-selection must be a boolean".to_owned());
            }
        };
        let tool_name = match value.get("tool-name") {
            None | Some(serde_json::Value::Null) => "subagent".to_owned(),
            Some(serde_json::Value::String(name)) if !name.is_empty() => name.clone(),
            Some(_) => {
                return Err("fr-subagent config: tool-name must be a non-empty string".to_owned());
            }
        };
        let max_active = match value.get("max-active-subagents") {
            None | Some(serde_json::Value::Null) => 8,
            Some(number) => number
                .as_u64()
                .filter(|active| *active >= 1)
                .ok_or_else(|| {
                    "fr-subagent config: max-active-subagents must be a positive integer".to_owned()
                })?,
        };
        Ok(Self {
            provider,
            tool_depth,
            model_selection,
            tool_name,
            max_active,
        })
    }
}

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
fn delegation_start_body(
    provider: &str,
    caller: &str,
    args: &Value,
    prompt: &str,
    description: &str,
    max_depth: Option<u64>,
) -> Value {
    let mut request = json!({
        "parentId": caller,
        "prompt": [{ "type": "text", "text": prompt }],
        "cwd": args.get("cwd").and_then(Value::as_str),
    });
    if let Some(max_depth) = max_depth {
        request["maxDepth"] = json!(max_depth);
    }
    json!({
        "provider": provider,
        "label": description,
        "request": request,
    })
}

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
            wire::METHOD_SUBAGENT_TOOL_EXECUTE
            | wire::METHOD_SUBAGENT_FORK_TOOL_EXECUTE
            | wire::METHOD_SEND_MESSAGE_TOOL_EXECUTE
            | wire::METHOD_INTERRUPT_TOOL_EXECUTE => self.tool_execute(method, request),
            wire::METHOD_LIST_AGENTS_TOOL_EXECUTE => {
                // The tools pipeline's execute frame is `{call:
                // WireExecution}` — the same shape `tool_execute` unwraps;
                // the listing body reads the top-level `{agent, args}`
                // face (bug.md: passing the raw frame made the tool fail
                // closed on every call). The reply carries the pipeline's
                // `WireBodyReply` value arm around the entry array: a bare
                // `{"text": …}` matches neither arm and every call fails
                // at reply decode.
                let call = request
                    .get("call")
                    .ok_or_else(|| "subagent tool execute frame requires call".to_owned())?;
                let caller = call
                    .get("agent")
                    .and_then(Value::as_str)
                    .ok_or_else(|| "subagent tool requires a calling agent".to_owned())?;
                let entries = self
                    .runtime
                    .list_agents_execute(&json!({
                        "agent": caller,
                        "args": call.get("arguments").cloned().unwrap_or(Value::Null),
                    }))
                    .map_err(|error| error_text(&error))?;
                Ok(json!({ "value": entries }))
            }
            wire::METHOD_LIST_SUBAGENT_MODELS_TOOL_EXECUTE => {
                if !self.runtime.model_selection_enabled() {
                    return Ok(json!({
                        "error": "list_subagent_models requires the model-selection setting",
                    }));
                }
                let arguments = request
                    .get("call")
                    .and_then(|call| call.get("arguments"))
                    .cloned()
                    .unwrap_or_else(|| json!({}));
                let outbound = self.outbound;
                match crate::tools::list_subagent_models(
                    &|service, method, body| require_json(outbound, service, method, body),
                    &arguments,
                ) {
                    Ok(text) => Ok(json!({ "value": text })),
                    Err(error) => Ok(json!({ "error": error })),
                }
            }
            wire::METHOD_SUBAGENT_TOOL_RENDER
            | wire::METHOD_SUBAGENT_FORK_TOOL_RENDER
            | wire::METHOD_SEND_MESSAGE_TOOL_RENDER
            | wire::METHOD_INTERRUPT_TOOL_RENDER
            | wire::METHOD_LIST_AGENTS_TOOL_RENDER => Ok(tool_render(method, request)),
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
            wire::METHOD_SECTION_STRUCTURED_TEXT => self.structured_section_text(request),
            wire::METHOD_SECTION_DELEGATION_TEXT => Ok(Value::String(
                crate::tools::delegation_section_text().to_owned(),
            )),
            wire::METHOD_STRUCTURED_OUTPUT_TOOL_EXECUTE => {
                self.structured_output_tool_execute(request)
            }
            wire::METHOD_STRUCTURED_OUTPUT_TOOL_RENDER => {
                Ok(json!(crate::structured::render_recorded()))
            }
            other => Err(format!("fr-subagent provides no service method {other}")),
        }
    }

    /// The three tool execute arms: the two delegation tools, the
    /// adjacent-messaging tool, and the interrupt tool.
    ///
    /// # Errors
    ///
    /// The missing-field refusal or the coded domain refusal.
    fn tool_execute(&self, method: u32, request: &Value) -> Result<Value, String> {
        // The tools pipeline's execute frame is `{call: WireExecution}` —
        // the caller is `call.agent` and the parsed arguments are
        // `call.arguments`.
        let call = request
            .get("call")
            .ok_or_else(|| "subagent tool execute frame requires call".to_owned())?;
        let caller = call
            .get("agent")
            .and_then(Value::as_str)
            .ok_or_else(|| "subagent tool requires a calling agent".to_owned())?;
        match method {
            wire::METHOD_SUBAGENT_TOOL_EXECUTE | wire::METHOD_SUBAGENT_FORK_TOOL_EXECUTE => {
                let provider = provider_for(method, &self.default_provider);
                let args = call.get("arguments").cloned().unwrap_or(Value::Null);
                let prompt = args
                    .get("prompt")
                    .and_then(Value::as_str)
                    .ok_or_else(|| "subagent payload requires prompt".to_owned())?;
                let description = args
                    .get("description")
                    .and_then(Value::as_str)
                    .ok_or_else(|| "subagent payload requires description".to_owned())?;
                let body = delegation_start_body(
                    provider,
                    caller,
                    &args,
                    prompt,
                    description,
                    self.runtime.resolve_max_depth(),
                );
                let reply = self
                    .runtime
                    .start(&body)
                    .map_err(|error| error_text(&error))?;
                let child_id = reply
                    .get("childId")
                    .and_then(Value::as_str)
                    .unwrap_or_default();
                // The canonical tool value matches the declared output
                // schema (the activation contract).
                Ok(json!({ "value": { "kind": "activation", "subagentId": child_id } }))
            }
            wire::METHOD_SEND_MESSAGE_TOOL_EXECUTE => {
                let args = call.get("arguments").cloned().unwrap_or(Value::Null);
                let target = args
                    .get("agent_id")
                    .and_then(Value::as_str)
                    .ok_or_else(|| "send_message payload requires agent_id".to_owned())?;
                let message = args
                    .get("message")
                    .and_then(Value::as_str)
                    .ok_or_else(|| "send_message payload requires message".to_owned())?;
                let reply = self
                    .runtime
                    .send(&json!({
                        "sender": caller,
                        "targetId": target,
                        "content": [{ "type": "text", "text": message }],
                    }))
                    .map_err(|error| error_text(&error))?;
                Ok(json!({ "value": reply }))
            }
            _ => {
                let args = call.get("arguments").cloned().unwrap_or(Value::Null);
                let target = args
                    .get("agent_id")
                    .and_then(Value::as_str)
                    .ok_or_else(|| "interrupt_agent payload requires agent_id".to_owned())?;
                let reply = self
                    .runtime
                    .interrupt(&json!({
                        "targetSessionId": target,
                        "authority": { "kind": "ancestor", "agent": caller },
                    }))
                    .map_err(|error| error_text(&error))?;
                Ok(json!({ "value": reply }))
            }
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

    /// The settlement watcher's event entries (the listen map's two
    /// ids): a status flip to idle settles a resident child; an error
    /// boundary marks the failure the result fold reads.
    pub fn on_status(&self, payload: &[u8]) {
        let Ok(payload) = serde_json::from_slice::<Value>(payload) else {
            return;
        };
        let Some(session_id) = payload
            .get("sessionId")
            .and_then(Value::as_str)
            .map(str::to_owned)
        else {
            return;
        };
        if payload.get("status").and_then(Value::as_str) == Some("idle") {
            self.runtime.manager.settle_child(&session_id);
        }
    }

    /// The error-boundary entry: marks the live failure (dsh
    /// `observeLocalFailure`).
    pub fn on_error(&self, payload: &[u8]) {
        let Ok(payload) = serde_json::from_slice::<Value>(payload) else {
            return;
        };
        let Some(session_id) = payload
            .get("sessionId")
            .and_then(Value::as_str)
            .map(str::to_owned)
        else {
            return;
        };
        self.runtime.manager.observe_error(&session_id);
    }

    /// Registers one out-of-process provider (the M3 ACP bridge): the
    /// provider plugin's own face offers `start` and `stop`, and its
    /// settle event carries the result back.
    fn register_external(&self, request: &Value) -> Result<Value, String> {
        let name = request
            .get("name")
            .and_then(Value::as_str)
            .ok_or_else(|| "register-external payload requires name".to_owned())?;
        let service = request
            .get("service")
            .and_then(Value::as_str)
            .ok_or_else(|| "register-external payload requires service".to_owned())?;
        let capabilities = request
            .get("capabilities")
            .ok_or_else(|| "register-external payload requires capabilities".to_owned())?;
        let capabilities = Capabilities {
            agent_options: capabilities
                .get("agentOptions")
                .and_then(Value::as_bool)
                .unwrap_or(false),
            agent_preset: capabilities
                .get("agentPreset")
                .and_then(Value::as_bool)
                .unwrap_or(false),
            output_schema: capabilities
                .get("outputSchema")
                .and_then(Value::as_bool)
                .unwrap_or(false),
            depth_limit: capabilities
                .get("depthLimit")
                .and_then(Value::as_bool)
                .unwrap_or(false),
        };
        let inherits = request
            .get("inheritsParentContext")
            .and_then(Value::as_bool)
            .unwrap_or(false);
        let outbound = self.outbound;
        let start_service = service.to_owned();
        let start: StartFn = Arc::new(move |payload: Value| {
            let reply = require_json(
                outbound,
                &start_service,
                fr_wire::services::subagent_external::METHOD_START,
                &payload,
            )
            .map_err(|error| SubagentError::new("PROVIDER_START_FAILED", error))?;
            let run_id = reply
                .get("runId")
                .and_then(Value::as_str)
                .ok_or_else(|| {
                    SubagentError::new("PROVIDER_PROTOCOL", "external provider reply lacks runId")
                })?
                .to_owned();
            let stop_outbound = outbound;
            let stop_service = start_service.clone();
            let stop_run_id = run_id.clone();
            let stop = Arc::new(move |cause: &Value| {
                let _ = require_json(
                    stop_outbound,
                    &stop_service,
                    fr_wire::services::subagent_external::METHOD_STOP,
                    &json!({ "runId": stop_run_id, "cause": cause }),
                );
            });
            Ok(ExternalRun {
                run_id,
                result: Arc::new(Mutex::new(None)),
                stop,
            })
        });
        // The mount-time depth gate (dsh `assertSubagentProviderConfiguration`):
        // the tool-bound provider must enforce a numeric cap unless the row
        // declares `max-depth: provider-managed`.
        if name == self.default_provider {
            crate::tools::assert_provider_configuration(
                name,
                capabilities,
                self.tool_depth,
                self.runtime.manager.config().max_depth,
                false,
            )?;
        }
        self.runtime
            .manager
            .register_provider(Provider::external(
                name.to_owned(),
                capabilities,
                inherits,
                start,
            ))
            .map_err(|error| error_text(&error))?;
        Ok(json!({}))
    }

    /// Disposes every descendant of the given roots child-first (the M3
    /// ACP close drain).
    fn drain_descendants(&self, request: &Value) -> Result<Value, String> {
        let roots: Vec<String> = request
            .get("sessionIds")
            .and_then(Value::as_array)
            .map(|ids| {
                ids.iter()
                    .filter_map(Value::as_str)
                    .map(str::to_owned)
                    .collect()
            })
            .unwrap_or_default();
        self.runtime
            .manager
            .drain_descendants(&roots)
            .map_err(|error| error_text(&error))?;
        Ok(json!({}))
    }

    /// Applies one external provider settlement event (the M3 ACP
    /// bridge): decodes the result and settles the matching activation.
    fn on_external_settled(&self, payload: &[u8]) {
        let Ok(value) = serde_json::from_slice::<Value>(payload) else {
            return;
        };
        let Some(run_id) = value.get("runId").and_then(Value::as_str) else {
            return;
        };
        let Some(result) = value.get("result") else {
            return;
        };
        let Some(stop_reason) = result
            .get("stopReason")
            .and_then(Value::as_str)
            .map(crate::domain::StopReason::from_wire)
        else {
            return;
        };
        let settled = crate::domain::SubagentResult {
            output: result
                .get("output")
                .and_then(Value::as_array)
                .cloned()
                .unwrap_or_default(),
            structured: result.get("structured").cloned(),
            stop_reason,
            diagnostic: result
                .get("diagnostic")
                .and_then(Value::as_str)
                .map(str::to_owned),
        };
        let _settled = self.runtime.manager.external_settled(run_id, settled);
    }

    /// The authoritative-result entry: observes the scoped
    /// structured-output runtime's staged capture (dsh
    /// `attachStructuredRuntime`'s `tools/result` listener arm; the
    /// payload is the fr-tools mirror `{call, result}`).
    pub fn on_tools_result(&self, payload: &[u8]) {
        let Ok(payload) = serde_json::from_slice::<Value>(payload) else {
            return;
        };
        let Some(call) = payload.get("call") else {
            return;
        };
        let (Some(agent_id), Some(tool_name), Some(execution)) = (
            call.get("agent").and_then(Value::as_str),
            call.get("name").and_then(Value::as_str),
            call.get("token").and_then(Value::as_u64),
        ) else {
            return;
        };
        let parent_execution = call
            .get("parent")
            .and_then(Value::as_u64)
            .map(|token| token.to_string());
        let is_error = payload
            .get("result")
            .and_then(|result| result.get("kind"))
            .and_then(Value::as_str)
            == Some("failure");
        self.runtime.manager.observe_tool_result(
            agent_id,
            tool_name,
            &execution.to_string(),
            parent_execution.as_deref(),
            is_error,
        );
    }
}

/// The coded refusal's message text (the dynamic-channel carrier).
fn error_text(error: &crate::domain::SubagentError) -> String {
    format!("{}: {}", error.code, error.message)
}

/// The four tool render arms (dsh `render` callbacks): the activation
/// pair reads `value.subagentId`; the messaging pair reads
/// `args.agent_id`; the listing arm stringifies the rendered rows.
fn tool_render(method: u32, request: &Value) -> Value {
    match method {
        wire::METHOD_SUBAGENT_TOOL_RENDER | wire::METHOD_SUBAGENT_FORK_TOOL_RENDER => {
            let value = request.get("value").cloned().unwrap_or_else(|| json!({}));
            let subagent_id = value
                .get("subagentId")
                .and_then(Value::as_str)
                .unwrap_or_default();
            json!(crate::tools::render_activation(subagent_id))
        }
        wire::METHOD_SEND_MESSAGE_TOOL_RENDER => {
            let args = request.get("args").cloned().unwrap_or_else(|| json!({}));
            let agent_id = args
                .get("agent_id")
                .and_then(Value::as_str)
                .unwrap_or_default();
            json!(crate::tools::render_delivered(agent_id))
        }
        wire::METHOD_INTERRUPT_TOOL_RENDER => {
            let args = request.get("args").cloned().unwrap_or_else(|| json!({}));
            let agent_id = args
                .get("agent_id")
                .and_then(Value::as_str)
                .unwrap_or_default();
            json!(crate::tools::render_interrupt(agent_id))
        }
        wire::METHOD_LIST_AGENTS_TOOL_RENDER => {
            // The render arm consumes the execute arm's entry array (dsh
            // `render(args, entries)`); the scope rides the request args.
            let args = request.get("args").cloned().unwrap_or_else(|| json!({}));
            let scope = crate::control::Scope::resolve(&args);
            let entries = request
                .get("value")
                .and_then(Value::as_array)
                .cloned()
                .unwrap_or_default();
            json!([{
                "type": "text",
                "text": crate::control::render_entries(&entries, scope),
            }])
        }
        _ => {
            let value = request.get("value").cloned().unwrap_or_else(|| json!([]));
            let text = value
                .as_str()
                .map_or_else(|| value.to_string(), str::to_owned);
            json!([{ "type": "text", "text": text }])
        }
    }
}

/// Folds the catalog projection state (the relay's read face).
fn fold_catalog(request: &Value) -> Value {
    let inherited = request
        .get("inheritedEventCount")
        .and_then(Value::as_u64)
        .unwrap_or_default();
    let seed = request
        .get("seed")
        .filter(|value| !value.is_null())
        .cloned();
    let from_seq = request.get("fromSeq").and_then(Value::as_i64);
    let mut state: Option<Value> =
        seed.or_else(|| Some(json!({ "inheritedEventCount": inherited })));
    if let Some(events) = request.get("events").and_then(Value::as_array) {
        for event in events {
            if from_seq.is_some_and(|from| {
                event
                    .get("seq")
                    .and_then(Value::as_i64)
                    .is_some_and(|seq| seq <= from)
            }) {
                continue;
            }
            state = Some(crate::catalog::fold(state, event, inherited));
        }
    }
    json!({ "state": state.unwrap_or(Value::Null) })
}

/// Folds one pure projection over the relay's cold-log request.
/// The shape one view request carries (`{state}`).
///
/// # Errors
///
/// Returns the shape refusal text when the payload carries no state.
fn view_state(request: &Value) -> Result<Value, String> {
    request
        .get("state")
        .cloned()
        .ok_or_else(|| "projection view requires a state".to_owned())
}

/// The `subagentCatalog` wire view: the chunked-list state materialized to
/// its direct-child rows (dsh `view: subagentCatalogEntries`).
///
/// A request without a state declines the row (no `value` key) instead of
/// answering an empty list: an empty answer would tell the browser the
/// session has no children, which is a claim this view cannot make.
fn view_catalog(request: &Value) -> Value {
    let Ok(state) = view_state(request) else {
        return json!({});
    };
    // A corrupt row makes the catalogue unreadable (dsh rejects it while
    // folding): decline the whole row rather than publish a shorter child list.
    let Ok(entries) = crate::catalog::entries(Some(&state)) else {
        return json!({});
    };
    let rows: Vec<Value> = entries
        .into_iter()
        .map(|entry| {
            let mut row = serde_json::Map::new();
            row.insert("id".to_owned(), json!(entry.id));
            row.insert("createdAt".to_owned(), json!(entry.created_at));
            row.insert("mode".to_owned(), json!(entry.mode));
            if let Some(label) = entry.label {
                row.insert("label".to_owned(), json!(label));
            }
            Value::Object(row)
        })
        .collect();
    json!({ "value": rows })
}

/// The `subagentTiming` wire view: the three published fields, with the
/// host-only `pendingTurnStart`/`descriptorSeen` keys left behind.
///
/// A request without a state declines the row (no `value` key): the dsh
/// schema requires `settledMs`, so an absent state has no valid wire value.
fn view_timing(request: &Value) -> Value {
    let Ok(state) = view_state(request) else {
        return json!({});
    };
    // `settledMs` is REQUIRED by the dsh wire schema: a state without it has
    // no valid wire value, so the row is declined instead of published with a
    // fabricated `0` (which would render a real-looking duration).
    let Some(settled_ms) = state.get("settledMs").cloned() else {
        return json!({});
    };
    let mut view = serde_json::Map::new();
    view.insert("settledMs".to_owned(), settled_ms);
    if let Some(active) = state.get("active").filter(|value| !value.is_null()) {
        view.insert("active".to_owned(), active.clone());
    }
    if let Some(completed) = state
        .get("lastTurnCompleted")
        .filter(|value| !value.is_null())
    {
        view.insert("lastTurnCompleted".to_owned(), completed.clone());
    }
    json!({ "value": Value::Object(view) })
}

/// The `subagent` identity wire view (dsh `view: state => state.identity
/// ?? null`).
///
/// dsh wraps the identity in an `IdentityState` (`{identity?: ...}`), while
/// this crate's registered fold answers the identity BARE (`{mode, label,
/// seq}` or JSON `null`, see [`crate::projection::fold_identity`]). The view
/// therefore serves the state itself: the wire value is the identity object,
/// or `null` when no valid descriptor has been folded.
fn view_identity(request: &Value) -> Value {
    json!({ "value": desired_identity(&view_state(request)) })
}

/// The identity a `subagent` state carries: the bare fold output, or the
/// dsh-shaped `state.identity` when a state of that shape arrives.
fn desired_identity(state: &Result<Value, String>) -> Value {
    state.as_ref().map_or(Value::Null, |state| {
        state
            .get("identity")
            .cloned()
            .unwrap_or_else(|| state.clone())
    })
}

/// The `agentPreset` wire view (dsh `view: state => state`).
fn view_agent_preset(request: &Value) -> Value {
    json!({ "value": view_state(request).unwrap_or(Value::Null) })
}

fn fold_projection(request: &Value, fold: fn(Option<Value>, &Value) -> Value) -> Value {
    let from_seq = request.get("fromSeq").and_then(Value::as_i64);
    let mut state: Option<Value> = request
        .get("seed")
        .or_else(|| request.get("state"))
        .filter(|value| !value.is_null())
        .cloned();
    if let Some(events) = request.get("events").and_then(Value::as_array) {
        for event in events {
            if from_seq.is_some_and(|from| {
                event
                    .get("seq")
                    .and_then(Value::as_i64)
                    .is_some_and(|seq| seq <= from)
            }) {
                continue;
            }
            state = Some(fold(state, event));
        }
    }
    json!({ "state": state.unwrap_or(Value::Null) })
}

/// The `agentPreset` fold with its header init (the dsh
/// `init: header => header.agentPreset ?? null`).
///
/// A create- or fork-carried preset lives on the session header, not in
/// a synthetic `agent-preset/selected` record, so a bare fold over the
/// event list alone answers `null` for exactly those sessions and the
/// driver mount (which reads this projection) would skip their preset.
/// The header seeds the state when no seed/cell exists; the fold's
/// last-wins semantics then let a later selection record advance it
/// (the dsh `apply` arm), and a seed from an existing cell still wins
/// over the header so incremental passes never rewind.
fn fold_agent_preset_projection(request: &Value) -> Value {
    let from_seq = request.get("fromSeq").and_then(Value::as_i64);
    let mut state: Option<Value> = request
        .get("seed")
        .or_else(|| request.get("state"))
        .filter(|value| !value.is_null())
        .cloned()
        .or_else(|| {
            request
                .get("header")
                .and_then(|header| header.get("agentPreset"))
                .filter(|value| !value.is_null())
                .cloned()
        });
    if let Some(events) = request.get("events").and_then(Value::as_array) {
        for event in events {
            if from_seq.is_some_and(|from| {
                event
                    .get("seq")
                    .and_then(Value::as_i64)
                    .is_some_and(|seq| seq <= from)
            }) {
                continue;
            }
            state = Some(crate::projection::fold_agent_preset(state, event));
        }
    }
    json!({ "state": state.unwrap_or(Value::Null) })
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
    if let Err(error) = register_all(&outbound, &manager, row.model_selection, &row.tool_name) {
        report_diagnostic(&error);
        return std::ptr::null_mut();
    }
    if let Err(error) = register_builtin_providers(&manager) {
        report_diagnostic(&error);
        return std::ptr::null_mut();
    }
    // The runtime owns the manager by value; the shell reaches the
    // manager's watch-face methods through the runtime.
    let Ok(manager) = Arc::try_unwrap(manager) else {
        report_diagnostic("manager Arc held during setup");
        return std::ptr::null_mut();
    };
    let runtime = Runtime::new(manager, row.tool_depth, row.model_selection);
    Box::into_raw(Box::new(ShellState {
        runtime,
        default_provider: row.provider,
        tool_depth: row.tool_depth,
        outbound,
        default_tool_name: row.tool_name,
    }))
    .cast::<std::ffi::c_void>()
}

/// One provider-face round trip: encode the body, require the service,
/// and decode the JSON reply (the external provider registration's
/// start/stop carrier).
fn require_json(
    outbound: Outbound,
    service: &str,
    method: u32,
    body: &Value,
) -> Result<Value, String> {
    let bytes = serde_json::to_vec(body)
        .map_err(|error| format!("provider payload encode failed: {error}"))?;
    let reply = outbound
        .require(service, method, &bytes)
        .map_err(|(status, detail)| {
            format!("require {service}.{method} failed with host status {status}: {detail}")
        })?;
    serde_json::from_slice(&reply).map_err(|error| format!("provider reply decode failed: {error}"))
}

/// The plugin's diagnostic sink (one stderr line: activation failures
/// and refused reads the model must not silently mis-read).
fn report_diagnostic(message: &str) {
    let _ = writeln!(std::io::stderr(), "fr: subagent: {message}");
}

/// The spawn provider's detached contribution: a fresh child starts
/// with no seed (dsh `subagent-spawn-in-process`).
#[expect(
    clippy::unnecessary_wraps,
    reason = "the SeedFn contract returns Result<Option<Vec<Value>>>; a fresh \
              child has no failure mode, but the signature must match the \
              shared seed-function type"
)]
fn spawn_seed(
    _seams: &dyn Seams,
    _parent_id: &str,
    _cwd: &str,
) -> Result<Option<Vec<Value>>, crate::domain::SubagentError> {
    Ok(None)
}

/// The fork provider's detached contribution: the parent's balanced
/// completed-turn prefix (dsh `subagent-fork-in-process`).
fn fork_seed(
    seams: &dyn Seams,
    parent_id: &str,
    _cwd: &str,
) -> Result<Option<Vec<Value>>, crate::domain::SubagentError> {
    let observation = seams
        .observe(parent_id)
        .map_err(|detail| crate::domain::SubagentError::new("PARENT_UNAVAILABLE", detail))?;
    let Some(last_end) = observation
        .events
        .iter()
        .rposition(|event| event.get("type").and_then(Value::as_str) == Some("turn/end"))
    else {
        return Ok(None);
    };
    Ok(Some(observation.events[..=last_end].to_vec()))
}

/// Registers the two in-process providers (dsh base bundle's
/// `providerName` rows).
fn register_builtin_providers(manager: &Manager) -> Result<(), String> {
    let spawn_seed: crate::manager::SeedFn = Arc::new(spawn_seed);
    let fork_seed: crate::manager::SeedFn = Arc::new(fork_seed);
    let providers = [
        Provider {
            name: "spawn".to_owned(),
            capabilities: Capabilities {
                agent_options: true,
                agent_preset: true,
                output_schema: true,
                depth_limit: true,
            },
            inherits_parent_context: false,
            kind: ProviderKind::Local { seed: spawn_seed },
        },
        Provider {
            name: "fork".to_owned(),
            capabilities: Capabilities {
                agent_options: true,
                agent_preset: false,
                output_schema: true,
                depth_limit: true,
            },
            inherits_parent_context: true,
            kind: ProviderKind::Local { seed: fork_seed },
        },
    ];
    for provider in providers {
        manager
            .register_provider(provider)
            .map_err(|error| format!("{}: {}", error.code, error.message))?;
    }
    Ok(())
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
        // SAFETY: same host contract as `call`.
        unsafe { fr_host_link::read_host_slice(in_data, in_len) }
    };
    // SAFETY: same handle contract as `call`.
    let state = unsafe { &*(handle.cast::<ShellState>()) };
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
    // No waterfall listeners are declared, so the host never defers
    // into this continuation.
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
mod tests {
    use super::{RowConfig, provider_for, wire};

    #[test]
    fn row_config_requires_a_provider_name() {
        for (bytes, expected) in [
            (br#"{"provider":"spawn"}"#.as_slice(), "spawn"),
            (br#"{"provider":"fork"}"#.as_slice(), "fork"),
            (br#"{"provider":"acp"}"#.as_slice(), "acp"),
        ] {
            assert_eq!(
                RowConfig::parse(bytes).expect("the provider name").provider,
                expected
            );
        }
        for bytes in [
            b"".as_slice(),
            b"null".as_slice(),
            b"{}".as_slice(),
            br#"{"provider":""}"#.as_slice(),
            br#"{"provider":7}"#.as_slice(),
        ] {
            assert!(RowConfig::parse(bytes).is_err(), "{bytes:?}");
        }
        // The depth policy: absent reads the host default, an integer is
        // the explicit cap, and `provider-managed` leaves it to the
        // provider (Q1A).
        assert_eq!(
            RowConfig::parse(br#"{"provider":"spawn"}"#)
                .expect("the default depth")
                .tool_depth,
            crate::manager::ConfiguredDepth::HostDefault
        );
        assert_eq!(
            RowConfig::parse(br#"{"provider":"acp","max-depth":3}"#)
                .expect("the numeric depth")
                .tool_depth,
            crate::manager::ConfiguredDepth::Numeric(3)
        );
        assert_eq!(
            RowConfig::parse(br#"{"provider":"acp","max-depth":"provider-managed"}"#)
                .expect("the provider-managed depth")
                .tool_depth,
            crate::manager::ConfiguredDepth::ProviderManaged
        );
        for bytes in [
            br#"{"provider":"spawn","max-depth":"managed"}"#.as_slice(),
            br#"{"provider":"spawn","max-depth":-1}"#.as_slice(),
            br#"{"provider":"spawn","max-depth":1.5}"#.as_slice(),
        ] {
            assert!(RowConfig::parse(bytes).is_err(), "{bytes:?}");
        }
        // The advisory model-selection switch defaults off.
        assert!(
            !RowConfig::parse(br#"{"provider":"spawn"}"#)
                .expect("the default switch")
                .model_selection
        );
        assert!(
            RowConfig::parse(br#"{"provider":"spawn","model-selection":true}"#)
                .expect("the enabled switch")
                .model_selection
        );
        assert!(
            RowConfig::parse(br#"{"provider":"spawn","model-selection":"yes"}"#).is_err(),
            "a non-boolean switch refuses"
        );
        // An explicit null is the rail's "key omitted" spelling, so it
        // shares the absent-key arm instead of refusing.
        assert_eq!(
            RowConfig::parse(br#"{"provider":"spawn","max-depth":null}"#)
                .expect("an explicit null depth")
                .tool_depth,
            crate::manager::ConfiguredDepth::HostDefault
        );
    }

    /// The two keys the row reader used to ignore: the model-facing tool
    /// name and the live-child cap. The regression this pins: both were
    /// hard-coded, so a patch naming either had no effect.
    #[test]
    fn the_row_config_carries_the_tool_name_and_live_cap() {
        let row = RowConfig::parse(
            br#"{"provider":"spawn","tool-name":"other_delegate","max-active-subagents":2}"#,
        )
        .expect("row config");
        assert_eq!(row.tool_name, "other_delegate");
        assert_eq!(row.max_active, 2);
        // The registration specs follow the configured name (the tool the
        // model sees and the depth context that names it).
        let specs = crate::tools::tool_registration_specs(&row.tool_name);
        let names: Vec<&str> = specs
            .iter()
            .filter_map(|spec| spec.get("name").and_then(serde_json::Value::as_str))
            .collect();
        assert_eq!(names[0], "other_delegate");
        // Absent keys keep the defaults; a malformed value refuses.
        let default = RowConfig::parse(br#"{"provider":"spawn"}"#).expect("defaults");
        assert_eq!(default.tool_name, "subagent");
        assert_eq!(default.max_active, 8);
        for bytes in [
            br#"{"provider":"spawn","tool-name":""}"#.as_slice(),
            br#"{"provider":"spawn","tool-name":7}"#.as_slice(),
            br#"{"provider":"spawn","max-active-subagents":0}"#.as_slice(),
            br#"{"provider":"spawn","max-active-subagents":"many"}"#.as_slice(),
        ] {
            assert!(RowConfig::parse(bytes).is_err(), "{bytes:?}");
        }
    }

    #[test]
    fn default_provider_selects_the_subagent_tool() {
        assert_eq!(
            provider_for(wire::METHOD_SUBAGENT_TOOL_EXECUTE, "fork"),
            "fork"
        );
        assert_eq!(
            provider_for(wire::METHOD_SUBAGENT_TOOL_EXECUTE, "spawn"),
            "spawn"
        );
        assert_eq!(
            provider_for(wire::METHOD_SUBAGENT_FORK_TOOL_EXECUTE, "spawn"),
            "fork",
            "the fork twin keeps its fixed provider"
        );
    }

    #[test]
    fn the_delegation_start_body_carries_the_resolved_depth_cap() {
        // dsh reads `resolveMaxDepth(config.maxDepth)` into the start
        // request; a numeric policy must appear as `request.maxDepth`,
        // and `provider-managed` (None) must omit the key so the provider
        // owns enforcement. The cap previously reached only the
        // depth-context text, so a `max-depth: 0` row still delegated.
        let args = serde_json::json!({ "prompt": "p", "description": "d" });
        let body = super::delegation_start_body("spawn", "parent-1", &args, "p", "d", Some(2));
        assert_eq!(body["provider"], "spawn");
        assert_eq!(body["label"], "d");
        assert_eq!(body["request"]["parentId"], "parent-1");
        assert_eq!(body["request"]["maxDepth"], 2);

        let managed = super::delegation_start_body("acp", "parent-1", &args, "p", "d", None);
        assert!(
            managed["request"].get("maxDepth").is_none(),
            "provider-managed omits the cap: {managed}"
        );
        // The cwd argument forwards verbatim when present.
        let with_cwd = serde_json::json!({ "prompt": "p", "description": "d", "cwd": "/work" });
        let body = super::delegation_start_body("spawn", "p-1", &with_cwd, "p", "d", Some(1));
        assert_eq!(body["request"]["cwd"], "/work");
    }

    #[test]
    fn a_malformed_max_depth_refuses_at_the_start_decode() {
        // The start decode runs before any provider lookup, so the
        // shell's fake host is never reached. `Value::as_u64` answered
        // `None` for each of these, which the old decode read as "no
        // cap" — the delegation then ran unlimited (dsh throws the
        // `assertSubagentMaxDepth` TypeError instead).
        let state = test_shell();
        for value in [
            serde_json::json!(1.5),
            serde_json::json!(-1),
            serde_json::json!(9_007_199_254_740_992_u64),
        ] {
            let payload = serde_json::json!({
                "provider": "spawn",
                "label": "task",
                "request": {
                    "parentId": "parent-1",
                    "prompt": [{ "type": "text", "text": "the task" }],
                    "maxDepth": value,
                },
            });
            let error = state
                .runtime
                .start(&payload)
                .expect_err("a malformed cap refuses");
            assert_eq!(error.code, "BAD_REQUEST", "for {value}");
            assert_eq!(
                error.message, "subagent maxDepth must be a non-negative safe integer",
                "for {value}"
            );
        }
    }

    #[test]
    fn list_agents_tool_execute_unwraps_the_pipeline_frame() {
        // The tools pipeline's execute frame is `{call:{agent,arguments}}`
        // (the shape tool_execute documents); the listing arm must unwrap
        // the same frame instead of reading top-level fields (bug.md).
        // The reply is the pipeline's `WireBodyReply` value arm around the
        // declared output schema (the entry array), never a bare text
        // object: the body decode rejects any other shape.
        let state = test_shell();
        let reply = state
            .serve(
                wire::METHOD_LIST_AGENTS_TOOL_EXECUTE,
                br#"{"call":{"agent":"parent-1","arguments":{}}}"#,
            )
            .expect("the listing answers over the real pipeline frame");
        let parsed: serde_json::Value = serde_json::from_slice(&reply).expect("the reply is JSON");
        assert_eq!(parsed["value"], serde_json::json!([]));
        assert!(
            parsed.get("text").is_none(),
            "the body value is the entry array, not a rendered text object"
        );

        // The descendants scope rides the same frame.
        let reply = state
            .serve(
                wire::METHOD_LIST_AGENTS_TOOL_EXECUTE,
                br#"{"call":{"agent":"parent-1","arguments":{"scope":"descendants"}}}"#,
            )
            .expect("the descendants scope answers");
        let parsed: serde_json::Value = serde_json::from_slice(&reply).expect("the reply is JSON");
        assert_eq!(parsed["value"], serde_json::json!([]));

        // A frame without the call wrapper refuses with the same shape
        // the other tool arms use.
        let error = state
            .serve(wire::METHOD_LIST_AGENTS_TOOL_EXECUTE, br#"{"agent":"x"}"#)
            .expect_err("a frame without call refuses");
        assert!(
            error.contains("requires call"),
            "the refusal names the missing frame: {error}"
        );
    }

    /// A refused session read must not be read as "depth zero": with a
    /// zero cap that reading prints "current 0, maximum 0", telling a model
    /// that cannot delegate that it is exactly at its limit for no reason.
    /// An answered read at the same cap still speaks, so the silence is
    /// tied to the refusal rather than to the cap.
    #[test]
    fn the_depth_context_distinguishes_a_refused_read_from_depth_zero() {
        let at = |shell: &super::ShellState, context: serde_json::Value| {
            let request = serde_json::to_vec(&context).expect("the request encodes");
            let reply = shell
                .serve(wire::METHOD_CONTEXT_DEPTH_TEXT, &request)
                .expect("the context provider answers");
            serde_json::from_slice::<serde_json::Value>(&reply).expect("the reply is JSON")
        };
        let observation = br#"{"source":"live","inheritedEventCount":0,"events":[]}"#;
        // Each fixture installs its answer in the shared vtable slot, so
        // build and query one before the next is constructed.
        let refused = shell_over_observation_with_statuses(
            observation,
            dougong_abi::STATUS_FAILED,
            crate::manager::ConfiguredDepth::Numeric(0),
        );
        assert_eq!(
            at(&refused, serde_json::json!({ "sessionId": "child-1" })),
            serde_json::json!(""),
            "a refused read must not announce 'maximum 0'"
        );
        drop(refused);
        let answered = shell_over_observation_with_statuses(
            observation,
            dougong_abi::STATUS_OK,
            crate::manager::ConfiguredDepth::Numeric(0),
        );
        assert_eq!(
            at(&answered, serde_json::json!({ "sessionId": "child-1" })),
            serde_json::json!(
                "Delegation depth for `subagent`: current 0, maximum 0, remaining levels 0. \
                 Do not call `subagent` at this depth; carry out the work directly."
            ),
            "an answered read at the zero cap still speaks"
        );
        // An absent session id is the quiet dsh arm (no diagnostic, no text).
        assert_eq!(
            at(&answered, serde_json::json!({})),
            serde_json::json!(""),
            "no session id is quiet"
        );
    }

    #[test]
    fn list_agents_render_projects_the_entries_into_dsh_lines() {
        // The render endpoint consumes the execute arm's entry array and
        // answers one text block (the dsh `render(args, entries)` arm).
        let state = test_shell();
        let reply = state
            .serve(
                wire::METHOD_LIST_AGENTS_TOOL_RENDER,
                br#"{"args":{},"value":[]}"#,
            )
            .expect("the empty listing renders");
        let parsed: serde_json::Value = serde_json::from_slice(&reply).expect("the reply is JSON");
        assert_eq!(
            parsed,
            serde_json::json!([{ "type": "text", "text": "(no subagents)" }])
        );

        let entries = serde_json::json!([
            { "kind": "child", "id": "child-1", "label": "research", "status": "running",
              "parent": "root-1", "depth": 1 },
            { "kind": "child", "id": "child-2", "label": "review", "status": "inactive",
              "parent": "child-1", "depth": 2 },
            { "kind": "diagnostic", "id": "child-3", "reason": "corrupt",
              "parent": "child-1", "depth": 2 },
        ]);
        let frame = serde_json::json!({ "args": { "scope": "descendants" }, "value": entries });
        let reply = state
            .serve(
                wire::METHOD_LIST_AGENTS_TOOL_RENDER,
                &serde_json::to_vec(&frame).expect("the frame encodes"),
            )
            .expect("the descendants listing renders");
        let parsed: serde_json::Value = serde_json::from_slice(&reply).expect("the reply is JSON");
        assert_eq!(
            parsed[0]["text"],
            serde_json::json!(
                "child-1 [running] parent=root-1 depth=1 — research\n\
                 child-2 [inactive] parent=child-1 depth=2 — review\n\
                 child-3 [diagnostic: corrupt] parent=child-1 depth=2"
            )
        );
    }

    /// One shell over a fake host vtable: every service require answers
    /// an empty session observation (the listing's only seam call).
    fn test_shell() -> super::ShellState {
        shell_over_observation_with_status(
            br#"{"source":"live","inheritedEventCount":0,"events":[]}"#,
            dougong_abi::STATUS_OK,
        )
    }

    /// One shell whose session-observation require answers `observation`
    /// with the given host status (a non-OK status scripts a refused read).
    fn shell_over_observation_with_status(
        observation: &'static [u8],
        status: i32,
    ) -> super::ShellState {
        shell_over_observation_with_statuses(
            observation,
            status,
            crate::manager::ConfiguredDepth::HostDefault,
        )
    }

    /// As [`shell_over_observation_with_status`], with an explicit depth
    /// policy so a cap can be scripted.
    fn shell_over_observation_with_statuses(
        observation: &'static [u8],
        status: i32,
        tool_depth: crate::manager::ConfiguredDepth,
    ) -> super::ShellState {
        let outbound = super::Outbound::new(fake_host_answering(observation, status));
        let seams: std::sync::Arc<dyn crate::manager::Seams> =
            std::sync::Arc::new(super::WireSeams::new(outbound));
        let manager = crate::manager::Manager::new(
            seams,
            crate::manager::Config {
                max_depth: 1,
                max_active: 8,
            },
        );
        let runtime = crate::runtime::Runtime::new(manager, tool_depth, false);
        super::ShellState {
            runtime,
            default_provider: "spawn".to_owned(),
            tool_depth,
            outbound,
            default_tool_name: "subagent".to_owned(),
        }
    }

    // The answer a `fake_host_answering` fixture serves from its
    // `extern "C"` entry (which cannot capture): the observation bytes and
    // the host status, installed per fixture construction.
    thread_local! {
        static ANSWER: std::cell::RefCell<Option<(&'static [u8], i32)>> =
            const { std::cell::RefCell::new(None) };
    }

    /// A fake host whose session require answers `observation` with
    /// `status` and whose other entries are inert no-ops.
    pub(super) fn fake_host_answering(
        observation: &'static [u8],
        status: i32,
    ) -> dougong_abi::HostExports {
        // The extern "C" entry cannot capture; the answer rides a thread-local
        // slot the shell installs for the lifetime of this fixture.
        ANSWER.with(|slot| *slot.borrow_mut() = Some((observation, status)));
        #[allow(
            clippy::items_after_statements,
            reason = "the fixture entry reads the thread-local installed above"
        )]
        unsafe extern "C" fn fake_require(
            _host: *mut std::os::raw::c_void,
            _service: *const u8,
            _service_len: usize,
            _method: u32,
            _in_data: *const u8,
            _in_len: usize,
            out_buf: *mut u8,
            cap: usize,
            out_len: *mut usize,
        ) -> i32 {
            let (observation, status) = ANSWER.with(|slot| {
                slot.borrow()
                    .map(|answer| (answer.0, answer.1))
                    .unwrap_or((&[], dougong_abi::STATUS_FAILED))
            });
            let written = observation.len().min(cap);
            // SAFETY: the caller-owned buffer contract guarantees `cap`
            // writable bytes at `out_buf` and a valid `out_len` slot, and
            // `written <= cap` bounds both writes.
            unsafe {
                std::ptr::copy_nonoverlapping(observation.as_ptr(), out_buf, written);
                *out_len = written;
            }
            status
        }

        dougong_abi::HostExports {
            host_handle: std::ptr::null_mut(),
            require: fake_require,
            emit: fake_noop_emit,
            grant: fake_noop_grant,
            dispatch: fake_noop_dispatch,
            realm_spawn: fr_wire::vtable::realm_stubs::spawn,
            realm_retire: fr_wire::vtable::realm_stubs::retire,
            realm_require: fr_wire::vtable::realm_stubs::require,
            realm_audit: fr_wire::vtable::realm_stubs::audit,
            ..fr_wire::vtable::inert_host_exports()
        }
    }

    unsafe extern "C" fn fake_noop_emit(
        _host: *mut std::os::raw::c_void,
        _event: *const u8,
        _event_len: usize,
        _payload: *const u8,
        _payload_len: usize,
    ) -> i32 {
        dougong_abi::STATUS_OK
    }

    unsafe extern "C" fn fake_noop_grant(
        _host: *mut std::os::raw::c_void,
        _target_service: *const u8,
        _target_service_len: usize,
        _granted_service: *const u8,
        _granted_service_len: usize,
    ) -> i32 {
        dougong_abi::STATUS_OK
    }

    unsafe extern "C" fn fake_noop_dispatch(
        _host: *mut std::os::raw::c_void,
        _event: *const u8,
        _event_len: usize,
        _mode: u32,
        _payload: *const u8,
        _payload_len: usize,
        _out_buf: *mut u8,
        _cap: usize,
        _out_len: *mut usize,
    ) -> i32 {
        dougong_abi::STATUS_OK
    }
}

/// The catalogue view materializes the chunked-list state into direct-child
/// rows (dsh `view: subagentCatalogEntries`).
#[cfg(test)]
mod view_tests {
    use super::{
        DESCRIPTOR, fold_agent_preset_projection, tests::fake_host_answering, view_catalog,
        view_identity, view_timing, wire,
    };
    use serde_json::{Value, json};

    #[test]
    fn descriptor_does_not_depend_on_tools_builtin_session_query() {
        let parsed: Value = serde_json::from_slice(DESCRIPTOR).expect("descriptor json");
        let inject = parsed["inject"].as_array().expect("inject list");
        assert!(
            inject.iter().all(|name| name != "session-query"),
            "subagent observes persistence directly to keep the projection cycle open: {inject:?}"
        );
        assert!(
            inject.iter().any(|name| name == "session-persistence"),
            "the direct observation face stays declared"
        );
    }

    #[test]
    fn the_catalog_view_materializes_the_chunked_rows() {
        // Two chunks: the older one full, the newer one holding the last row.
        let older = json!({ "values": [
            { "version": 0, "childId": "a", "childCreatedAt": 1, "mode": "continuable", "label": "worker" },
        ] });
        let state = json!({
            "inheritedEventCount": 0,
            "head": {
                "values": [
                    { "version": 0, "childId": "b", "childCreatedAt": 2, "mode": "one-shot" },
                ],
                "previous": older,
            },
        });
        let reply = view_catalog(&json!({ "state": state }));
        assert_eq!(
            reply["value"],
            json!([
                { "id": "a", "createdAt": 1, "mode": "continuable", "label": "worker" },
                { "id": "b", "createdAt": 2, "mode": "one-shot" },
            ]),
            "the wire value is the rows in insertion order: {reply}"
        );
        assert!(
            reply["value"]
                .get(0)
                .and_then(|row| row.get("head"))
                .is_none(),
            "the internal chunk list never leaks"
        );
    }

    /// A corrupt catalogue row declines the whole row (dsh rejects it while
    /// folding) instead of publishing a shorter child list.
    #[test]
    fn a_corrupt_catalog_row_declines_the_view() {
        let state = json!({
            "inheritedEventCount": 0,
            "head": { "values": [
                { "version": 0, "childId": "good", "childCreatedAt": 1,
                  "mode": "continuable", "label": "w" },
                { "version": 0, "childId": "bad", "mode": "continuable" },
            ] },
        });
        assert_eq!(
            view_catalog(&json!({ "state": state })),
            json!({}),
            "one unparsable row makes the catalogue unreadable, not shorter"
        );
    }

    /// The timing view declines a state without `settledMs`: the dsh schema
    /// requires it, so answering `{settledMs: 0}` would fabricate a duration.
    #[test]
    fn a_timing_state_without_settled_ms_declines_the_view() {
        assert_eq!(
            view_timing(&json!({ "state": { "active": { "since": 1, "through": 2 } } })),
            json!({}),
            "no settledMs means no valid wire value"
        );
    }

    /// A request without a state declines the row: an empty catalogue answer
    /// would claim "no children", which the view cannot know.
    #[test]
    fn a_stateless_view_request_declines_the_row() {
        assert_eq!(view_catalog(&json!({})), json!({}));
        assert_eq!(view_timing(&json!({})), json!({}));
        // The identity's null sentinel is a real wire value, so it still
        // answers (a missing descriptor is `null`, not an absent row).
        assert_eq!(view_identity(&json!({})), json!({ "value": null }));
    }

    /// The `agentPreset` fold seeds from the session header (the dsh
    /// `init: header => header.agentPreset ?? null`): a create-carried
    /// preset has no `agent-preset/selected` record, so the fold must
    /// answer it from the header alone or the driver mount skips the
    /// session. A later selection record still advances it, and an
    /// existing seed/cell still wins over the header.
    #[test]
    fn the_agent_preset_fold_inits_from_the_header_and_lets_records_advance_it() {
        // No record, header carries the preset: the fold answers it.
        let header_only = fold_agent_preset_projection(&json!({
            "header": { "agentPreset": "minimal" },
            "events": [],
        }));
        assert_eq!(header_only["state"], json!("minimal"));
        // No header, no record: the null sentinel.
        let none = fold_agent_preset_projection(&json!({ "header": {}, "events": [] }));
        assert_eq!(none["state"], json!(null));
        // A later selection record advances the header seed (last wins).
        let advanced = fold_agent_preset_projection(&json!({
            "header": { "agentPreset": "standard" },
            "events": [
                { "type": "agent-preset/selected", "seq": 4, "data": { "agentPreset": "ptc" } },
            ],
        }));
        assert_eq!(advanced["state"], json!("ptc"));
        // An existing seed (a pushed cell) wins over the header, so an
        // incremental pass never rewinds to the creation value.
        let seeded = fold_agent_preset_projection(&json!({
            "header": { "agentPreset": "standard" },
            "seed": "cordis",
            "events": [],
        }));
        assert_eq!(seeded["state"], json!("cordis"));
        // `fromSeq` skips records already folded (the incremental arm).
        let from_seq = fold_agent_preset_projection(&json!({
            "header": { "agentPreset": "standard" },
            "fromSeq": 4,
            "events": [
                { "type": "agent-preset/selected", "seq": 4, "data": { "agentPreset": "ptc" } },
            ],
        }));
        assert_eq!(from_seq["state"], json!("standard"));
    }

    #[test]
    fn the_identity_and_timing_views_publish_only_their_fields() {
        // Drive the view with the shape the registered FOLD actually answers
        // (a bare identity), not the dsh wrapper: a wrapper-shaped fixture
        // would pass while the real pipeline published `null` forever.
        let continuable = crate::descriptor::ContinuableDescriptor {
            provider: "spawn".to_owned(),
            label: "worker".to_owned(),
            agent_provider: None,
            agent_model: None,
            agent_reasoning_effort: None,
            persona: None,
            tool_filter: None,
        };
        let folded = crate::projection::fold_identity(
            None,
            &json!({
                "type": crate::wire::DESCRIPTOR_EVENT,
                "seq": 3,
                "data": crate::descriptor::snapshot(&continuable),
            }),
        );
        let identity = view_identity(&json!({ "state": folded }));
        assert_eq!(
            identity["value"],
            json!({ "mode": "continuable", "label": "worker", "seq": 3 }),
            "the bare fold output reaches the browser unchanged"
        );
        // A one-shot descriptor likewise.
        let one_shot = crate::projection::fold_identity(
            None,
            &json!({
                "type": crate::wire::DESCRIPTOR_EVENT,
                "seq": 5,
                "data": { "version": crate::descriptor::DESCRIPTOR_VERSION, "mode": "one-shot", "provider": "spawn" },
            }),
        );
        let identity = view_identity(&json!({ "state": one_shot }));
        assert_eq!(identity["value"]["mode"], json!("one-shot"));
        // The null sentinel the fold emits before any descriptor.
        let empty = crate::projection::fold_identity(None, &json!({ "type": "turn/start" }));
        assert_eq!(
            view_identity(&json!({ "state": empty }))["value"],
            json!(null),
            "no descriptor folds to the null sentinel"
        );
        // A wrapper-shaped state (the dsh `IdentityState`) still answers its
        // `identity` field, so an older checkpoint row keeps working.
        assert_eq!(
            view_identity(&json!({
                "state": { "identity": { "mode": "continuable", "label": "w", "seq": 1 } },
            }))["value"],
            json!({ "mode": "continuable", "label": "w", "seq": 1 })
        );

        let timing = view_timing(&json!({
            "state": {
                "settledMs": 1500,
                "active": { "since": 10, "through": 20 },
                "pendingTurnStart": 5,
                "descriptorSeen": true,
                "lastTurnCompleted": false,
            },
        }));
        assert_eq!(
            timing["value"],
            json!({
                "settledMs": 1500,
                "active": { "since": 10, "through": 20 },
                "lastTurnCompleted": false,
            }),
            "the host-only bookkeeping stays behind: {timing}"
        );
    }

    /// One shell over a manager holding a live structured-output child and
    /// a fake host whose require replies `{}` (the defer-contexts call).
    fn structured_shell(schema: Value) -> (super::ShellState, String) {
        let (manager, child) = crate::manager_tests::structured_manager_fixture(schema);
        let outbound = super::Outbound::new(fake_host_answering(b"{}", dougong_abi::STATUS_OK));
        let runtime =
            super::Runtime::new(manager, crate::manager::ConfiguredDepth::HostDefault, false);
        (
            super::ShellState {
                runtime,
                default_provider: "spawn".to_owned(),
                tool_depth: crate::manager::ConfiguredDepth::HostDefault,
                outbound,
                default_tool_name: "subagent".to_owned(),
            },
            child,
        )
    }

    #[test]
    fn the_structured_section_reads_the_top_level_session_context() {
        let (shell, child) = structured_shell(json!({
            "type": "object",
            "properties": { "answer": { "type": "integer" } },
            "required": ["answer"],
        }));
        // The real assemble context is the bare `WireAssembleContext` with
        // top-level `sessionId`; the old wrapped `{context}` read degraded
        // to an empty section.
        let request = serde_json::to_vec(&json!({ "sessionId": child })).expect("encode");
        let reply = shell
            .serve(wire::METHOD_SECTION_STRUCTURED_TEXT, &request)
            .expect("the section provider answers");
        let text: Value = serde_json::from_slice(&reply).expect("the reply is JSON");
        assert_eq!(
            text,
            json!(crate::structured::STRUCTURED_OUTPUT_INSTRUCTION)
        );
    }

    #[test]
    fn the_structured_tool_stages_valid_arguments_and_rejects_invalid_ones() {
        let (shell, child) = structured_shell(json!({
            "type": "object",
            "properties": { "answer": { "type": "integer" } },
            "required": ["answer"],
            "additionalProperties": false,
        }));
        let call = |args: Value, token: u64| {
            json!({
                "call": {
                    "token": token,
                    "callId": format!("call-{token}"),
                    "name": crate::structured::STRUCTURED_OUTPUT_TOOL,
                    "arguments": args,
                    "agent": child.clone(),
                },
            })
        };
        let invalid = shell
            .serve(
                wire::METHOD_STRUCTURED_OUTPUT_TOOL_EXECUTE,
                &serde_json::to_vec(&call(json!({ "answer": "bad" }), 1)).expect("encode"),
            )
            .expect("a validation refusal is a tool result, not a transport error");
        let invalid: Value = serde_json::from_slice(&invalid).expect("JSON");
        assert_eq!(invalid["error"]["code"], json!("INVALID_ARGS"));

        let valid = shell
            .serve(
                wire::METHOD_STRUCTURED_OUTPUT_TOOL_EXECUTE,
                &serde_json::to_vec(&call(json!({ "answer": 42 }), 2)).expect("encode"),
            )
            .expect("the valid capture mounts");
        let valid: Value = serde_json::from_slice(&valid).expect("JSON");
        assert_eq!(valid, json!({ "value": { "recorded": true } }));
        let runtime = shell
            .runtime
            .manager
            .structured_runtime(&child)
            .expect("the scoped runtime is live");
        assert!(
            runtime
                .lock()
                .expect("structured lock")
                .captured()
                .is_none(),
            "the capture stays staged until the authoritative result"
        );
        shell.runtime.manager.observe_tool_result(
            &child,
            crate::structured::STRUCTURED_OUTPUT_TOOL,
            "2",
            None,
            false,
        );
        assert_eq!(
            runtime.lock().expect("structured lock").captured(),
            Some(&json!({ "answer": 42 }))
        );
        let later = shell
            .serve(
                wire::METHOD_STRUCTURED_OUTPUT_TOOL_EXECUTE,
                &serde_json::to_vec(&call(json!({ "answer": 43 }), 3)).expect("encode"),
            )
            .expect("a guarded call answers a tool error");
        let later: Value = serde_json::from_slice(&later).expect("JSON");
        assert!(
            later["error"]["message"]
                .as_str()
                .is_some_and(|text| text.contains("already recorded")),
            "the monotonic guard denies later captures: {later}"
        );
    }

    #[test]
    fn a_failed_tool_result_discards_the_staged_structured_capture() {
        let (shell, child) = structured_shell(json!({
            "type": "object",
            "properties": { "answer": { "type": "integer" } },
            "required": ["answer"],
        }));
        let request = json!({
            "call": {
                "token": 9,
                "callId": "call-9",
                "name": crate::structured::STRUCTURED_OUTPUT_TOOL,
                "arguments": { "answer": 7 },
                "agent": child,
            },
        });
        shell
            .serve(
                wire::METHOD_STRUCTURED_OUTPUT_TOOL_EXECUTE,
                &serde_json::to_vec(&request).expect("encode"),
            )
            .expect("the capture stages");
        let event = json!({
            "call": {
                "agent": child,
                "name": crate::structured::STRUCTURED_OUTPUT_TOOL,
                "token": 9,
            },
            "result": { "kind": "failure" },
        });
        shell.on_tools_result(&serde_json::to_vec(&event).expect("encode"));
        let runtime = shell
            .runtime
            .manager
            .structured_runtime(&child)
            .expect("the scoped runtime is live");
        let guarded = runtime.lock().expect("structured lock");
        assert!(
            guarded.captured().is_none(),
            "a failed result never commits"
        );
        assert!(guarded.guard().is_none(), "the failed stage is discarded");
        drop(guarded);
    }
}
