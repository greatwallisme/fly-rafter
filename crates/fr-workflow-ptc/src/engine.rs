// Rust guideline compliant 2026-12-18
//! The workflow engine domain: service dispatch, run lifecycle, guest
//! callbacks, events, durable records, and background-job settlement.

use std::collections::BTreeMap;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::thread::JoinHandle;
use std::time::Duration;

use base64::Engine as _;
use fr_wire::services::{
    jobs, ptc_runtime, sandbox_policy, session_persistence, subagents, workflow as workflow_wire,
    working_directory,
};
use fr_workflow::{
    WorkerLimits, WorkflowAgentEndInfo, WorkflowAgentInfo, WorkflowError, WorkflowMeta,
    WorkflowResult, WorkflowStopReason, has_meta_statement, parse_guest_result, render_result,
    resolve_max_total_agents, resolve_provider, validate_meta,
};
use serde_json::{Value, json};

use crate::config::RowConfig;
use crate::outbound::Outbound;

/// The guest program URL template (embedded self-contained ESM bundle).
const GUEST_JS: &str = include_str!("../js/guest.js");

/// The poll interval for PTC run completion and cancellation checks.
const ENGINE_POLL_INTERVAL: Duration = Duration::from_millis(10);

/// The default max rendered result length for background job outcomes.
const DEFAULT_MAX_RESULT_CHARS: usize = 50_000;

/// The resolved engine configuration.
#[derive(Debug, Clone)]
pub struct ResolvedConfig {
    /// The default subagent provider.
    pub provider: String,
    /// Concurrent `agent()` ceiling (`0` = auto from cores).
    pub max_concurrent_agents: u64,
    /// Total `agent()` calls per run.
    pub max_total_agents: u64,
    /// Items accepted by one `parallel()`/`pipeline()` call.
    pub max_items_per_call: u64,
    /// Initial-slice VM timeout.
    pub sync_timeout_ms: u64,
}

impl From<RowConfig> for ResolvedConfig {
    fn from(config: RowConfig) -> Self {
        Self {
            provider: config.provider,
            max_concurrent_agents: config.max_concurrent_agents,
            max_total_agents: config.max_total_agents,
            max_items_per_call: config.max_items_per_call,
            sync_timeout_ms: config.sync_timeout_ms,
        }
    }
}

/// Per-run durable record state.
#[derive(Debug)]
struct RecordState {
    session_id: String,
    enabled: AtomicBool,
}

/// Background job mirror state.
#[derive(Debug)]
struct BackgroundState {
    job_id: String,
    max_result_chars: usize,
}

/// Admission and completion state for guest callback calls.
#[derive(Debug, Default)]
struct CallbackGate {
    active: usize,
    settling: bool,
}

/// Keeps one guest callback admitted until the callback returns.
struct GuestCallbackGuard<'a> {
    run: &'a Run,
}

impl Drop for GuestCallbackGuard<'_> {
    fn drop(&mut self) {
        let mut gate = self
            .run
            .callbacks
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        gate.active = gate.active.saturating_sub(1);
        let idle = gate.active == 0;
        drop(gate);
        if idle {
            self.run.callbacks_idle.notify_all();
        }
    }
}

/// One live-or-settled workflow run.
#[derive(Debug)]
struct Run {
    id: String,
    info: Value,
    meta: WorkflowMeta,
    body: String,
    args: Option<Value>,
    parent: String,
    provider: String,
    limits: WorkerLimits,
    policy_mode: String,
    policy_workspace_root: String,
    policy_session_id: Option<String>,
    program_format: String,
    sandbox_mode: Option<String>,
    cwd: Mutex<Option<String>>,
    cancel_reason: Mutex<Option<String>>,
    cancelled: AtomicBool,
    ptc_run_id: Mutex<Option<String>>,
    ptc_cancel_sent: AtomicBool,
    ptc_cancel_reported: AtomicBool,
    children: Mutex<BTreeMap<u64, String>>,
    live_agents: Mutex<BTreeMap<u64, WorkflowAgentInfo>>,
    started: AtomicU64,
    record: Option<RecordState>,
    background: Option<BackgroundState>,
    callbacks: Mutex<CallbackGate>,
    callbacks_idle: Condvar,
    release_on_settle: AtomicBool,
    outcome: Mutex<Option<WorkflowResult>>,
}

impl Run {
    fn is_cancelled(&self) -> bool {
        self.cancelled.load(Ordering::Acquire)
    }

    fn is_settling(&self) -> bool {
        self.callbacks
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .settling
    }

    fn enter_callback(&self) -> Result<GuestCallbackGuard<'_>, String> {
        let mut gate = self
            .callbacks
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if gate.settling {
            return Err("workflow run has settled".to_owned());
        }
        gate.active += 1;
        drop(gate);
        Ok(GuestCallbackGuard { run: self })
    }

    /// Rejects new guest callbacks and waits for every admitted callback to
    /// finish before the run publishes its terminal cleanup.
    fn close_callbacks(&self) {
        let mut gate = self
            .callbacks
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        gate.settling = true;
        while gate.active > 0 {
            gate = self
                .callbacks_idle
                .wait(gate)
                .unwrap_or_else(std::sync::PoisonError::into_inner);
        }
        drop(gate);
    }

    fn cancel_reason(&self) -> Option<String> {
        self.cancel_reason
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone()
    }

    fn started_count(&self) -> u64 {
        self.started.load(Ordering::Acquire)
    }

    fn append_record(&self, engine: &Engine, event_type: &str, data: &Value) {
        let Some(record) = &self.record else {
            return;
        };
        if !record.enabled.load(Ordering::Acquire) {
            return;
        }
        let payload = json!({
            "id": record.session_id,
            "type": event_type,
            "data": data,
        });
        if let Err(error) = engine.outbound.require_json(
            session_persistence::SERVICE_NAME,
            session_persistence::METHOD_SESSION_APPEND,
            &payload,
        ) {
            record.enabled.store(false, Ordering::Release);
            eprintln!(
                "tool-workflow: disabled durable record after {event_type} append failed: {error}"
            );
        }
    }

    fn mirror_append(&self, engine: &Engine, text: &str) {
        let Some(background) = &self.background else {
            return;
        };
        let _ = engine.outbound.require_json(
            jobs::SERVICE_NAME,
            jobs::METHOD_APPEND,
            &json!({
                "jobId": background.job_id,
                "text": text,
                "channel": "log",
            }),
        );
    }

    fn mirror_progress(&self, engine: &Engine, line: &str) {
        let Some(background) = &self.background else {
            return;
        };
        let _ = engine.outbound.require_json(
            jobs::SERVICE_NAME,
            jobs::METHOD_PROGRESS,
            &json!({ "jobId": background.job_id, "line": line }),
        );
    }
}

/// The engine service state.
pub struct Engine {
    config: ResolvedConfig,
    outbound: Outbound,
    program: String,
    runs: Mutex<BTreeMap<String, Arc<Run>>>,
    threads: Mutex<Vec<JoinHandle<()>>>,
    closed: AtomicBool,
}

impl std::fmt::Debug for Engine {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Engine")
            .field("config", &self.config)
            .finish_non_exhaustive()
    }
}

