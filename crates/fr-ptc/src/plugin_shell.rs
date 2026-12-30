// Rust guideline compliant 2026-11-08
//! The dylib plugin shell: the descriptor, the activation wiring, the
//! `ptc` service endpoints, the `session/event` observation arm, and
//! the teardown.
//!
//! The activation (dsh `createRunCodeTool`'s mount): parses the ABI v7
//! row config, builds the persistent table and the call-admission
//! tracker, installs the reserved `run_code` transport through the
//! `tools` wire, registers the `tools:sdk` / `tools:ptc-only` prompt
//! sections behind the same wire-schema predicate the executor
//! collapses by, and grants the two consumers runtime access to this
//! activation's `ptc` service (the D31 grant judgment). The teardown
//! aborts every admitted call and disposes every retained kernel.

use std::collections::BTreeMap;
use std::sync::Arc;

use dougong_abi::{STATUS_CAPACITY, STATUS_FAILED, STATUS_OK, write_out};
use serde_json::{Value, json};

use crate::bridge::tool::{self, Bridge, BridgeHost, DISPATCH_WAIT_SLICE_MS, ExecuteReply};
use crate::calls::PtcCalls;
use crate::config::PtcConfig;
use crate::escalation;
use crate::kernels::{InMemoryExecution, PolicyWatch};
use crate::lane::Mode;
use crate::local::LocalExecSeams;
use crate::outbound::Outbound;
use crate::ptc_runtime::PtcRuntimeService;
use crate::runtime::{ConfineError, ConfinedArgv, PolicyRequest};

/// The descriptor the loader consumes: the `ptc` provide, the full
/// dependency set as the capability basis, and the one durable-event
/// listener.
const DESCRIPTOR: &[u8] = concat!(
    "{\"name\":\"fr-ptc\",\"version\":\"",
    env!("CARGO_PKG_VERSION"),
    "\",\"provide\":[\"ptc\",\"ptcRuntime\"],\"inject\":[",
    "\"tools\",\"system-prompt\",\"approval\",\"sandbox\",\"sandbox-policy\",",
    "\"working-directory\",\"session-persistence\",\"agent\",\"attachments\"],",
    "\"listen\":{\"session/event-sandbox\":1}}"
)
.as_bytes();

/// The plugin display name (the host resolves the artifact by this
/// label at load time).
const PLUGIN_NAME: &[u8] = b"fr-ptc";

/// The local listen-table id for one landed durable session event.
const EVENT_SESSION_ID: u32 = 1;

/// The state-lost reminder sentence (dsh `stateResetMessage`).
const STATE_RESET_TEXT: &str = "This session has a fresh persistent PTC environment for `run_code`. Recreate variables and object handles before using them. Check files and completed external actions before repeating work.";

/// The `tools` service wire selectors this shell installs and serves
/// against (the fr-tools service local constants, mirrored).
mod tools_wire {
    /// The lazy per-start execution-mode reclassification.
    pub const METHOD_EXECUTION_MODE: u32 = 3;
    /// Stage 1: mint the execution and run the pre-dispatch gate.
    pub const METHOD_PREPARE: u32 = 4;
    /// Stage 4 for a post-result settle.
    pub const METHOD_FINALIZE: u32 = 7;
    /// Stage 4 for a final-result settle.
    pub const METHOD_FINISH: u32 = 8;
    /// The collapsed wire schema projection (the ptc-mode predicate).
    pub const METHOD_WIRE_SCHEMAS: u32 = 10;
    /// Abort one in-flight sub-execution.
    pub const METHOD_CANCEL: u32 = 11;
    /// The reserved `run_code` transport installation.
    pub const METHOD_SET_PTC_TRANSPORT: u32 = 15;
    /// The global-layer schema listing.
    pub const METHOD_LIST_ALL: u32 = 16;
    /// The outer-execution context deferral.
    pub const METHOD_DEFER_CONTEXTS: u32 = 17;
    /// The dispatch-log reshape.
    pub const METHOD_SHAPE_DISPATCH_LOG: u32 = 18;
    /// The body stage, sliced wait to its settle.
    pub const METHOD_DISPATCH_WAIT: u32 = 19;
    /// Read one in-flight call's caller-abort state.
    pub const METHOD_ABORT_STATE: u32 = 20;
}

/// The `session-persistence` service wire selectors.
mod persistence_wire {
    /// The event-type vocabulary declaration.
    pub const METHOD_DECLARE_EVENT_TYPES: u32 = 0;
    /// One durable session event append.
    pub const METHOD_SESSION_APPEND: u32 = 3;
}

/// The `system-prompt` section registration.
const SYSTEM_PROMPT_REGISTER_SECTION: u32 = 4;

/// The `approval` service request selector.
const APPROVAL_METHOD_REQUEST: u32 = 1;

/// The `sandbox` service confine selector (the 1000+ policy band).
const SANDBOX_METHOD_CONFINE: u32 = 1001;

/// The `sandbox-policy` service resolve selector.
const SANDBOX_POLICY_METHOD_RESOLVE: u32 = 2;

/// The `working-directory` service ensure selector.
const WORKING_DIRECTORY_METHOD_ENSURE: u32 = 3;

/// The `attachments` service image-host-path selector.
const ATTACHMENTS_METHOD_IMAGE_HOST_PATH: u32 = 4;

/// The `agent` service liveness probe.
const AGENT_METHOD_LIVE: u32 = 12;

/// The run's sub-call overlap cap (dsh `maxParallelSubCalls` default).
const DEFAULT_MAX_PARALLEL_SUB_CALLS: usize = 10;

