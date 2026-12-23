// Rust guideline compliant 2026-12-18
//! The workflow engine domain: service dispatch, run lifecycle, guest
//! callbacks, events, durable records, and background-job settlement.

use std::collections::BTreeMap;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::thread::JoinHandle;
use std::time::Duration;

use base64::Engine as _;
use fr_wire::services::{jobs, ptc_runtime, sandbox_policy, subagents, workflow as workflow_wire};
use fr_workflow::{
    WorkerLimits, WorkflowAgentInfo, WorkflowError, WorkflowMeta, WorkflowResult,
    has_meta_statement, resolve_max_total_agents, resolve_provider, validate_meta,
};
use serde_json::{Value, json};

use crate::config::RowConfig;
use crate::outbound::Outbound;

mod control;
mod records;
mod run;
use records::{BackgroundState, ProgressEvent, RecordState, optional_text, validate_progress};
use run::{cancel_run, drive};

/// The guest program URL template (embedded self-contained ESM bundle).
const GUEST_JS: &str = include_str!("../js/guest.js");

/// The poll interval for PTC run completion and cancellation checks.
pub(super) const ENGINE_POLL_INTERVAL: Duration = Duration::from_millis(10);

/// The default max rendered result length for background job outcomes.
const DEFAULT_MAX_RESULT_CHARS: usize = 50_000;

/// The cap on progress events buffered while a run is paused.
const MAX_PENDING_PROGRESS_EVENTS: usize = 4_096;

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

/// One guest agent call's restartable request state.
#[derive(Debug)]
struct AgentCall {
    /// The subagent start label (stable across restarts).
    label: String,
    /// The child session currently serving this call.
    child_id: String,
    /// The original subagent start request (prompt/routes/schema/cwd).
    start_request: Value,
    /// The guest-assigned sequence number, once progress reported it.
    seq: Option<u64>,
    /// The 1-based attempt count (incremented per restart).
    attempt: u32,
    /// Whether the current child's result was delivered to the guest.
    result_delivered: bool,
    /// Whether the operator stopped the current attempt.
    stopped: bool,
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
    paused: Mutex<bool>,
    pause_cv: Condvar,
    progress_gate: Mutex<()>,
    pending_progress: Mutex<Vec<ProgressEvent>>,
    ptc_run_id: Mutex<Option<String>>,
    ptc_cancel_sent: AtomicBool,
    ptc_cancel_reported: AtomicBool,
    children: Mutex<BTreeMap<u64, String>>,
    calls: Mutex<BTreeMap<u64, AgentCall>>,
    retired_children: Mutex<Vec<String>>,
    attempts: Mutex<BTreeMap<u64, u32>>,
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