impl Engine {
    /// Builds the engine over the activation's outbound seam and config.
    #[must_use]
    pub fn new(config: ResolvedConfig, outbound: Outbound) -> Self {
        let encoded = base64::engine::general_purpose::STANDARD.encode(GUEST_JS.as_bytes());
        let url = format!("data:text/javascript;base64,{encoded}");
        let program = format!(
            "const {{ runWorkflowGuest }} = await import({});\nreturn await runWorkflowGuest(workflowHost);",
            serde_json::to_string(&url).unwrap_or_else(|_| "\"\"".to_owned())
        );
        Self {
            config,
            outbound,
            program,
            runs: Mutex::new(BTreeMap::new()),
            threads: Mutex::new(Vec::new()),
            closed: AtomicBool::new(false),
        }
    }

    /// Serves one `workflowEngine` method.
    ///
    /// # Errors
    ///
    /// The request validation, coded workflow refusal, or unknown-method text.
    pub fn serve(self: &Arc<Self>, method: u32, payload: &[u8]) -> Result<Vec<u8>, String> {
        let request: Value = if payload.is_empty() {
            json!({})
        } else {
            serde_json::from_slice(payload)
                .map_err(|error| format!("workflowEngine payload must be JSON: {error}"))?
        };
        let reply = match method {
            workflow_wire::METHOD_DESCRIBE => self.describe(),
            workflow_wire::METHOD_START => self.start(&request)?,
            workflow_wire::METHOD_POLL => self.poll(&request)?,
            workflow_wire::METHOD_CANCEL => self.cancel(&request)?,
            workflow_wire::METHOD_DISPOSE => self.dispose_run(&request)?,
            workflow_wire::METHOD_GUEST_BEGIN => self.guest_begin(&request)?,
            workflow_wire::METHOD_GUEST_START_CHILD => self.guest_start_child(&request)?,
            workflow_wire::METHOD_GUEST_CHILD_RESULT => self.guest_child_result(&request)?,
            workflow_wire::METHOD_GUEST_DISPOSE_CHILD => self.guest_dispose_child(&request)?,
            workflow_wire::METHOD_GUEST_PROGRESS => self.guest_progress(&request)?,
            other => return Err(format!("fr-workflow-ptc provides no method {other}")),
        };
        serde_json::to_vec(&reply)
            .map_err(|error| format!("workflowEngine reply encode failed: {error}"))
    }

    fn describe(&self) -> Value {
        json!({
            "name": "fr-workflow-ptc",
            "service": "workflowEngine",
            "abiVersion": dougong_abi::ABI_VERSION,
            "provider": self.config.provider,
            "maxTotalAgents": self.config.max_total_agents,
        })
    }