/// The PTC-only prompt instruction (dsh
/// `PTC_ONLY_INSTRUCTION`, index.ts line 60 verbatim).
const PTC_ONLY_INSTRUCTION: &str = "`run_code` is the only tool you can \
call directly — a tool call naming any other tool fails. Reach every tool \
the SDK declares below from inside the program.";

/// The two prompt sections and their frozen orders (dsh `SECTION_ORDERS`:
/// `TOOLS_SDK` 5000, `PTC_ONLY` 800 — the 2026-11-08 ruling A pins the
/// ptc-only order against the generic 1000-3000 template drift, dsh
/// system-prompt/src/index.ts:136 + tools/src/index.ts:859-861).
const SECTION_ROWS: [(&str, f64, u32); 2] =
    [("tools:sdk", 5000.0, 4), ("tools:ptc-only", 800.0, 5)];

/// The per-session sandbox-mode fold behind the observation arm (the
/// dsh `PtcCalls` call-mode view: the last `sandbox/mode` durable
/// event wins).
#[derive(Debug, Default)]
pub struct ModeWatch {
    /// Last observed mode per session.
    modes: BTreeMap<String, String>,
}

impl ModeWatch {
    /// Opens an empty watch.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Records one durable session event (the dsh `session/event`
    /// listener arm): only `sandbox/mode` payloads with a string mode
    /// and a string session id move the fold.
    pub fn observe(&mut self, payload: &Value) {
        let Some((session_id, mode)) = sandbox_mode_of(payload) else {
            return;
        };
        self.modes.insert(session_id, mode);
    }

    /// The last observed mode for one session, when one landed.
    #[must_use]
    pub fn mode_of(&self, session_id: &str) -> Option<&str> {
        self.modes.get(session_id).map(String::as_str)
    }
}

/// Extracts the `(session id, mode)` pair from one `sandbox/mode`
/// durable payload; anything else is ignored, mirroring the dsh early
/// return.
fn sandbox_mode_of(payload: &Value) -> Option<(String, String)> {
    if payload.get("type").and_then(Value::as_str) != Some("sandbox/mode") {
        return None;
    }
    Some((
        payload.get("sessionId").and_then(Value::as_str)?.to_owned(),
        payload
            .get("data")
            .and_then(|data| data.get("mode"))
            .and_then(Value::as_str)?
            .to_owned(),
    ))
}

/// The activation-owned state behind the opaque setup handle.
#[derive(Debug)]
pub struct ShellState {
    /// The parsed deployment table.
    config: PtcConfig,
    /// The sandbox-mode observation fold.
    mode_watch: std::sync::Mutex<ModeWatch>,
    /// The call-admission tracker.
    calls: Arc<PtcCalls>,
    /// The retained persistent kernel table.
    in_memory: Arc<InMemoryExecution>,
    /// The `run_code` bridge (Arc-shared: the execute leg runs on a
    /// plugin-owned thread, see the serve arm).
    bridge: Arc<Bridge>,
    /// The outbound vtable copy (per-activation lifetime).
    outbound: Outbound,
    /// The generic PTC runtime service face the workflow engine consumes.
    ptc_runtime: Arc<PtcRuntimeService>,
    /// Sessions whose retained PTC environment was lost and need a reminder.
    state_lost_pending: Arc<std::sync::Mutex<std::collections::HashSet<String>>>,
}

impl ShellState {
    /// Serves one provided-service method; the reply is the JSON body
    /// the endpoint's consumer decodes.
    ///
    /// # Errors
    ///
    /// The unknown-method refusal or a body failure (the execute arm
    /// answers coded failures in-band instead of erroring the call).
    pub fn serve(&self, method: u32, payload: &[u8]) -> Result<Vec<u8>, String> {
        match method {
            100..=104 => self.ptc_runtime.serve(method, payload),
            1 => {
                let frame: Value = serde_json::from_slice(payload)
                    .map_err(|error| format!("ptc execute: {error}"))?;
                // The execute leg runs on a plugin-owned thread: the
                // admission, policy, and lane requires below may
                // otherwise chain back into the calling instance while
                // its foreign entry frame still occupies this thread
                // (the ABI reentrancy ruling; the fr-subagent outbound
                // judgment).
                let bridge = Arc::clone(&self.bridge);
                let spawned = std::thread::Builder::new()
                    .name("fr-ptc-execute".to_owned())
                    .spawn(move || bridge.execute(&frame));
                let reply = match spawned {
                    Ok(handle) => handle
                        .join()
                        .map_err(|_panic| "ptc execute: the run thread panicked".to_owned())?,
                    Err(error) => return Err(format!("ptc execute: {error}")),
                };
                let reply = match reply {
                    ExecuteReply::Value(value) => json!({ "value": value }),
                    ExecuteReply::Error { code, message } => {
                        let mut error = json!({ "message": message });
                        if let Some(code) = code {
                            error["code"] = json!(code);
                        }
                        json!({ "error": error })
                    }
                };
                serde_json::to_vec(&reply).map_err(|error| error.to_string())
            }
            2 => {
                let frame: Value = serde_json::from_slice(payload)
                    .map_err(|error| format!("ptc render: {error}"))?;
                let value = frame.get("value").cloned().unwrap_or(Value::Null);
                serde_json::to_vec(&tool::render_result(&value)).map_err(|error| error.to_string())
            }
            3 => {
                let frame: Value = serde_json::from_slice(payload)
                    .map_err(|error| format!("ptc present-call: {error}"))?;
                let args = frame.get("args").cloned().unwrap_or(Value::Null);
                serde_json::to_vec(&tool::present_call(&args)).map_err(|error| error.to_string())
            }
            6 => {
                let frame: Value = serde_json::from_slice(payload)
                    .map_err(|error| format!("ptc project-content: {error}"))?;
                serde_json::to_vec(&self.bridge.project_content(&frame))
                    .map_err(|error| error.to_string())
            }
            7 => {
                let request: Value = serde_json::from_slice(payload)
                    .map_err(|error| format!("ptc state-lost reminder: {error}"))?;
                let agent = request
                    .get("agent")
                    .and_then(Value::as_str)
                    .unwrap_or_default();
                serde_json::to_vec(&json!({
                    "message": self.take_state_lost_message(agent),
                }))
                .map_err(|error| error.to_string())
            }
            4 | 5 => {
                let context = serde_json::from_slice::<Value>(payload).ok();
                let agent = context
                    .as_ref()
                    .and_then(|context| context.get("sessionId").and_then(Value::as_str))
                    .map(str::to_owned);
                let tool_step = context.as_ref().and_then(|context| {
                    context
                        .get("toolStep")
                        .or_else(|| context.get("tool_step"))
                        .and_then(Value::as_u64)
                });
                let ptc = self.ptc_mode(agent.as_deref(), tool_step);
                let text = if method == 4 {
                    self.sdk_text(ptc, agent.as_deref(), tool_step)
                } else if ptc {
                    PTC_ONLY_INSTRUCTION.to_owned()
                } else {
                    String::new()
                };
                serde_json::to_vec(&text).map_err(|error| error.to_string())
            }
            other => Err(format!("fr-ptc: unknown method {other}")),
        }
    }