    fn is_paused(&self) -> bool {
        *self
            .paused
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    fn is_settling(&self) -> bool {
        self.callbacks
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .settling
    }

    /// Parks one guest callback while the run is paused, waking on resume,
    /// cancellation, or settlement.
    fn wait_unpaused(&self) -> Result<(), String> {
        let mut paused = self
            .paused
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        while *paused {
            if self.is_cancelled() {
                return Err("workflow run cancelled".to_owned());
            }
            if self.is_settling() {
                return Err("workflow run has settled".to_owned());
            }
            paused = self
                .pause_cv
                .wait(paused)
                .unwrap_or_else(std::sync::PoisonError::into_inner);
        }
        drop(paused);
        if self.is_cancelled() {
            return Err("workflow run cancelled".to_owned());
        }
        if self.is_settling() {
            return Err("workflow run has settled".to_owned());
        }
        Ok(())
    }

    fn set_paused(&self, paused: bool) {
        *self
            .paused
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = paused;
        self.pause_cv.notify_all();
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
    /// finish before the run publishes its terminal cleanup. Settlement is
    /// announced under the paused mutex so a parked `wait_unpaused` waiter
    /// cannot miss the wakeup.
    fn close_callbacks(&self) {
        {
            let _paused = self
                .paused
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            let mut gate = self
                .callbacks
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            gate.settling = true;
            drop(gate);
        }
        self.pause_cv.notify_all();
        let mut gate = self
            .callbacks
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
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
            workflow_wire::METHOD_PAUSE => self.pause_run(&request)?,
            workflow_wire::METHOD_RESUME => self.resume_run(&request)?,
            workflow_wire::METHOD_STOP_AGENT => self.stop_agent(&request)?,
            workflow_wire::METHOD_RESTART_AGENT => self.restart_agent(&request)?,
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
            calls: Mutex::new(BTreeMap::new()),
            retired_children: Mutex::new(Vec::new()),
            attempts: Mutex::new(BTreeMap::new()),
            paused: Mutex::new(false),
            pause_cv: Condvar::new(),
            progress_gate: Mutex::new(()),
            pending_progress: Mutex::new(Vec::new()),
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
        run.append_record(
            self,
            workflow_wire::OBS_RUN,
            &json!({
                "runId": id,
                "name": run.meta.name,
                "meta": &run.meta,
                "script": run.body,
                "provider": run.provider,
                "limits": run.limits,
            }),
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
        run.wait_unpaused()?;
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
        run.calls
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .insert(
                call_id,
                AgentCall {
                    label: format!("{} child {}", run.meta.name, call_id),
                    child_id: child_id.clone(),
                    start_request,
                    seq: None,
                    attempt: 1,
                    result_delivered: false,
                    stopped: false,
                },
            );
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
            run.calls
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .remove(&call_id);
            return Err("workflow child started after cancellation".to_owned());
        }
        Ok(json!({ "callId": call_id, "childId": child_id }))
    }

    #[expect(
        clippy::significant_drop_tightening,
        reason = "the calls lock serializes result delivery against restart"
    )]
    fn guest_child_result(&self, request: &Value) -> Result<Value, String> {
        let run = self.guest_run(request)?;
        let _callback = run.enter_callback()?;
        let args = request.get("args").cloned().unwrap_or(Value::Null);
        let call_id = args
            .get("callId")
            .and_then(Value::as_u64)
            .ok_or_else(|| "workflow child call id must be an integer".to_owned())?;
        if run.is_paused() {
            return Ok(json!({ "pending": true }));
        }
        let mut calls = run
            .calls
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let child_id = match calls.get(&call_id) {
            Some(call) => call.child_id.clone(),
            None => run
                .children
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .get(&call_id)
                .cloned()
                .ok_or_else(|| "workflow child call is not active".to_owned())?,
        };
        let reply = self.outbound.require_json(
            subagents::SERVICE_NAME,
            subagents::METHOD_ACTIVATION_RESULT,
            &json!({ "childId": child_id }),
        )?;
        if run.is_paused() {
            return Ok(json!({ "pending": true }));
        }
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
                if let Some(call) = calls.get_mut(&call_id) {
                    call.result_delivered = true;
                }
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
        run.calls
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .remove(&call_id);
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
        let _gate = run
            .progress_gate
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if run.is_paused() {
            let mut pending = run
                .pending_progress
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            let total = pending.len().saturating_add(validated.len());
            if total > MAX_PENDING_PROGRESS_EVENTS {
                let overflow = total - MAX_PENDING_PROGRESS_EVENTS;
                let drain_pending = overflow.min(pending.len());
                pending.drain(..drain_pending);
                let drop_new = overflow - drain_pending;
                if drop_new > 0 {
                    let mut validated = validated;
                    validated.drain(..drop_new.min(validated.len()));
                    pending.extend(validated);
                    return Ok(Value::Null);
                }
            }
            pending.extend(validated);
            drop(pending);
            return Ok(Value::Null);
        }
        for event in validated {
            self.apply_progress(&run, event);
        }
        Ok(Value::Null)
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

#[cfg(test)]
mod tests;