    #[expect(
        clippy::too_many_lines,
        reason = "the dsh start validation/publication order reads as one flow"
    )]
    fn start(self: &Arc<Self>, request: &Value) -> Result<Value, String> {
        if self.closed.load(Ordering::Acquire) {
            return Err("workflow engine is closing".to_owned());
        }
        let script = request
            .get("script")
            .and_then(Value::as_str)
            .ok_or_else(|| "workflow script must be a string".to_owned())?;
        let meta_value = request.get("meta").cloned().unwrap_or(Value::Null);
        let meta = validate_meta(&meta_value).map_err(|error| error.message)?;
        if has_meta_statement(script) {
            return Err(WorkflowError::new(
                "SCRIPT_PARSE",
                "workflow meta rides the `meta` request field, not the script: remove the `export const meta = {...}` statement from the body",
            )
            .message);
        }
        self.outbound
            .require_json(
                ptc_runtime::SERVICE_NAME,
                ptc_runtime::METHOD_PARSE,
                &json!({ "body": script, "name": meta.name }),
            )
            .map_err(|error| format!("workflow script does not parse: {error}"))?;
        let override_provider = match request.get("subagentProvider") {
            None | Some(Value::Null) => None,
            Some(Value::String(name)) => Some(name.as_str()),
            Some(_) => {
                return Err(
                    "workflow subagentProvider must be a non-empty normalized string".to_owned(),
                );
            }
        };
        let candidate_provider = override_provider.unwrap_or(&self.config.provider);
        let exists = self
            .provider_exists(candidate_provider)
            .map_err(|error| format!("workflow subagent provider probe failed: {error}"))?;
        let provider = resolve_provider(&self.config.provider, override_provider, exists)
            .map_err(|error| error.message)?;
        let max_total_agents =
            resolve_max_total_agents(request.get("maxTotalAgents"), self.config.max_total_agents)
                .map_err(|error| error.message)?;
        let parent = request
            .get("parent")
            .and_then(Value::as_str)
            .filter(|parent| !parent.is_empty())
            .ok_or_else(|| "workflow start requires a parent session".to_owned())?
            .to_owned();
        let args = request.get("args").cloned();
        let max_concurrent_agents = if self.config.max_concurrent_agents == 0 {
            let cores = std::thread::available_parallelism().map_or(1, |count| count.get() as u64);
            cores.saturating_sub(2).clamp(1, 16)
        } else {
            self.config.max_concurrent_agents
        };
        let limits = WorkerLimits {
            max_concurrent_agents,
            max_total_agents,
            max_items_per_call: self.config.max_items_per_call,
            sync_timeout_ms: self.config.sync_timeout_ms,
        };
        let policy = self.resolve_policy(&parent)?;
        let descriptor = self
            .outbound
            .require_json(
                ptc_runtime::SERVICE_NAME,
                ptc_runtime::METHOD_DESCRIBE,
                &json!({}),
            )
            .map_err(|error| format!("workflow-ptc activation lost ptcRuntime: {error}"))?;
        if descriptor.get("language").and_then(Value::as_str) != Some("typescript") {
            return Err("workflow-ptc requires the Node TypeScript PTC runtime".to_owned());
        }
        let program_format = descriptor
            .get("programFormat")
            .and_then(Value::as_str)
            .unwrap_or("function-body")
            .to_owned();
        let sandbox_mode = descriptor
            .get("sandboxMode")
            .and_then(Value::as_str)
            .map(str::to_owned);
        let id = uuid::Uuid::new_v4().to_string();
        let info = meta.run_info(&id);
        let record = request
            .get("record")
            .and_then(Value::as_bool)
            .unwrap_or(false)
            .then(|| RecordState {
                session_id: parent.clone(),
                enabled: AtomicBool::new(true),
            });
        let background_request = request.get("background").filter(|value| value.is_object());
        // Spawn the run thread before publishing anything: a failed spawn
        // returns before any event, durable record, or background job
        // exists. The thread waits for the constructed run, so no guest
        // callback can race the publication below.
        let (run_tx, run_rx) = std::sync::mpsc::channel::<Arc<Run>>();
        let engine = Arc::clone(self);
        let handle = match std::thread::Builder::new()
            .name("fr-workflow-run".to_owned())
            .spawn(move || {
                if let Ok(run) = run_rx.recv() {
                    drive(&engine, &run);
                }
            }) {
            Ok(handle) => handle,
            Err(error) => {
                return Err(format!("workflow run thread spawn failed: {error}"));
            }
        };
        let mut job_id = None;
        let background = if let Some(background) = background_request {
            let max_result_chars = background
                .get("maxResultChars")
                .and_then(Value::as_u64)
                .unwrap_or(DEFAULT_MAX_RESULT_CHARS as u64);
            let max_result_chars =
                usize::try_from(max_result_chars).unwrap_or(DEFAULT_MAX_RESULT_CHARS);
            let register = match self.outbound.require_json(
                jobs::SERVICE_NAME,
                jobs::METHOD_REGISTER_EXTERNAL,
                &json!({
                    "kind": "workflow",
                    "label": meta.name,
                    "owner": parent,
                    "toolCall": background.get("toolCall").cloned().unwrap_or(Value::Null),
                    "cancel": {
                        "service": workflow_wire::SERVICE_NAME,
                        "method": workflow_wire::METHOD_CANCEL,
                        "payload": {
                            "runId": id,
                            "reason": "background workflow job killed",
                        },
                    },
                }),
            ) {
                Ok(reply) => reply,
                Err(error) => {
                    drop(run_tx);
                    let _joined = handle.join();
                    return Err(error);
                }
            };
            let Some(registered) = register.get("jobId").and_then(Value::as_str) else {
                drop(run_tx);
                let _joined = handle.join();
                return Err("jobs register reply lacks jobId".to_owned());
            };
            let registered = registered.to_owned();
            job_id = Some(registered.clone());
            Some(BackgroundState {
                job_id: registered,
                max_result_chars,
            })
        } else {
            None
        };
        let run = Arc::new(Run {
            id: id.clone(),
            info: info.clone(),
            meta,
            body: script.to_owned(),
            args,
            parent,
            provider,
            limits,
            policy_mode: policy.mode,
            policy_workspace_root: policy.workspace_root,
            policy_session_id: policy.session_id,
            program_format,
            sandbox_mode,
            cwd: Mutex::new(None),
            cancel_reason: Mutex::new(None),
            cancelled: AtomicBool::new(false),
            ptc_run_id: Mutex::new(None),
            ptc_cancel_sent: AtomicBool::new(false),
            ptc_cancel_reported: AtomicBool::new(false),
            children: Mutex::new(BTreeMap::new()),
            live_agents: Mutex::new(BTreeMap::new()),
            started: AtomicU64::new(0),
            record,
            background,
            callbacks: Mutex::new(CallbackGate::default()),
            callbacks_idle: Condvar::new(),
            release_on_settle: AtomicBool::new(false),
            outcome: Mutex::new(None),
        });
        self.runs
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .insert(id.clone(), Arc::clone(&run));
        self.outbound.emit(workflow_wire::EVENT_START, &info);
        run.append_record(
            self,
            workflow_wire::RECORD_RUN_START,
            &json!({ "runId": id, "name": run.meta.name }),
        );
        if run_tx.send(Arc::clone(&run)).is_err() {
            self.runs
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .remove(&id);
            let _joined = handle.join();
            return Err("workflow run thread ended before start".to_owned());
        }
        {
            let mut threads = self
                .threads
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            threads.retain(|thread| !thread.is_finished());
            threads.push(handle);
        }
        let mut reply = json!({ "runId": id });
        if let Some(job_id) = job_id {
            reply["jobId"] = Value::String(job_id);
        }
        Ok(reply)
    }

    fn provider_exists(&self, provider: &str) -> Result<bool, String> {
        let reply = self.outbound.require_json(
            subagents::SERVICE_NAME,
            subagents::METHOD_PROVIDER_EXISTS,
            &json!({ "provider": provider }),
        )?;
        reply
            .get("exists")
            .and_then(Value::as_bool)
            .ok_or_else(|| "subagents provider-exists reply lacks exists".to_owned())
    }

    fn resolve_policy(&self, parent: &str) -> Result<Policy, String> {
        let reply = self.outbound.require_json(
            sandbox_policy::SERVICE_NAME,
            sandbox_policy::METHOD_RESOLVE,
            &json!({ "session": parent }),
        )?;
        let mode = reply
            .get("mode")
            .and_then(Value::as_str)
            .ok_or_else(|| "sandbox-policy reply lacks mode".to_owned())?
            .to_owned();
        let workspace_root = reply
            .get("workspace_root")
            .and_then(Value::as_str)
            .ok_or_else(|| "sandbox-policy reply lacks workspace_root".to_owned())?
            .to_owned();
        let session_id = reply
            .get("session_id")
            .and_then(Value::as_str)
            .map(str::to_owned)
            .or_else(|| Some(parent.to_owned()));
        Ok(Policy {
            mode,
            workspace_root,
            session_id,
        })
    }

    fn poll(&self, request: &Value) -> Result<Value, String> {
        let run_id = request
            .get("runId")
            .and_then(Value::as_str)
            .ok_or_else(|| "workflowEngine poll payload requires runId".to_owned())?;
        let run = self
            .runs
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .get(run_id)
            .cloned()
            .ok_or_else(|| format!("workflowEngine: unknown run {run_id}"))?;
        let outcome = run
            .outcome
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone();
        outcome.map_or_else(
            || Ok(json!({ "status": "running" })),
            |result| Ok(json!({ "status": "settled", "result": result })),
        )
    }

    fn cancel(&self, request: &Value) -> Result<Value, String> {
        let run_id = request
            .get("runId")
            .or_else(|| request.get("run_id"))
            .and_then(Value::as_str)
            .ok_or_else(|| "workflowEngine cancel payload requires runId".to_owned())?;
        let reason = request
            .get("reason")
            .and_then(Value::as_str)
            .unwrap_or("workflow cancelled")
            .to_owned();
        let run = self
            .runs
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .get(run_id)
            .cloned();
        if let Some(run) = run {
            cancel_run(self, &run, &reason);
        }
        Ok(json!({}))
    }

    fn dispose_run(&self, request: &Value) -> Result<Value, String> {
        let run_id = request
            .get("runId")
            .and_then(Value::as_str)
            .ok_or_else(|| "workflowEngine dispose payload requires runId".to_owned())?;
        let run = self
            .runs
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .get(run_id)
            .cloned();
        if let Some(run) = run {
            cancel_run(self, &run, "workflow disposed");
            run.release_on_settle.store(true, Ordering::Release);
            let settled = run
                .outcome
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .is_some();
            if settled {
                self.runs
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner)
                    .remove(run_id);
            }
        }
        Ok(json!({}))
    }

    fn guest_run<'a>(&'a self, request: &'a Value) -> Result<Arc<Run>, String> {
        let run_tag = request
            .get("runTag")
            .and_then(Value::as_str)
            .ok_or_else(|| "workflow guest callback requires runTag".to_owned())?;
        let run = self
            .runs
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .get(run_tag)
            .cloned()
            .ok_or_else(|| format!("workflow run {run_tag} is not active"))?;
        if run.is_cancelled() {
            return Err(run
                .cancel_reason()
                .unwrap_or_else(|| "workflow cancelled".to_owned()));
        }
        if run.is_settling() {
            return Err("workflow run has settled".to_owned());
        }
        Ok(run)
    }

    fn guest_begin(&self, request: &Value) -> Result<Value, String> {
        let run = self.guest_run(request)?;
        let _callback = run.enter_callback()?;
        let mut init = json!({
            "meta": run.meta,
            "body": run.body,
            "limits": run.limits,
        });
        if let Some(args) = &run.args {
            init["args"] = args.clone();
        }
        Ok(init)
    }

    fn guest_start_child(&self, request: &Value) -> Result<Value, String> {
        let run = self.guest_run(request)?;
        let _callback = run.enter_callback()?;
        let args = request.get("args").cloned().unwrap_or(Value::Null);
        let Some(object) = args.as_object() else {
            return Err("workflow binding requires an object".to_owned());
        };
        let prompt = object
            .get("prompt")
            .and_then(Value::as_str)
            .ok_or_else(|| "workflow prompt must be a string".to_owned())?
            .to_owned();
        let provider = optional_text(object, "provider")?;
        let model = optional_text(object, "model")?;
        let schema = match object.get("schema") {
            None | Some(Value::Null) => None,
            Some(value) => {
                if !value.is_object() {
                    return Err("workflow binding requires an object".to_owned());
                }
                fr_tools::json_schema::assert_object_json_schema(value)
                    .map_err(|error| error.to_string())?;
                Some(value.clone())
            }
        };
        let cwd = run
            .cwd
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone()
            .ok_or_else(|| "workflow directory is not ready".to_owned())?;
        let call_id = run.started.fetch_add(1, Ordering::AcqRel) + 1;
        let mut start_request = json!({
            "parentId": run.parent,
            "prompt": [{ "type": "text", "text": prompt }],
            "cwd": cwd,
        });
        if let Some(schema) = &schema {
            start_request["outputSchema"] = schema.clone();
        }
        if let Some(provider) = &provider {
            start_request["routeProvider"] = Value::String(provider.clone());
        }
        if let Some(model) = &model {
            start_request["routeModel"] = Value::String(model.clone());
        }
        let reply = self.outbound.require_json(
            subagents::SERVICE_NAME,
            subagents::METHOD_START,
            &json!({
                "provider": run.provider,
                "label": format!("{} child {}", run.meta.name, call_id),
                "delivery": "caller",
                "request": start_request,
            }),
        )?;
        let child_id = reply
            .get("childId")
            .and_then(Value::as_str)
            .ok_or_else(|| "subagents start reply lacks childId".to_owned())?
            .to_owned();
        run.children
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .insert(call_id, child_id.clone());
        if run.is_cancelled() || run.is_settling() {
            if let Err(error) = self.outbound.require_json(
                subagents::SERVICE_NAME,
                subagents::METHOD_ACTIVATION_DISPOSE,
                &json!({ "childId": child_id }),
            ) {
                eprintln!("fr: workflow-ptc: child dispose failed: {error}");
            }
            run.children
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .remove(&call_id);
            return Err("workflow child started after cancellation".to_owned());
        }
        Ok(json!({ "callId": call_id, "childId": child_id }))
    }

    fn guest_child_result(&self, request: &Value) -> Result<Value, String> {
        let run = self.guest_run(request)?;
        let _callback = run.enter_callback()?;
        let (call_id, child_id) = {
            let args = request.get("args").cloned().unwrap_or(Value::Null);
            let call_id = args
                .get("callId")
                .and_then(Value::as_u64)
                .ok_or_else(|| "workflow child call id must be an integer".to_owned())?;
            let children = run
                .children
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            let child_id = children
                .get(&call_id)
                .cloned()
                .ok_or_else(|| "workflow child call is not active".to_owned())?;
            drop(children);
            (call_id, child_id)
        };
        let _ = call_id;
        let reply = self.outbound.require_json(
            subagents::SERVICE_NAME,
            subagents::METHOD_ACTIVATION_RESULT,
            &json!({ "childId": child_id }),
        )?;
        match reply.get("status").and_then(Value::as_str) {
            Some("pending") => Ok(json!({ "pending": true })),
            Some("done") => {
                let result = reply
                    .get("result")
                    .and_then(Value::as_object)
                    .ok_or_else(|| "subagent activation result is missing".to_owned())?;
                let output = result.get("output").cloned().unwrap_or_else(|| json!([]));
                let stop_reason = result
                    .get("stopReason")
                    .and_then(Value::as_str)
                    .ok_or_else(|| "subagent activation result lacks stopReason".to_owned())?;
                let mut child = json!({
                    "output": output,
                    "stopReason": stop_reason,
                });
                if let Some(structured) = result.get("structured").filter(|value| !value.is_null())
                {
                    child["structured"] = structured.clone();
                }
                Ok(child)
            }
            _ => Err("subagent activation result reply is malformed".to_owned()),
        }
    }

    fn guest_dispose_child(&self, request: &Value) -> Result<Value, String> {
        let run = self.guest_run(request)?;
        let _callback = run.enter_callback()?;
        let call_id = request
            .get("args")
            .and_then(|args| args.get("callId"))
            .and_then(Value::as_u64)
            .ok_or_else(|| "workflow child call id must be an integer".to_owned())?;
        let child_id = run
            .children
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .remove(&call_id)
            .ok_or_else(|| "workflow child call is not active".to_owned())?;
        if let Err(error) = self.outbound.require_json(
            subagents::SERVICE_NAME,
            subagents::METHOD_ACTIVATION_DISPOSE,
            &json!({ "childId": child_id }),
        ) {
            eprintln!("fr: workflow-ptc: child dispose failed: {error}");
        }
        Ok(Value::Null)
    }

    fn guest_progress(&self, request: &Value) -> Result<Value, String> {
        let run = self.guest_run(request)?;
        let _callback = run.enter_callback()?;
        let args = request.get("args").cloned().unwrap_or(Value::Null);
        let Some(events) = args.as_array() else {
            return Err("workflow progress requires an array of events".to_owned());
        };
        let validated: Vec<ProgressEvent> = events
            .iter()
            .map(validate_progress)
            .collect::<Result<Vec<_>, _>>()?;
        for event in validated {
            self.apply_progress(&run, event);
        }
        Ok(Value::Null)
    }

    fn apply_progress(&self, run: &Run, event: ProgressEvent) {
        match event {
            ProgressEvent::Phase(title) => {
                self.outbound.emit(
                    workflow_wire::EVENT_PHASE,
                    &json!({ "info": run.info, "title": title }),
                );
                run.mirror_progress(self, &title);
                run.mirror_append(self, &format!("▸ {title}\n"));
            }
            ProgressEvent::Log(message) => {
                self.outbound.emit(
                    workflow_wire::EVENT_LOG,
                    &json!({ "info": run.info, "message": message }),
                );
                run.mirror_append(self, &format!("{message}\n"));
            }
            ProgressEvent::AgentStart(info) => {
                run.live_agents
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner)
                    .insert(info.seq, info.clone());
                self.outbound.emit(
                    workflow_wire::EVENT_AGENT_START,
                    &json!({ "info": run.info, "agent": info }),
                );
                let mut data = json!({
                    "runId": run.id,
                    "seq": info.seq,
                    "label": info.label,
                    "childId": info.child_id,
                });
                if let Some(phase) = &info.phase {
                    data["phase"] = Value::String(phase.clone());
                }
                run.append_record(self, workflow_wire::RECORD_AGENT_START, &data);
                run.mirror_append(
                    self,
                    &format!("agent #{} {} started\n", info.seq, info.label),
                );
            }
            ProgressEvent::AgentEnd(info) => {
                let observed = run
                    .live_agents
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner)
                    .remove(&info.seq)
                    .is_some();
                if !observed {
                    return;
                }
                self.outbound.emit(
                    workflow_wire::EVENT_AGENT_END,
                    &json!({ "info": run.info, "agent": info }),
                );
                run.append_record(
                    self,
                    workflow_wire::RECORD_AGENT_END,
                    &json!({ "runId": run.id, "seq": info.seq, "outcome": info.outcome }),
                );
                run.mirror_append(self, &format!("agent #{} {}\n", info.seq, info.outcome));
            }
        }
    }

    /// Cancels every live run and joins every run thread (teardown).
    pub fn dispose_all(self: &Arc<Self>) {
        self.closed.store(true, Ordering::Release);
        let runs: Vec<Arc<Run>> = self
            .runs
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .values()
            .cloned()
            .collect();
        for run in &runs {
            cancel_run(self, run, "workflow engine disposed");
        }
        let threads: Vec<JoinHandle<()>> = {
            let mut threads = self
                .threads
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            std::mem::take(&mut *threads)
        };
        for thread in threads {
            let _joined = thread.join();
        }
        self.runs
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clear();
    }
}