    /// Whether the tools wire currently presents the collapsed ptc
    /// schema (the executor's predicate: `wire_schemas` answers
    /// exactly the reserved transport).
    fn ptc_mode(&self, agent: Option<&str>, tool_step: Option<u64>) -> bool {
        let mut body = json!({});
        if let Some(agent) = agent {
            body["agent"] = json!(agent);
        }
        if let Some(tool_step) = tool_step {
            body["toolStep"] = json!(tool_step);
        }
        let schemas = self
            .outbound
            .require_json("tools", tools_wire::METHOD_WIRE_SCHEMAS, &body)
            .unwrap_or_else(|_| json!({}));
        let known = schemas
            .get("knownNames")
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default();
        known.len() == 1
            && known
                .first()
                .and_then(Value::as_str)
                .is_some_and(|name| name == tool::RUN_CODE_NAME)
    }

    /// The `tools:sdk` section body: empty outside the ptc mode, else
    /// the generated declarations over every listed tool except the
    /// reserved transport.
    fn sdk_text(&self, ptc: bool, agent: Option<&str>, tool_step: Option<u64>) -> String {
        if !ptc {
            return String::new();
        }
        let mut body = json!({});
        if let Some(agent) = agent {
            body["agent"] = json!(agent);
        }
        if let Some(tool_step) = tool_step {
            body["toolStep"] = json!(tool_step);
        }
        let schemas = self
            .outbound
            .require_json("tools", tools_wire::METHOD_LIST_ALL, &body)
            .unwrap_or_else(|_| json!({ "schemas": [] }));
        let declared: Vec<crate::declarations::DeclaredTool> = schemas
            .get("schemas")
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default()
            .iter()
            .filter_map(|schema| {
                let name = schema.get("name").and_then(Value::as_str)?;
                if name == tool::RUN_CODE_NAME {
                    return None;
                }
                Some(crate::declarations::DeclaredTool {
                    name: name.to_owned(),
                    description: schema
                        .get("description")
                        .and_then(Value::as_str)
                        .unwrap_or_default()
                        .to_owned(),
                    parameters: crate::declarations::omit_sandbox_parameters(
                        &schema.get("parameters").cloned().unwrap_or(Value::Null),
                    ),
                    output: schema
                        .get("output")
                        .and_then(|output| output.get("schema"))
                        .cloned(),
                })
            })
            .collect();
        let format = crate::declarations::ProgramFormat::ScopedRepl;
        crate::declarations::render_sdk_section(ptc, &declared, format)
    }

    /// The `session/event` listener entry (the listen map's id 1).
    pub fn on_session_event(&self, payload: &[u8]) {
        // Every consumer below observes only `sandbox/mode`; decode a
        // minimal envelope and skip large assistant/tool event payloads
        // instead of building a full `Value` tree for each event.
        #[derive(serde::Deserialize)]
        #[serde(rename_all = "camelCase")]
        struct EventEnvelope {
            session_id: String,
            event: EventBody,
        }
        #[derive(serde::Deserialize)]
        struct EventBody {
            #[serde(rename = "type", default)]
            kind: Option<String>,
            #[serde(default)]
            data: EventData,
        }
        #[derive(serde::Deserialize, Default)]
        struct EventData {
            #[serde(default)]
            mode: Option<String>,
        }
        let Ok(envelope) = serde_json::from_slice::<EventEnvelope>(payload) else {
            return;
        };
        if envelope.event.kind.as_deref() != Some("sandbox/mode") {
            return;
        }
        let Some(mode) = envelope.event.data.mode else {
            return;
        };
        let value = json!({
            "type": "sandbox/mode",
            "sessionId": envelope.session_id,
            "data": { "mode": mode },
        });
        if let Ok(mut watch) = self.mode_watch.lock() {
            watch.observe(&value);
        }
        self.calls.on_session_event(&value);
        self.in_memory
            .watch()
            .on_mode_event(&envelope.session_id, &mode);
        self.ptc_runtime.cancel_session(&envelope.session_id, &mode);
    }