/// The resolved policy snapshot.
struct Policy {
    mode: String,
    workspace_root: String,
    session_id: Option<String>,
}

/// One validated progress event.
enum ProgressEvent {
    Phase(String),
    Log(String),
    AgentStart(WorkflowAgentInfo),
    AgentEnd(WorkflowAgentEndInfo),
}

fn optional_text(
    object: &serde_json::Map<String, Value>,
    key: &str,
) -> Result<Option<String>, String> {
    match object.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::String(text)) => Ok(Some(text.clone())),
        Some(_) => Err(format!("workflow {key} must be a string")),
    }
}

fn validate_progress(value: &Value) -> Result<ProgressEvent, String> {
    let Some(event) = value.as_object() else {
        return Err("workflow binding requires an object".to_owned());
    };
    match event.get("type").and_then(Value::as_str) {
        Some("phase") => {
            let title = event
                .get("title")
                .and_then(Value::as_str)
                .ok_or_else(|| "workflow phase must be a string".to_owned())?;
            Ok(ProgressEvent::Phase(title.to_owned()))
        }
        Some("log") => {
            let message = event
                .get("message")
                .and_then(Value::as_str)
                .ok_or_else(|| "workflow log must be a string".to_owned())?;
            Ok(ProgressEvent::Log(message.to_owned()))
        }
        Some("agent-start") => {
            let info = validate_agent_info(event.get("info"), false)?;
            let WorkflowAgentEndOrInfo::Start(info) = info else {
                unreachable!("non-end validation returns start info");
            };
            Ok(ProgressEvent::AgentStart(info.into_info()))
        }
        Some("agent-end") => {
            let info = validate_agent_info(event.get("info"), true)?;
            let WorkflowAgentEndOrInfo::End(info) = info else {
                unreachable!("end validation returns end info");
            };
            Ok(ProgressEvent::AgentEnd(info.into_end()))
        }
        _ => Err("invalid workflow progress event".to_owned()),
    }
}