    /// Consumes one session's state-lost reminder, when the retained PTC
    /// environment was lost since the last accepted pre-step.
    fn take_state_lost_message(&self, session_id: &str) -> Option<Value> {
        let pending = self
            .state_lost_pending
            .lock()
            .is_ok_and(|mut pending| pending.remove(session_id));
        if !pending {
            return None;
        }
        Some(json!({
            "role": "user",
            "id": uuid::Uuid::new_v4().to_string(),
            "content": [{
                "type": "text",
                "text": format!("<system-reminder>\n{STATE_RESET_TEXT}\n</system-reminder>"),
            }],
            "source": { "kind": "ptc-mode" },
        }))
    }

    /// The activation-time installation sequence: the event vocabulary
    /// declaration, the reserved transport, the two prompt sections,
    /// and the consumer grants.
    fn install(&self) -> Result<(), String> {
        self.outbound
            .require_json(
                "session-persistence",
                persistence_wire::METHOD_DECLARE_EVENT_TYPES,
                &json!({ "types": ["tool/ptc-dispatch", "tool/ptc-dispatch-start"] }),
            )
            .map_err(|error| format!("fr-ptc install: declare event types: {error}"))?;
        self.outbound
            .require_json(
                "tools",
                tools_wire::METHOD_SET_PTC_TRANSPORT,
                &json!({ "registration": tool::tool_registration(&self.config) }),
            )
            .map_err(|error| format!("fr-ptc install: set-ptc-transport: {error}"))?;
        for (name, order, method) in SECTION_ROWS {
            self.outbound
                .require_json(
                    "system-prompt",
                    SYSTEM_PROMPT_REGISTER_SECTION,
                    &json!({
                        "name": name,
                        "order": order,
                        "text": { "textProvider": { "service": "ptc", "method": method } },
                    }),
                )
                .map_err(|error| format!("fr-ptc install: register section {name}: {error}"))?;
        }
        for consumer in ["tools", "system-prompt"] {
            self.outbound
                .grant(consumer, "ptc")
                .map_err(|error| format!("fr-ptc install: grant ptc to {consumer}: {error}"))?;
        }
        // The agent-preset pre-step bridge reads the state-lost reminder;
        // it activates before fr-ptc (it does not inject agent-loop), so
        // the grant target is committed. Best-effort keeps fr-ptc usable
        // in profiles without the preset registry.
        let _ignored = self.outbound.grant("agentPresets", "ptc");
        Ok(())
    }
}

/// The `BridgeHost` implementation over the outbound dynamic channel.
struct OutboundHost {
    outbound: Outbound,
}

impl BridgeHost for OutboundHost {
    fn prepare(&self, call: &Value) -> Result<Value, String> {
        self.outbound
            .require_json("tools", tools_wire::METHOD_PREPARE, call)
    }

    fn dispatch_wait(&self, token: u64) -> Result<Value, String> {
        loop {
            let reply = self.outbound.require_json(
                "tools",
                tools_wire::METHOD_DISPATCH_WAIT,
                &json!({ "token": token, "timeout_ms": DISPATCH_WAIT_SLICE_MS }),
            )?;
            if reply.get("pending").and_then(Value::as_bool) != Some(true) {
                return Ok(reply);
            }
        }
    }

    fn abort_state(&self, token: u64) -> Result<bool, String> {
        let reply = self.outbound.require_json(
            "tools",
            tools_wire::METHOD_ABORT_STATE,
            &json!({ "token": token }),
        )?;
        Ok(reply
            .get("aborted")
            .and_then(Value::as_bool)
            .unwrap_or(false))
    }

    fn finalize(&self, token: u64, result: &Value) -> Result<Value, String> {
        self.outbound.require_json(
            "tools",
            tools_wire::METHOD_FINALIZE,
            &json!({ "token": token, "result": result }),
        )
    }

    fn finish(&self, token: u64, result: &Value) -> Result<Value, String> {
        self.outbound.require_json(
            "tools",
            tools_wire::METHOD_FINISH,
            &json!({ "token": token, "result": result }),
        )
    }

    fn execution_mode(
        &self,
        agent: Option<&str>,
        name: &str,
        arguments: &Value,
        tool_step: Option<u64>,
    ) -> Mode {
        let mut body = json!({ "name": name, "arguments": arguments, "nested": true });
        if let Some(agent) = agent {
            body["agent"] = json!(agent);
        }
        if let Some(tool_step) = tool_step {
            body["tool_step"] = json!(tool_step);
        }
        self.outbound
            .require_json("tools", tools_wire::METHOD_EXECUTION_MODE, &body)
            .ok()
            .and_then(|reply| reply.get("kind").and_then(Value::as_str).map(str::to_owned))
            .map_or(Mode::Exclusive, |kind| {
                if kind == "parallel" {
                    Mode::Parallel
                } else {
                    Mode::Exclusive
                }
            })
    }

    fn cancel(&self, token: u64) {
        let _ = self.outbound.require_json(
            "tools",
            tools_wire::METHOD_CANCEL,
            &json!({ "token": token }),
        );
    }

    fn append_event(&self, session_id: &str, event_type: &str, data: Value) -> Result<(), String> {
        self.outbound
            .require_json(
                "session-persistence",
                persistence_wire::METHOD_SESSION_APPEND,
                &json!({ "id": session_id, "type": event_type, "data": data }),
            )
            .map(|_| ())
    }

    fn shape_dispatch_log(&self, dispatch: &Value) -> Result<Vec<Value>, String> {
        let reply =
            self.outbound
                .require_json("tools", tools_wire::METHOD_SHAPE_DISPATCH_LOG, dispatch)?;
        Ok(reply
            .get("content")
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default())
    }

    fn defer_contexts(
        &self,
        token: u64,
        contexts: Vec<Value>,
        concludes_turn: bool,
    ) -> Result<(), String> {
        self.outbound
            .require_json(
                "tools",
                tools_wire::METHOD_DEFER_CONTEXTS,
                &json!({ "token": token, "contexts": contexts, "concludesTurn": concludes_turn }),
            )
            .map(|_| ())
    }

    fn resolve_policy(&self, session: Option<&str>) -> Result<PolicyRequest, String> {
        let mut body = json!({});
        if let Some(session) = session {
            body["session"] = json!(session);
        }
        let reply =
            self.outbound
                .require_json("sandbox-policy", SANDBOX_POLICY_METHOD_RESOLVE, &body)?;
        let mode = reply
            .get("mode")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_owned();
        let workspace_root = reply
            .get("workspace_root")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_owned();
        Ok(PolicyRequest {
            mode,
            workspace_root,
            session_id: reply
                .get("session_id")
                .and_then(Value::as_str)
                .map(str::to_owned)
                .or_else(|| session.map(str::to_owned)),
        })
    }

    fn working_directory(&self, agent: Option<&str>) -> Result<Option<std::path::PathBuf>, String> {
        let mut body = json!({});
        if let Some(agent) = agent {
            body["agent"] = json!(agent);
        }
        let reply = self.outbound.require_json(
            "working-directory",
            WORKING_DIRECTORY_METHOD_ENSURE,
            &body,
        )?;
        Ok(reply
            .get("cwd")
            .and_then(Value::as_str)
            .map(std::path::PathBuf::from))
    }

    fn ask_approval(
        &self,
        ask: &escalation::ApprovalAsk,
    ) -> Result<escalation::EscalationOutcome, String> {
        let reply = self.outbound.require_json(
            "approval",
            APPROVAL_METHOD_REQUEST,
            &json!({
                "agent": ask.agent,
                "tool_name": ask.tool_name,
                "call_id": ask.call_id,
                "reason": ask.reason,
                "display_reason": { "en": ask.display_reason.en, "zh": ask.display_reason.zh },
            }),
        )?;
        reply
            .get("outcome")
            .and_then(Value::as_str)
            .and_then(escalation::EscalationOutcome::parse)
            .ok_or_else(|| "approval reply carried no outcome".to_owned())
    }

    fn agent_live(&self, agent: &str) -> Result<bool, String> {
        self.outbound
            .require_json("agent", AGENT_METHOD_LIVE, &json!({ "sessionId": agent }))
            .map(|reply| reply.get("live").and_then(Value::as_bool).unwrap_or(false))
    }

    fn list_tools(
        &self,
        agent: Option<&str>,
        tool_step: Option<u64>,
    ) -> Result<Vec<Value>, String> {
        let mut body = json!({});
        if let Some(agent) = agent {
            body["agent"] = json!(agent);
        }
        if let Some(tool_step) = tool_step {
            body["toolStep"] = json!(tool_step);
        }
        self.outbound
            .require_json("tools", tools_wire::METHOD_LIST_ALL, &body)
            .map(|reply| {
                reply
                    .get("schemas")
                    .and_then(Value::as_array)
                    .cloned()
                    .unwrap_or_default()
            })
    }

    fn image_path(&self, reference: &Value) -> Result<String, String> {
        let reply = self.outbound.require_json(
            "attachments",
            ATTACHMENTS_METHOD_IMAGE_HOST_PATH,
            &json!({ "ref": reference }),
        )?;
        reply
            .get("path")
            .and_then(Value::as_str)
            .map(str::to_owned)
            .ok_or_else(|| "image-host-path reply carried no path".to_owned())
    }
}

/// The sandbox hooks bridging the `sandbox` service confine and the
/// locally ported classifiers (the Phase 21 ruling).
struct SandboxHooksImpl {
    outbound: Outbound,
}

impl crate::runtime::SandboxHooks for SandboxHooksImpl {
    fn confine(
        &self,
        argv: Vec<String>,
        policy: &PolicyRequest,
    ) -> Result<ConfinedArgv, ConfineError> {
        let reply = self
            .outbound
            .require_json(
                "sandbox",
                SANDBOX_METHOD_CONFINE,
                &json!({
                    "argv": argv,
                    "policy": {
                        "mode": policy.mode,
                        "workspace_root": policy.workspace_root,
                        "session_id": policy.session_id,
                    },
                }),
            )
            .map_err(ConfineError::Unavailable)?;
        parse_confined(&reply).map_err(ConfineError::Unavailable)
    }

    fn classify_runner_failure(
        &self,
        exit_code: Option<i32>,
        stderr_tail: &str,
        rules: &[crate::runtime::RunnerFailureRule],
    ) -> Option<String> {
        crate::diagnostics::classify_runner_failure(exit_code, stderr_tail, rules)
    }

    fn is_spawn_failure(
        &self,
        error: &std::io::Error,
        runner: Option<&str>,
        workdir: &std::path::Path,
    ) -> bool {
        crate::diagnostics::is_runner_spawn_failure(error, runner, workdir)
    }
}