enum WorkflowAgentEndOrInfo {
    Start(AgentInfoFields),
    End(AgentEndFields),
}

struct AgentInfoFields {
    seq: u64,
    label: String,
    phase: Option<String>,
    child_id: String,
}

impl AgentInfoFields {
    fn into_info(self) -> WorkflowAgentInfo {
        WorkflowAgentInfo {
            seq: self.seq,
            label: self.label,
            phase: self.phase,
            child_id: self.child_id,
        }
    }
}

struct AgentEndFields {
    seq: u64,
    label: String,
    phase: Option<String>,
    child_id: String,
    outcome: String,
}

impl AgentEndFields {
    fn into_end(self) -> WorkflowAgentEndInfo {
        WorkflowAgentEndInfo {
            seq: self.seq,
            label: self.label,
            phase: self.phase,
            child_id: self.child_id,
            outcome: self.outcome,
        }
    }
}

fn validate_agent_info(value: Option<&Value>, end: bool) -> Result<WorkflowAgentEndOrInfo, String> {
    let Some(info) = value.and_then(Value::as_object) else {
        return Err("workflow binding requires an object".to_owned());
    };
    let seq = info
        .get("seq")
        .and_then(Value::as_u64)
        .filter(|seq| *seq >= 1 && *seq <= 9_007_199_254_740_991)
        .ok_or_else(|| "workflow agent sequence must be a positive integer".to_owned())?;
    let label = info
        .get("label")
        .and_then(Value::as_str)
        .ok_or_else(|| "workflow agent label must be a string".to_owned())?
        .to_owned();
    let child_id = info
        .get("childId")
        .and_then(Value::as_str)
        .ok_or_else(|| "workflow child id must be a string".to_owned())?
        .to_owned();
    let phase = match info.get("phase") {
        None => None,
        Some(Value::String(phase)) => Some(phase.clone()),
        Some(_) => return Err("workflow agent phase must be a string".to_owned()),
    };
    if end {
        let outcome = match info.get("outcome").and_then(Value::as_str) {
            Some(word @ ("completed" | "failed" | "cancelled")) => word.to_owned(),
            _ => return Err("invalid workflow agent outcome".to_owned()),
        };
        Ok(WorkflowAgentEndOrInfo::End(AgentEndFields {
            seq,
            label,
            phase,
            child_id,
            outcome,
        }))
    } else {
        Ok(WorkflowAgentEndOrInfo::Start(AgentInfoFields {
            seq,
            label,
            phase,
            child_id,
        }))
    }
}

/// Cancels one run (first reason wins) and signals the PTC runtime.
fn cancel_run(engine: &Engine, run: &Run, reason: &str) {
    let first = {
        let mut slot = run
            .cancel_reason
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if slot.is_none() {
            *slot = Some(reason.to_owned());
            drop(slot);
            run.cancelled.store(true, Ordering::Release);
            true
        } else {
            false
        }
    };
    if !first {
        return;
    }
    let ptc_id = run
        .ptc_run_id
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .clone();
    if let Some(ptc_id) = ptc_id {
        send_ptc_cancel(engine, run, &ptc_id, reason);
    }
}

fn send_ptc_cancel(engine: &Engine, run: &Run, ptc_id: &str, reason: &str) {
    if run.ptc_cancel_sent.swap(true, Ordering::AcqRel) {
        return;
    }
    if let Err(error) = engine.outbound.require_json(
        ptc_runtime::SERVICE_NAME,
        ptc_runtime::METHOD_CANCEL,
        &json!({ "run_id": ptc_id, "reason": reason }),
    ) {
        run.ptc_cancel_sent.store(false, Ordering::Release);
        if !run.ptc_cancel_reported.swap(true, Ordering::AcqRel) {
            eprintln!("fr: workflow-ptc: cancel request failed: {error}");
        }
    }
}

/// The run's driving thread: resolve the directory, start the PTC guest,
/// poll until settlement, then finalize cleanup/events/records/job.
fn drive(engine: &Engine, run: &Run) {
    let outcome = execute_run(engine, run);
    // dsh's catch arm lets cancellation win over every runtime error before
    // settlement; keep that priority even when the failure happens before
    // the poll loop.
    let outcome = if run.is_cancelled() {
        cancelled_result_if_any(run).unwrap_or(outcome)
    } else {
        outcome
    };
    finalize(engine, run, outcome);
}

#[expect(
    clippy::too_many_lines,
    reason = "the run's directory/PTC/poll/result sequence reads as one drive flow"
)]
fn execute_run(engine: &Engine, run: &Run) -> WorkflowResult {
    let cwd = match engine.outbound.require_json(
        working_directory::SERVICE_NAME,
        working_directory::METHOD_ENSURE,
        &json!({ "agent": run.parent }),
    ) {
        Ok(reply) => match reply.get("cwd").and_then(Value::as_str) {
            Some(cwd) => cwd.to_owned(),
            None => {
                return error_result(run, "working-directory reply lacks cwd");
            }
        },
        Err(error) => return error_result(run, error),
    };
    *run.cwd
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner) = Some(cwd.clone());
    if let Some(result) = cancelled_result_if_any(run) {
        return result;
    }
    if run.sandbox_mode.is_none() && run.policy_mode != "danger-full-access" {
        return error_result(
            run,
            format!(
                "workflow runtime cannot enforce the {} file policy",
                run.policy_mode
            ),
        );
    }
    let program = if run.program_format == "repl" {
        format!("await (async () => {{\n{}\n}})()", engine.program)
    } else {
        engine.program.clone()
    };
    let start_request = json!({
        "runTag": run.id,
        "program": program,
        "bindings": [{
            "global": "workflowHost",
            "functions": {
                "begin": {
                    "service": workflow_wire::SERVICE_NAME,
                    "method": workflow_wire::METHOD_GUEST_BEGIN,
                },
                "startChild": {
                    "service": workflow_wire::SERVICE_NAME,
                    "method": workflow_wire::METHOD_GUEST_START_CHILD,
                },
                "childResult": {
                    "service": workflow_wire::SERVICE_NAME,
                    "method": workflow_wire::METHOD_GUEST_CHILD_RESULT,
                    "wait": true,
                },
                "disposeChild": {
                    "service": workflow_wire::SERVICE_NAME,
                    "method": workflow_wire::METHOD_GUEST_DISPOSE_CHILD,
                },
                "progress": {
                    "service": workflow_wire::SERVICE_NAME,
                    "method": workflow_wire::METHOD_GUEST_PROGRESS,
                },
            },
        }],
        "cwd": cwd,
        "timeout_ms": Value::Null,
        "policy": {
            "mode": run.policy_mode,
            "workspace_root": run.policy_workspace_root,
            "session_id": run.policy_session_id,
        },
    });
    let started = match engine.outbound.require_json(
        ptc_runtime::SERVICE_NAME,
        ptc_runtime::METHOD_START,
        &start_request,
    ) {
        Ok(reply) => reply,
        Err(error) => return error_result(run, error),
    };
    let ptc_id = match started.get("run_id").and_then(Value::as_str) {
        Some(id) => id.to_owned(),
        None => return error_result(run, "ptcRuntime start reply lacks run_id"),
    };
    *run.ptc_run_id
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner) = Some(ptc_id.clone());
    let ptc_outcome = loop {
        if run.is_cancelled() {
            send_ptc_cancel(
                engine,
                run,
                &ptc_id,
                run.cancel_reason()
                    .as_deref()
                    .unwrap_or("workflow cancelled"),
            );
        }
        match engine.outbound.require_json(
            ptc_runtime::SERVICE_NAME,
            ptc_runtime::METHOD_POLL,
            &json!({ "run_id": ptc_id }),
        ) {
            Ok(reply) => match reply.get("status").and_then(Value::as_str) {
                Some("pending") => {}
                Some("done") => break reply.get("outcome").cloned().unwrap_or(Value::Null),
                _ => return error_result(run, "ptcRuntime poll reply is malformed"),
            },
            Err(error) => return error_result(run, error),
        }
        let _outcome = fr_timeout::WaitToken::new().wait_for(ENGINE_POLL_INTERVAL);
    };
    if let Some(result) = cancelled_result_if_any(run) {
        return result;
    }
    if let Some(error) = ptc_outcome.get("error").and_then(Value::as_object) {
        let kind = error
            .get("kind")
            .and_then(Value::as_str)
            .unwrap_or("unknown");
        let message = error
            .get("message")
            .and_then(Value::as_str)
            .unwrap_or("unknown error");
        return error_result(
            run,
            format!("workflow execution failed ({kind}): {message}"),
        );
    }
    let Some(value) = ptc_outcome.get("value") else {
        return error_result(
            run,
            "workflow execution failed (invalid-output): program produced no value",
        );
    };
    match parse_guest_result(value) {
        Ok(result) => result,
        Err(error) => error_result(run, error),
    }
}

fn cancelled_result_if_any(run: &Run) -> Option<WorkflowResult> {
    let reason = run.cancel_reason()?;
    Some(WorkflowResult {
        value: Value::Null,
        stop_reason: WorkflowStopReason::Cancelled,
        error: Some(format!("workflow run cancelled: {reason}")),
        agents_started: run.started_count(),
    })
}

fn error_result(run: &Run, error: impl Into<String>) -> WorkflowResult {
    WorkflowResult {
        value: Value::Null,
        stop_reason: WorkflowStopReason::Error,
        error: Some(error.into()),
        agents_started: run.started_count(),
    }
}