/// Parses the `sandbox` confine reply onto the confined-launch wire
/// shape.
fn parse_confined(reply: &Value) -> Result<ConfinedArgv, String> {
    let argv = reply
        .get("argv")
        .and_then(Value::as_array)
        .map(|items| {
            items
                .iter()
                .filter_map(Value::as_str)
                .map(str::to_owned)
                .collect::<Vec<_>>()
        })
        .ok_or_else(|| "confine reply carried no argv".to_owned())?;
    let runner_failure_rules = reply
        .get("runner_failure_rules")
        .or_else(|| reply.get("runnerFailureRules"))
        .and_then(Value::as_array)
        .map(|rules| {
            rules
                .iter()
                .map(|rule| crate::runtime::RunnerFailureRule {
                    allowed_exit_codes: rule
                        .get("allowed_exit_codes")
                        .or_else(|| rule.get("allowedExitCodes"))
                        .and_then(Value::as_array)
                        .map(|codes| {
                            codes
                                .iter()
                                .filter_map(|code| {
                                    code.as_i64()
                                        .map(|value| i32::try_from(value).unwrap_or(i32::MAX))
                                })
                                .collect()
                        }),
                    informational_lines: rule
                        .get("informational_lines")
                        .or_else(|| rule.get("informationalLines"))
                        .and_then(Value::as_array)
                        .map(|lines| {
                            lines
                                .iter()
                                .filter_map(Value::as_str)
                                .map(str::to_owned)
                                .collect()
                        }),
                    // Fail safe: an omitted field takes the restricted
                    // search, matching the fr-sandbox serde default.
                    leading_line_only: rule
                        .get("leading_line_only")
                        .or_else(|| rule.get("leadingLineOnly"))
                        .and_then(Value::as_bool)
                        .unwrap_or(true),
                    fatal_signatures: rule
                        .get("fatal_signatures")
                        .or_else(|| rule.get("fatalSignatures"))
                        .and_then(Value::as_array)
                        .map(|signatures| {
                            signatures
                                .iter()
                                .filter_map(Value::as_str)
                                .map(str::to_owned)
                                .collect()
                        })
                        .unwrap_or_default(),
                })
                .collect()
        })
        .unwrap_or_default();
    let denial_signatures = reply
        .get("denial_signatures")
        .or_else(|| reply.get("denialSignatures"))
        .and_then(Value::as_array)
        .map(|signatures| {
            signatures
                .iter()
                .filter_map(Value::as_str)
                .map(str::to_owned)
                .collect()
        })
        .unwrap_or_default();
    Ok(ConfinedArgv {
        argv,
        enforcement: reply
            .get("enforcement")
            .and_then(Value::as_str)
            .map(str::to_owned),
        runner_failure_rules,
        denial_signatures,
    })
}

/// Writes the plugin display name.
///
/// # Safety
///
/// The buffer contract is the host's export protocol: `cap` writable
/// bytes at `out` and a writable `out_len` slot.
pub(crate) unsafe extern "C" fn name(out: *mut u8, cap: usize, len: *mut usize) -> i32 {
    // SAFETY: the host buffer contract provides `cap` writable bytes
    // at `out` and a writable `len` slot.
    if unsafe { write_out(PLUGIN_NAME, out, cap, len) } {
        STATUS_OK
    } else {
        dougong_abi::STATUS_CAPACITY
    }
}

/// Writes the static descriptor.
///
/// # Safety
///
/// The buffer contract is the host's export protocol.
pub(crate) unsafe extern "C" fn descriptor(out: *mut u8, cap: usize, len: *mut usize) -> i32 {
    // SAFETY: the host buffer contract provides `cap` writable bytes
    // at `out` and a writable `len` slot.
    if unsafe { write_out(DESCRIPTOR, out, cap, len) } {
        STATUS_OK
    } else {
        dougong_abi::STATUS_CAPACITY
    }
}