fn finalize(engine: &Engine, run: &Run, result: WorkflowResult) {
    run.close_callbacks();
    let remaining: Vec<(u64, String)> = {
        let mut children = run
            .children
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        std::mem::take(&mut *children).into_iter().collect()
    };
    for (_, child_id) in remaining {
        if let Err(error) = engine.outbound.require_json(
            subagents::SERVICE_NAME,
            subagents::METHOD_ACTIVATION_DISPOSE,
            &json!({ "childId": child_id }),
        ) {
            eprintln!("fr: workflow-ptc: child dispose failed: {error}");
        }
    }
    let live: Vec<WorkflowAgentInfo> = {
        let mut agents = run
            .live_agents
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        std::mem::take(&mut *agents).into_values().collect()
    };
    for info in live {
        let end = WorkflowAgentEndInfo {
            seq: info.seq,
            label: info.label,
            phase: info.phase,
            child_id: info.child_id,
            outcome: "cancelled".to_owned(),
        };
        engine.outbound.emit(
            workflow_wire::EVENT_AGENT_END,
            &json!({ "info": run.info, "agent": end }),
        );
        run.append_record(
            engine,
            workflow_wire::RECORD_AGENT_END,
            &json!({ "runId": run.id, "seq": end.seq, "outcome": end.outcome }),
        );
        run.mirror_append(engine, &format!("agent #{} {}\n", end.seq, end.outcome));
    }
    engine.outbound.emit(
        workflow_wire::EVENT_END,
        &json!({ "info": run.info, "result": result.info() }),
    );
    run.append_record(
        engine,
        workflow_wire::RECORD_RUN_END,
        &json!({
            "runId": run.id,
            "stopReason": result.stop_reason.as_str(),
        }),
    );
    if let Some(background) = &run.background {
        let outcome = job_outcome(&result, &run.meta.name, background.max_result_chars);
        if let Err(error) = engine.outbound.require_json(
            jobs::SERVICE_NAME,
            jobs::METHOD_SETTLE,
            &json!({ "jobId": background.job_id, "outcome": outcome }),
        ) {
            eprintln!("fr: workflow-ptc: background job settle failed: {error}");
        }
    }
    *run.outcome
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner) = Some(result);
    if run.background.is_some() || run.release_on_settle.load(Ordering::Acquire) {
        engine
            .runs
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .remove(&run.id);
    }
}