/// The activation entry: parses the config channel, builds the
/// bridge and the tables, and runs the installation sequence (a null
/// pointer signals initialization failure, the `setup` contract).
///
/// # Safety
///
/// The vtable pointer is the host's setup contract, valid for the
/// call; `config` names `config_len` readable bytes (null when
/// absent).
pub(crate) unsafe extern "C" fn setup(
    host: *const dougong_abi::HostExports,
    config: *const u8,
    config_len: usize,
) -> *mut std::os::raw::c_void {
    if host.is_null() {
        return std::ptr::null_mut();
    }
    // SAFETY: the host exports pointer is valid for the duration of
    // setup; the vtable is copied by value (the v3 contract).
    let vtable = unsafe { *host };
    let config_bytes: &[u8] = if config.is_null() {
        // The kernel serializes an absent config as the JSON text
        // `null`; a null pointer is the defensive ABI signal.
        b"null"
    } else {
        // SAFETY: the setup contract keeps `config` readable for the
        // duration of the call.
        unsafe { fr_host_link::read_host_slice(config, config_len) }
    };
    let Ok(config_value) = serde_json::from_slice::<serde_json::Value>(config_bytes) else {
        return std::ptr::null_mut();
    };
    if fr_schema::validate_plugin_config("fr-ptc", &config_value).is_err() {
        return std::ptr::null_mut();
    }
    let Ok(config) = PtcConfig::from_row_config(config_bytes) else {
        // The refusal text reaches the operator through the host's
        // activation-failure surface (the fr-mcp judgment).
        return std::ptr::null_mut();
    };
    let outbound = Outbound::new(vtable);
    let watch = Arc::new(PolicyWatch::new());
    let seams: Arc<dyn crate::runtime::ExecSeams> =
        Arc::new(LocalExecSeams::new(Box::new(SandboxHooksImpl {
            outbound: Outbound::new(vtable),
        })));
    let in_memory = Arc::new(InMemoryExecution::new(
        config.clone(),
        Arc::clone(&seams),
        Arc::clone(&watch),
    ));
    let calls = Arc::new(PtcCalls::new());
    let max_parallel = usize::try_from(crate::runtime::config_u64(config.max_parallel_sub_calls))
        .unwrap_or(DEFAULT_MAX_PARALLEL_SUB_CALLS);
    let bridge = Arc::new(Bridge::new(
        config.clone(),
        Arc::clone(&seams),
        Arc::clone(&in_memory),
        Arc::clone(&calls),
        Arc::new(OutboundHost {
            outbound: Outbound::new(vtable),
        }),
        max_parallel,
    ));
    let ptc_runtime = Arc::new(PtcRuntimeService::new(
        config.clone(),
        Arc::clone(&seams),
        Arc::clone(&in_memory),
        outbound,
    ));
    let state_lost_pending = Arc::new(std::sync::Mutex::new(std::collections::HashSet::new()));
    let pending_for_callback = Arc::clone(&state_lost_pending);
    let outbound_for_callback = outbound;
    in_memory.set_state_lost(Arc::new(move |owner: &str| {
        if let Ok(mut pending) = pending_for_callback.lock() {
            pending.insert(owner.to_owned());
        }
        let payload = serde_json::to_vec(&json!({
            "runtime": "fr-ptc",
            "owner": owner,
        }))
        .unwrap_or_default();
        outbound_for_callback.emit("ptc-runtime/state-lost", &payload);
    }));
    let state = Box::new(ShellState {
        config,
        mode_watch: std::sync::Mutex::new(ModeWatch::new()),
        calls,
        in_memory,
        bridge,
        outbound,
        ptc_runtime,
        state_lost_pending,
    });
    if state.install().is_err() {
        return std::ptr::null_mut();
    }
    Box::into_raw(state).cast()
}

/// Serves one provided-service method.
///
/// # Safety
///
/// The handle is this activation's own setup product; the payload and
/// output buffers follow the host's call contract.
pub(crate) unsafe extern "C" fn call(
    handle: *mut std::os::raw::c_void,
    method: u32,
    payload: *const u8,
    payload_len: usize,
    out: *mut u8,
    cap: usize,
    out_len: *mut usize,
) -> i32 {
    if handle.is_null() {
        return STATUS_FAILED;
    }
    // SAFETY: the handle came from this plugin's setup and outlives
    // the call; the payload slice borrows the caller's bytes for the
    // call window only.
    let state = unsafe { &*handle.cast::<ShellState>() };
    let body = if payload.is_null() {
        &[]
    } else {
        // SAFETY: the caller contract keeps the payload readable for
        // `payload_len` for the duration of the call.
        unsafe { fr_host_link::read_host_slice(payload, payload_len) }
    };
    match state.serve(method, body) {
        Ok(bytes) => {
            // SAFETY: the host buffer contract provides `cap` writable
            // bytes at `out` and a writable `out_len` slot.
            if unsafe { write_out(&bytes, out, cap, out_len) } {
                STATUS_OK
            } else {
                dougong_abi::STATUS_CAPACITY
            }
        }
        Err(detail) => {
            // SAFETY: same buffer contract as the success arm.
            if unsafe { write_out(detail.as_bytes(), out, cap, out_len) } {
                STATUS_FAILED
            } else {
                dougong_abi::STATUS_CAPACITY
            }
        }
    }
}

/// The event entry: the `session/event` observation arm answers the
/// empty JSON object (the listener carries no chain value).
///
/// # Safety
///
/// The handle and buffer contract are the host's event protocol.
pub(crate) unsafe extern "C" fn on_event(
    handle: *mut std::os::raw::c_void,
    event: u32,
    _mode: u32,
    payload: *const u8,
    payload_len: usize,
    _next_available: u32,
    out: *mut u8,
    cap: usize,
    out_len: *mut usize,
) -> i32 {
    if handle.is_null() {
        return STATUS_FAILED;
    }
    // SAFETY: the host serializes foreign entries on the handle
    // and keeps the payload readable for `payload_len`.
    let state = unsafe { &*handle.cast::<ShellState>() };
    let body = if payload.is_null() {
        &[]
    } else {
        // SAFETY: same payload contract as `call`.
        unsafe { fr_host_link::read_host_slice(payload, payload_len) }
    };
    match event {
        EVENT_SESSION_ID => {
            state.on_session_event(body);
            // SAFETY: the host buffer contract provides `cap` writable bytes
            // at `out` and a writable `out_len` slot.
            if unsafe { write_out(b"{}", out, cap, out_len) } {
                STATUS_OK
            } else {
                STATUS_CAPACITY
            }
        }
        _ => STATUS_FAILED,
    }
}

/// The deferred-continuation entry: no waterfall is declared, so the
/// host never defers to this plugin; refuse loudly if it ever does.
///
/// # Safety
///
/// The buffer contract is the host's export protocol.
pub(crate) unsafe extern "C" fn on_next(
    _handle: *mut std::os::raw::c_void,
    _event: u32,
    _chain_status: i32,
    _data: *const u8,
    _len: usize,
    out: *mut u8,
    cap: usize,
    out_len: *mut usize,
) -> i32 {
    let detail = b"fr-ptc: unexpected waterfall continuation";
    // SAFETY: the host buffer contract provides `cap` writable bytes
    // at `out` and a writable `out_len` slot; the literal fits any
    // retry the host attempts.
    if unsafe { write_out(detail, out, cap, out_len) } {
        STATUS_FAILED
    } else {
        STATUS_CAPACITY
    }
}

/// The teardown entry: aborts every admitted call, disposes every
/// retained kernel, then frees the state; exactly once per successful
/// setup.
///
/// # Safety
///
/// The handle is this plugin's own setup product, taken back exactly
/// once here.
pub(crate) unsafe extern "C" fn teardown(handle: *mut std::ffi::c_void) {
    if handle.is_null() {
        return;
    }
    // SAFETY: the host calls teardown exactly once after every
    // reference to the handle drained; the box returns the state the
    // setup entry allocated.
    let state = unsafe { Box::from_raw(handle.cast::<ShellState>()) };
    state.calls.dispose();
    state.ptc_runtime.dispose();
    state.in_memory.dispose();
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    /// The confine reply comes from `fr_sandbox::seam::ConfinedArgv`,
    /// which serializes `snake_case` (`#[serde(rename_all = "snake_case")]`).
    /// Before this pin the parser looked up camelCase keys, so every
    /// multi-word field silently fell back to empty and a real bwrap
    /// refusal was reported as a plain command failure (and `denied` was
    /// never set). Accepting both spellings keeps older payload shapes
    /// working while making the production shape decode.
    #[test]
    fn the_confine_reply_decodes_the_producers_snake_case_keys() {
        let reply = json!({
            "argv": ["bwrap", "--", "sh"],
            "enforcement": "full",
            "denial_signatures": ["read-only file system"],
            "runner_failure_rules": [{
                "allowed_exit_codes": null,
                "fatal_signatures": ["bwrap: "],
                "informational_lines": null,
                "leading_line_only": true
            }]
        });
        let confined = parse_confined(&reply).expect("the producer shape decodes");
        assert_eq!(confined.denial_signatures, vec!["read-only file system"]);
        assert_eq!(confined.runner_failure_rules.len(), 1);
        let rule = &confined.runner_failure_rules[0];
        assert_eq!(rule.fatal_signatures, vec!["bwrap: "]);
        assert!(rule.leading_line_only, "the gate bit must survive the wire");
    }

    /// The camelCase spelling of the same fields still decodes (a payload
    /// from a build that emitted camelCase is not silently emptied).
    #[test]
    fn the_confine_reply_still_decodes_the_camel_case_spelling() {
        let reply = json!({
            "argv": ["bwrap"],
            "enforcement": "full",
            "denialSignatures": ["denied"],
            "runnerFailureRules": [{
                "allowedExitCodes": [1],
                "fatalSignatures": ["x: "],
                "informationalLines": ["note"],
                "leadingLineOnly": false
            }]
        });
        let confined = parse_confined(&reply).expect("camelCase decodes");
        assert_eq!(confined.denial_signatures, vec!["denied"]);
        assert_eq!(
            confined.runner_failure_rules[0].allowed_exit_codes,
            Some(vec![1])
        );
        assert!(
            !confined.runner_failure_rules[0].leading_line_only,
            "an explicit false must survive the wire"
        );
    }

    #[test]
    fn descriptor_declares_the_provide_and_full_inject_set() {
        let descriptor = String::from_utf8(DESCRIPTOR.to_vec()).expect("utf8");
        assert!(
            descriptor.contains("\"provide\":[\"ptc\",\"ptcRuntime\"]"),
            "{descriptor}"
        );
        for dep in [
            "tools",
            "system-prompt",
            "approval",
            "sandbox",
            "sandbox-policy",
            "working-directory",
            "session-persistence",
            "agent",
            "attachments",
        ] {
            assert!(
                descriptor.contains(&format!("\"{dep}\"")),
                "inject {dep}: {descriptor}"
            );
        }
        assert!(
            descriptor.contains("\"listen\":{\"session/event-sandbox\":1}"),
            "{descriptor}"
        );
    }

    #[test]
    fn watch_records_only_sandbox_mode() {
        let mut watch = ModeWatch::new();
        watch.observe(&json!({"type": "turn/start", "sessionId": "s1", "data": {}}));
        assert_eq!(watch.mode_of("s1"), None);
        watch.observe(&json!({
            "type": "sandbox/mode",
            "sessionId": "s1",
            "data": {"mode": "workspace-write"},
        }));
        assert_eq!(watch.mode_of("s1"), Some("workspace-write"));
        // A later override wins, the dsh fold order.
        watch.observe(&json!({
            "type": "sandbox/mode",
            "sessionId": "s1",
            "data": {"mode": "read-only"},
        }));
        assert_eq!(watch.mode_of("s1"), Some("read-only"));
        // Malformed payloads are ignored, never a panic.
        watch.observe(&json!({"type": "sandbox/mode"}));
        watch.observe(&json!({"no": "type"}));
        assert_eq!(watch.mode_of("s1"), Some("read-only"));
    }

    #[test]
    fn section_rows_freeze_the_dsh_orders() {
        assert_eq!(
            SECTION_ROWS,
            [("tools:sdk", 5000.0, 4), ("tools:ptc-only", 800.0, 5)]
        );
    }

    #[test]
    fn ptc_only_instruction_is_verbatim() {
        assert_eq!(
            PTC_ONLY_INSTRUCTION,
            "`run_code` is the only tool you can call directly — a tool call naming any other tool fails. Reach every tool the SDK declares below from inside the program."
        );
    }

    #[test]
    fn default_sub_call_cap_matches_the_dsh_default() {
        assert_eq!(super::DEFAULT_MAX_PARALLEL_SUB_CALLS, 10);
    }
}