fn job_outcome(result: &WorkflowResult, name: &str, max_result_chars: usize) -> Value {
    match result.stop_reason {
        WorkflowStopReason::Completed => {
            let count = result.agents_started;
            let agents = if count == 1 { "agent" } else { "agents" };
            json!({
                "status": "completed",
                "detail": format!("{count} {agents}"),
                "result": render_result(name, count, &result.value, max_result_chars),
            })
        }
        WorkflowStopReason::Cancelled => json!({ "status": "killed" }),
        WorkflowStopReason::Error => json!({
            "status": "failed",
            "detail": result.error.as_deref().unwrap_or("unknown error"),
        }),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn test_engine() -> Arc<Engine> {
        Arc::new(Engine::new(
            ResolvedConfig::from(RowConfig::default()),
            Outbound::new(fr_wire::vtable::inert_host_exports()),
        ))
    }

    fn test_run(id: &str) -> Run {
        Run {
            id: id.to_owned(),
            info: json!({
                "id": id,
                "meta": {"name": "flow", "description": "test flow"},
            }),
            meta: WorkflowMeta {
                name: "flow".to_owned(),
                description: "test flow".to_owned(),
                when_to_use: None,
                phases: None,
            },
            body: "return 1".to_owned(),
            args: Some(json!({"items": [1, 2]})),
            parent: "parent-1".to_owned(),
            provider: "spawn".to_owned(),
            limits: WorkerLimits {
                max_concurrent_agents: 2,
                max_total_agents: 10,
                max_items_per_call: 32,
                sync_timeout_ms: 5_000,
            },
            policy_mode: "workspace-write".to_owned(),
            policy_workspace_root: "/ws".to_owned(),
            policy_session_id: Some("parent-1".to_owned()),
            program_format: "function-body".to_owned(),
            sandbox_mode: Some("workspace-write".to_owned()),
            cwd: Mutex::new(None),
            cancel_reason: Mutex::new(None),
            cancelled: AtomicBool::new(false),
            ptc_run_id: Mutex::new(None),
            ptc_cancel_sent: AtomicBool::new(false),
            ptc_cancel_reported: AtomicBool::new(false),
            children: Mutex::new(BTreeMap::new()),
            live_agents: Mutex::new(BTreeMap::new()),
            started: AtomicU64::new(0),
            record: None,
            background: None,
            callbacks: Mutex::new(CallbackGate::default()),
            callbacks_idle: Condvar::new(),
            release_on_settle: AtomicBool::new(false),
            outcome: Mutex::new(None),
        }
    }

    #[test]
    fn early_dispose_releases_the_run_when_it_finally_settles() {
        let engine = test_engine();
        let run = Arc::new(test_run("run-early"));
        engine
            .runs
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .insert("run-early".to_owned(), Arc::clone(&run));
        engine
            .dispose_run(&json!({"runId": "run-early"}))
            .expect("early dispose");
        assert!(
            engine
                .runs
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .contains_key("run-early"),
            "a running run stays addressable until it settles"
        );
        finalize(
            &engine,
            &run,
            WorkflowResult {
                value: Value::Null,
                stop_reason: WorkflowStopReason::Cancelled,
                error: Some("workflow run cancelled: workflow disposed".to_owned()),
                agents_started: 0,
            },
        );
        assert!(
            engine
                .runs
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .is_empty(),
            "the early dispose request releases the run after settlement"
        );
    }

    #[test]
    fn start_rejects_closed_and_malformed_requests_before_outbound_calls() {
        let engine = test_engine();
        assert!(
            engine
                .start(&json!({"script": "return 1", "meta": {"name": "a", "description": "b"}}))
                .unwrap_err()
                .starts_with("workflow script does not parse:")
        );
        // The inert host refuses the ptcRuntime parse call, which proves the
        // request crossed the early validation ladder; the closed arm and
        // shape/meta refusals stay synchronous.
        let closed = test_engine();
        closed.closed.store(true, Ordering::Release);
        assert_eq!(
            closed
                .start(&json!({"script": "return 1", "meta": {"name": "a", "description": "b"}}))
                .unwrap_err(),
            "workflow engine is closing"
        );
        assert_eq!(
            engine.start(&json!({})).unwrap_err(),
            "workflow script must be a string"
        );
        assert!(
            engine
                .start(&json!({"script": "return 1", "meta": {"name": ""}}))
                .unwrap_err()
                .contains("meta.name must be a non-empty string")
        );
        assert_eq!(
            engine
                .start(&json!({
                    "script": "export const meta = {}",
                    "meta": {"name": "a", "description": "b"},
                    "parent": "p",
                }))
                .unwrap_err(),
            "workflow meta rides the `meta` request field, not the script: remove the `export const meta = {...}` statement from the body"
        );
    }

    #[test]
    fn describe_reports_provider_and_cap() {
        let engine = test_engine();
        let reply: Value = serde_json::from_slice(
            &engine
                .serve(workflow_wire::METHOD_DESCRIBE, &[])
                .expect("describe"),
        )
        .expect("json");
        assert_eq!(reply["service"], "workflowEngine");
        assert_eq!(reply["provider"], "spawn");
        assert_eq!(reply["maxTotalAgents"], 1_000);
    }

    #[test]
    fn guest_begin_and_progress_expose_state_and_validate_events() {
        let engine = test_engine();
        let run = Arc::new(test_run("run-1"));
        engine
            .runs
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .insert("run-1".to_owned(), Arc::clone(&run));
        let init = engine
            .guest_begin(&json!({"runTag": "run-1", "args": {}}))
            .expect("begin");
        assert_eq!(init["meta"]["name"], "flow");
        assert_eq!(init["body"], "return 1");
        assert_eq!(init["args"], json!({"items": [1, 2]}));
        assert_eq!(init["limits"]["maxTotalAgents"], 10);
        engine
            .guest_progress(&json!({
                "runTag": "run-1",
                "args": [
                    {"type": "phase", "title": "Scan"},
                    {"type": "log", "message": "working"},
                    {"type": "agent-start", "info": {"seq": 1, "label": "one", "childId": "c1"}},
                    {"type": "agent-end", "info": {"seq": 1, "label": "one", "childId": "c1", "outcome": "completed"}},
                ],
            }))
            .expect("progress");
        assert!(
            run.live_agents
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .is_empty()
        );
        assert_eq!(
            engine
                .guest_progress(&json!({"runTag": "run-1", "args": [{"type": "bogus"}]}))
                .unwrap_err(),
            "invalid workflow progress event"
        );
    }

    #[test]
    fn cancel_uses_first_reason_and_dispose_removes_settled_runs() {
        let engine = test_engine();
        let run = Arc::new(test_run("run-1"));
        engine
            .runs
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .insert("run-1".to_owned(), run);
        engine
            .cancel(&json!({"runId": "run-1", "reason": "first"}))
            .expect("cancel");
        engine
            .cancel(&json!({"runId": "run-2"}))
            .expect("unknown cancel is idempotent");
        {
            let run = engine
                .runs
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .get("run-1")
                .cloned()
                .expect("run");
            assert_eq!(run.cancel_reason().as_deref(), Some("first"));
            assert!(run.is_cancelled());
            *run.outcome
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner) = Some(WorkflowResult {
                value: Value::Null,
                stop_reason: WorkflowStopReason::Cancelled,
                error: Some("workflow run cancelled: first".to_owned()),
                agents_started: 0,
            });
        }
        engine
            .dispose_run(&json!({"runId": "run-1"}))
            .expect("dispose");
        engine
            .dispose_run(&json!({"runId": "run-1"}))
            .expect("idempotent dispose");
        assert!(
            engine
                .runs
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .is_empty()
        );
    }

    #[test]
    fn record_append_failure_disables_further_records() {
        let engine = test_engine();
        let mut run = test_run("run-1");
        run.record = Some(RecordState {
            session_id: "parent-1".to_owned(),
            enabled: AtomicBool::new(true),
        });
        run.append_record(&engine, workflow_wire::RECORD_RUN_START, &json!({}));
        assert!(
            !run.record
                .as_ref()
                .expect("record")
                .enabled
                .load(Ordering::Acquire)
        );
    }

    #[test]
    fn cancellation_wins_over_runtime_errors() {
        let engine = test_engine();
        let run = Arc::new(test_run("run-cancelled"));
        cancel_run(&engine, &run, "stop requested");
        drive(&engine, &run);
        let outcome = run
            .outcome
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone()
            .expect("drive settles the run");
        assert_eq!(outcome.stop_reason, WorkflowStopReason::Cancelled);
        assert_eq!(
            outcome.error.as_deref(),
            Some("workflow run cancelled: stop requested")
        );
    }

    #[test]
    fn finalize_waits_for_inflight_guest_callbacks_and_rejects_new_ones() {
        let engine = test_engine();
        let run = Arc::new(test_run("run-callbacks"));
        let guard = run.enter_callback().expect("callback admitted");
        let worker_engine = Arc::clone(&engine);
        let worker_run = Arc::clone(&run);
        let worker = std::thread::spawn(move || {
            finalize(
                &worker_engine,
                &worker_run,
                WorkflowResult {
                    value: json!("ok"),
                    stop_reason: WorkflowStopReason::Completed,
                    error: None,
                    agents_started: 0,
                },
            );
        });
        while !run.is_settling() {
            std::thread::yield_now();
        }
        assert!(
            run.outcome
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .is_none(),
            "finalize waits for the admitted callback"
        );
        assert!(
            run.enter_callback().is_err(),
            "new guest callbacks are rejected during settling"
        );
        drop(guard);
        worker.join().expect("finalize worker joins");
        assert!(
            run.outcome
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .is_some(),
            "finalize completes after the callback returns"
        );
    }

    #[test]
    fn guest_dispose_failure_is_contained_and_removes_child() {
        let engine = test_engine();
        let run = Arc::new(test_run("run-dispose"));
        run.children
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .insert(7, "child-1".to_owned());
        engine
            .runs
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .insert("run-dispose".to_owned(), Arc::clone(&run));
        let reply = engine
            .guest_dispose_child(&json!({"runTag": "run-dispose", "args": {"callId": 7}}))
            .expect("child dispose failure is logged, not propagated");
        assert_eq!(reply, Value::Null);
        assert!(
            run.children
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .is_empty()
        );
    }

    #[test]
    fn failed_ptc_cancel_is_retried_on_the_next_loop() {
        let engine = test_engine();
        let run = test_run("run-cancel-retry");
        send_ptc_cancel(&engine, &run, "ptc-1", "stop");
        assert!(
            !run.ptc_cancel_sent.load(Ordering::Acquire),
            "a failed cancel stays eligible for retry"
        );
        assert!(
            run.ptc_cancel_reported.load(Ordering::Acquire),
            "the failure is reported once"
        );
        send_ptc_cancel(&engine, &run, "ptc-1", "stop");
        assert!(!run.ptc_cancel_sent.load(Ordering::Acquire));
    }

    #[test]
    fn job_outcomes_map_the_three_stop_reasons() {
        let completed = WorkflowResult {
            value: json!({"ok": true}),
            stop_reason: WorkflowStopReason::Completed,
            error: None,
            agents_started: 1,
        };
        let outcome = job_outcome(&completed, "flow", 50_000);
        assert_eq!(outcome["status"], json!("completed"));
        assert_eq!(outcome["detail"], json!("1 agent"));
        assert!(
            outcome["result"]
                .as_str()
                .unwrap()
                .contains("workflow \"flow\" completed (1 agent)")
        );
        let cancelled = WorkflowResult {
            value: Value::Null,
            stop_reason: WorkflowStopReason::Cancelled,
            error: Some("why".to_owned()),
            agents_started: 0,
        };
        assert_eq!(
            job_outcome(&cancelled, "flow", 50_000),
            json!({"status":"killed"})
        );
        let failed = WorkflowResult {
            value: Value::Null,
            stop_reason: WorkflowStopReason::Error,
            error: Some("boom".to_owned()),
            agents_started: 0,
        };
        assert_eq!(
            job_outcome(&failed, "flow", 50_000),
            json!({"status":"failed","detail":"boom"})
        );
    }

    #[test]
    fn progress_validation_matches_host_messages() {
        assert_eq!(
            validate_progress(&json!(null)).err().unwrap(),
            "workflow binding requires an object"
        );
        assert_eq!(
            validate_progress(&json!({"type":"unknown"})).err().unwrap(),
            "invalid workflow progress event"
        );
        assert_eq!(
            validate_progress(&json!({"type":"agent-start","info":{"seq":0}}))
                .err()
                .unwrap(),
            "workflow agent sequence must be a positive integer"
        );
        assert_eq!(
            validate_progress(&json!({"type":"agent-end","info":{"seq":1,"label":"x","childId":"c","outcome":"bad"}}))
                .err()
                .unwrap(),
            "invalid workflow agent outcome"
        );
    }
}
