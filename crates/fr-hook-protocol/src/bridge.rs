// Rust guideline compliant 2026-12-18
//! Shared bridge runtime for the Claude Code and Codex hook plugins.
//!
//! The two plugin artifacts are thin C-ABI shells over [`BridgeState`]:
//! this module owns the event listeners (`agent/created`, `agent/pre-step`,
//! `agent/turn-stopping`, `subagent/start`, `subagent/end`,
//! `session/disposed`), the tools decision callbacks (`pre-execute` /
//! `post-execute`), and the dialect-shaped payload/decision mapping.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{SystemTime, UNIX_EPOCH};

use dougong_abi::{HostExports, STATUS_OK};
use fr_wire::services::{
    agent, session_persistence, session_projections, tools, working_directory,
};
use serde::Deserialize;
use serde_json::{Map, Value, json};

use crate::config::{BridgeSettings, Dialect, load_hooks, parse_settings};
use crate::events::{
    HOOK_INVOKED, HOOK_RESULT, HookInvocation, HookResultRecord, hook_invoked_payload,
    hook_result_payload,
};
use crate::host::{HookHostExt, HostLink};
use crate::matcher::select_hook_groups;
use crate::merge::{MergedDecision, MergedHookOutcome, merge_hook_outputs};
use crate::runner::{RunHookOptions, run_hook};

/// Listener id for `agent/created`.
pub const EV_AGENT_CREATED: u32 = 1;
/// Listener id for `agent/pre-step`.
pub const EV_PRE_STEP: u32 = 2;
/// Listener id for `agent/turn-stopping`.
pub const EV_TURN_STOPPING: u32 = 3;
/// Listener id for `subagent/start`.
pub const EV_SUBAGENT_START: u32 = 4;
/// Listener id for `subagent/end`.
pub const EV_SUBAGENT_END: u32 = 5;
/// Listener id for `session/disposed`.
pub const EV_SESSION_DISPOSED: u32 = 6;

/// The matcher subject reported for SubagentStart/SubagentStop (the
/// Claude Code Task-tool default).
const SUBAGENT_TYPE: &str = "general-purpose";

/// The services every hook bridge injects.
pub const INJECTED_SERVICES: &[&str] = &[
    "shell",
    "jobs",
    "session-projections",
    "working-directory",
    "tools",
    "agent",
    "session-persistence",
];

/// Builds the plugin descriptor JSON consumed by the loader.
#[must_use]
pub fn descriptor_json(dialect: Dialect, version: &str) -> String {
    json!({
        "name": dialect.plugin_name(),
        "version": version,
        "provide": [dialect.service_name()],
        "inject": INJECTED_SERVICES,
        "listen": {
            "agent/created": EV_AGENT_CREATED,
            "agent/pre-step": EV_PRE_STEP,
            "agent/turn-stopping": EV_TURN_STOPPING,
            "subagent/start": EV_SUBAGENT_START,
            "subagent/end": EV_SUBAGENT_END,
            "session/disposed": EV_SESSION_DISPOSED,
        },
    })
    .to_string()
}

/// The outcome of one event callback.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum EventReply {
    /// A synchronous reply value (JSON bytes written with status OK).
    Reply(Vec<u8>),
    /// Defer into the waterfall continuation; the optional bytes replace
    /// the payload the continuation receives (empty continues original).
    Deferred(Option<Vec<u8>>),
}

/// One per-activation bridge state (the opaque handle behind the plugin).
pub struct BridgeState {
    inner: Arc<BridgeInner>,
}

impl std::fmt::Debug for BridgeState {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("BridgeState")
            .field("dialect", &self.inner.dialect)
            .field("active", &self.inner.active)
            .finish_non_exhaustive()
    }
}

/// Shared state reachable from plugin-owned detached worker threads.
struct BridgeInner {
    dialect: Dialect,
    link: HostLink,
    settings: BridgeSettings,
    hooks: HashMap<String, Vec<crate::types::MatcherGroup>>,
    active: bool,
    counter: AtomicU64,
    pending_start: Mutex<HashMap<String, Vec<Value>>>,
    pending_pre_step: Mutex<Option<PendingPreStep>>,
    pending_post: Mutex<HashMap<u64, PendingPost>>,
    subagent_children: Mutex<HashSet<String>>,
    subagent_cwds: Mutex<HashMap<String, String>>,
    detached: DetachedLane,
}

impl std::fmt::Debug for BridgeInner {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("BridgeInner")
            .field("dialect", &self.dialect)
            .field("active", &self.active)
            .finish_non_exhaustive()
    }
}

/// One pending pre-step continuation (the activation lock spans it).
#[derive(Debug)]
struct PendingPreStep {
    session_id: String,
    user_context: Option<Value>,
}

/// One pending post-execute continuation keyed by the callback token.
#[derive(Debug)]
struct PendingPost {
    session_id: Option<String>,
    context: Value,
}

/// The detached worker lane and its cancellation flag.
#[derive(Clone)]
struct DetachedLane {
    cancelled: Arc<AtomicBool>,
    handles: Arc<Mutex<Vec<std::thread::JoinHandle<()>>>>,
}

impl DetachedLane {
    fn new() -> Self {
        Self {
            cancelled: Arc::new(AtomicBool::new(false)),
            handles: Arc::new(Mutex::new(Vec::new())),
        }
    }

    fn is_cancelled(&self) -> bool {
        self.cancelled.load(Ordering::Acquire)
    }

    /// Prunes finished worker handles and spawns one new detached run.
    fn spawn<F>(&self, run: F)
    where
        F: FnOnce() + Send + 'static,
    {
        if self.is_cancelled() {
            return;
        }
        self.prune();
        let Ok(handle) = std::thread::Builder::new()
            .name("fr-hooks-detached".to_owned())
            .spawn(run)
        else {
            return;
        };
        self.handles
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .push(handle);
    }

    /// Joins finished workers without accumulating handles over a long run.
    fn prune(&self) {
        let handles = std::mem::take(
            &mut *self
                .handles
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner),
        );
        let mut kept = Vec::new();
        for handle in handles {
            if handle.is_finished() {
                let _joined = handle.join();
            } else {
                kept.push(handle);
            }
        }
        *self
            .handles
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = kept;
    }

    /// Flips cancellation and joins every tracked worker.
    fn shutdown(&self) {
        self.cancelled.store(true, Ordering::Release);
        let handles = std::mem::take(
            &mut *self
                .handles
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner),
        );
        for handle in handles {
            let _joined = handle.join();
        }
    }
}

/// The tools pre-execute enter frame fields the bridge consumes.
#[derive(Debug, Deserialize)]
struct ToolCallFrame {
    token: u64,
    call_id: String,
    name: String,
    #[serde(default)]
    arguments: Value,
    #[serde(default)]
    agent: Option<String>,
}

/// The tools pre-execute enter frame.
#[derive(Debug, Deserialize)]
struct PreEnterFrame {
    stage: String,
    leg: String,
    #[serde(default)]
    token: u64,
    call: ToolCallFrame,
}

/// The tools pre-execute exit frame.
#[derive(Debug, Deserialize)]
struct PreExitFrame {
    stage: String,
    leg: String,
    decision: Value,
}

/// The tools post-execute enter frame.
#[derive(Debug, Deserialize)]
struct PostEnterFrame {
    stage: String,
    leg: String,
    token: u64,
    call: ToolCallFrame,
    result: Value,
}

/// The tools post-execute exit frame.
#[derive(Debug, Deserialize)]
struct PostExitFrame {
    stage: String,
    leg: String,
    token: u64,
    decision: Value,
}

/// How `run_point` resolves its working directory.
#[derive(Debug, Clone)]
enum WorkdirMode {
    /// Ensure the session's directory (creating/recovering lazily).
    Ensure,
    /// Use a pre-resolved directory (the detached subagent stop path).
    Fixed(Option<String>),
}

/// The options one hook point run carries.
struct RunPointOptions<'a> {
    session_id: Option<&'a str>,
    turn: Option<u64>,
    workdir: WorkdirMode,
    cancelled: &'a dyn Fn() -> bool,
    plain_stdout_as_context: bool,
}

/// Sets up one bridge activation, returning `None` on refusal.
#[must_use]
pub fn setup_bridge(
    dialect: Dialect,
    host: HostExports,
    config: &Value,
) -> Option<Box<BridgeState>> {
    let settings = match parse_settings(dialect, config) {
        Ok(settings) => settings,
        Err(error) => {
            eprintln!("{}: activation refused: {error}", dialect.plugin_name());
            return None;
        }
    };
    let link = HostLink::new(host);
    let declare = json!({ "types": [HOOK_INVOKED, HOOK_RESULT] });
    if let Err(error) = link.require_json(
        session_persistence::SERVICE_NAME,
        session_persistence::METHOD_DECLARE_EVENT_TYPES_ENSURE,
        &declare,
    ) {
        eprintln!(
            "{}: activation refused: event-type declaration failed: {error}",
            dialect.plugin_name()
        );
        return None;
    }
    let loaded = load_hooks(dialect, &settings);
    for warning in &loaded.warnings {
        eprintln!("{warning}");
    }
    let inner = Arc::new(BridgeInner {
        dialect,
        link,
        settings,
        hooks: loaded.hooks,
        active: loaded.active,
        counter: AtomicU64::new(0),
        pending_start: Mutex::new(HashMap::new()),
        pending_pre_step: Mutex::new(None),
        pending_post: Mutex::new(HashMap::new()),
        subagent_children: Mutex::new(HashSet::new()),
        subagent_cwds: Mutex::new(HashMap::new()),
        detached: DetachedLane::new(),
    });
    if loaded.active {
        if let Err(error) = link.grant(tools::SERVICE_NAME, dialect.service_name()) {
            eprintln!(
                "{}: activation refused: tools callback grant failed: {error}",
                dialect.plugin_name()
            );
            return None;
        }
        let mut registered: Vec<u64> = Vec::new();
        for (stage, method) in [
            ("pre-execute", tools_callback_method(dialect, true)),
            ("post-execute", tools_callback_method(dialect, false)),
        ] {
            let registration = json!({
                "stage": stage,
                "endpoint": {
                    "service": dialect.service_name(),
                    "method": method,
                },
            });
            let reply = match link.require_json(
                tools::SERVICE_NAME,
                tools::METHOD_REGISTER_LISTENER,
                &registration,
            ) {
                Ok(reply) => reply,
                Err(error) => {
                    unregister_tools_listeners(&link, dialect, &registered);
                    eprintln!(
                        "{}: activation refused: tools {stage} listener registration failed: {error}",
                        dialect.plugin_name()
                    );
                    return None;
                }
            };
            let Some(id) = reply.get("id").and_then(Value::as_u64) else {
                unregister_tools_listeners(&link, dialect, &registered);
                eprintln!(
                    "{}: activation refused: tools {stage} listener registration reply carries no id",
                    dialect.plugin_name()
                );
                return None;
            };
            registered.push(id);
        }
    }
    Some(Box::new(BridgeState { inner }))
}

/// Unregisters the tools listeners this activation already registered.
/// A refused setup must not leave the tools service pointing at a service
/// the refused activation never provides (the fail-closed endpoint would
/// deny every later tool call).
fn unregister_tools_listeners(link: &HostLink, dialect: Dialect, registered: &[u64]) {
    for id in registered.iter().rev() {
        if let Err(error) = link.require_json(
            tools::SERVICE_NAME,
            tools::METHOD_UNREGISTER_LISTENER,
            &json!({ "id": id }),
        ) {
            eprintln!(
                "{}: activation rollback: tools listener {id} unregister failed: {error}",
                dialect.plugin_name()
            );
        }
    }
}

/// The callback method selector for one tools stage.
const fn tools_callback_method(dialect: Dialect, pre_execute: bool) -> u32 {
    match (dialect, pre_execute) {
        (Dialect::ClaudeCode, true) => fr_wire::services::hooks_claude_code::METHOD_PRE_EXECUTE,
        (Dialect::ClaudeCode, false) => fr_wire::services::hooks_claude_code::METHOD_POST_EXECUTE,
        (Dialect::Codex, true) => fr_wire::services::hooks_codex::METHOD_PRE_EXECUTE,
        (Dialect::Codex, false) => fr_wire::services::hooks_codex::METHOD_POST_EXECUTE,
    }
}

impl BridgeState {
    /// Serves one provided-service method call (the tools callback face).
    ///
    /// # Errors
    ///
    /// Returns a decode refusal or the hook listener failure.
    pub fn call(&self, method: u32, payload: &[u8]) -> Result<Vec<u8>, String> {
        let dialect = self.inner.dialect;
        match method {
            0 => Ok(json!({
                "plugin": dialect.plugin_name(),
                "service": dialect.service_name(),
                "methods": ["describe", "pre-execute", "post-execute"],
            })
            .to_string()
            .into_bytes()),
            m if m == tools_callback_method(dialect, true) => self.inner.serve_pre_execute(payload),
            m if m == tools_callback_method(dialect, false) => {
                self.inner.serve_post_execute(payload)
            }
            other => Err(format!(
                "{} provides no service method {other}",
                dialect.plugin_name()
            )),
        }
    }

    /// Handles one kernel event callback.
    ///
    /// # Errors
    ///
    /// Returns a payload decode or listener failure the host surfaces as
    /// `STATUS_FAILED`.
    pub fn on_event(
        &self,
        event: u32,
        payload: &[u8],
        next_available: u32,
    ) -> Result<EventReply, String> {
        self.inner
            .on_event_with_workers(event, payload, next_available, &self.inner)
    }

    /// Delivers one deferred waterfall continuation.
    ///
    /// # Errors
    ///
    /// Returns the continuation failure or the reply encode failure.
    pub fn on_next(&self, chain_status: i32, chain: &[u8]) -> Result<Vec<u8>, String> {
        if chain_status != STATUS_OK {
            let _stale = self
                .inner
                .pending_pre_step
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .take();
            return Err("hook waterfall continuation failed".to_owned());
        }
        self.inner.handle_pre_step_next(chain)
    }

    /// Tears down the activation: cancels and joins every detached worker.
    pub fn shutdown(&self) {
        self.inner.detached.shutdown();
    }
}

impl BridgeInner {
    /// Whether this activation is live and not shutting down.
    fn alive(&self) -> bool {
        !self.detached.is_cancelled() && self.link.self_alive()
    }

    /// Appends one log-only session event through the persistence face.
    fn append_event(&self, session_id: &str, event_type: &str, data: &Value) -> Result<(), String> {
        let payload = json!({
            "id": session_id,
            "type": event_type,
            "data": data,
        });
        self.link
            .require_json(
                session_persistence::SERVICE_NAME,
                session_persistence::METHOD_SESSION_APPEND,
                &payload,
            )
            .map(|_reply| ())
    }

    /// Reads the committed working directory for one session.
    fn working_directory_get(&self, session_id: &str) -> Result<String, String> {
        let reply = self.link.require_json(
            working_directory::SERVICE_NAME,
            working_directory::METHOD_GET,
            &json!({ "agent": session_id }),
        )?;
        reply
            .get("cwd")
            .and_then(Value::as_str)
            .map(str::to_owned)
            .ok_or_else(|| "working-directory get reply carries no cwd".to_owned())
    }

    /// Ensures (validates or recovers) one session's working directory.
    fn working_directory_ensure(&self, session_id: &str) -> Result<String, String> {
        let reply = self.link.require_json(
            working_directory::SERVICE_NAME,
            working_directory::METHOD_ENSURE,
            &json!({ "agent": session_id }),
        )?;
        reply
            .get("cwd")
            .and_then(Value::as_str)
            .map(str::to_owned)
            .ok_or_else(|| "working-directory ensure reply carries no cwd".to_owned())
    }

    /// Reads one session projection state (absent state yields `None`).
    fn state_of(&self, session_id: &str, key: &str) -> Result<Option<Value>, String> {
        let reply = self.link.require_json(
            session_projections::SERVICE_NAME,
            session_projections::METHOD_STATE_OF,
            &json!({ "id": session_id, "key": key }),
        )?;
        Ok(reply.get("state").cloned())
    }

    /// The last open turn ordinal from the `turnBoundary` projection.
    fn last_turn(&self, session_id: Option<&str>) -> Result<u64, String> {
        let Some(session_id) = session_id else {
            return Ok(0);
        };
        Ok(self
            .state_of(session_id, "turnBoundary")?
            .and_then(|state| state.get("lastTurn").and_then(Value::as_u64))
            .unwrap_or(0))
    }

    /// Probes the agent's queued-cancel marker (the abort carrier for
    /// pre-step and stop hooks).
    fn agent_cancel_pending(&self, session_id: &str) -> bool {
        self.link
            .require_json(
                agent::SERVICE_NAME,
                agent::METHOD_STATUS,
                &json!({ "sessionId": session_id }),
            )
            .ok()
            .and_then(|reply| reply.get("cancelPending").and_then(Value::as_bool))
            .unwrap_or(false)
    }

    /// Probes one tool execution's caller-cancellation state.
    fn tool_aborted(&self, token: u64) -> bool {
        self.link
            .require_json(
                tools::SERVICE_NAME,
                tools::METHOD_ABORT_STATE,
                &json!({ "token": token }),
            )
            .ok()
            .and_then(|reply| reply.get("aborted").and_then(Value::as_bool))
            .unwrap_or(false)
    }

    /// Whether one agent/session is live.
    fn agent_live(&self, session_id: &str) -> bool {
        self.link
            .require_json(
                agent::SERVICE_NAME,
                agent::METHOD_LIVE,
                &json!({ "sessionId": session_id }),
            )
            .ok()
            .and_then(|reply| reply.get("live").and_then(Value::as_bool))
            .unwrap_or(false)
    }

    /// Injects one non-waking next-step context message into a live agent.
    fn agent_inject(&self, session_id: &str, message: &Value) -> Result<(), String> {
        self.link
            .require_json(
                agent::SERVICE_NAME,
                agent::METHOD_INJECT,
                &json!({ "sessionId": session_id, "message": message }),
            )
            .map(|_reply| ())
    }

    /// Steers one message into a live agent's nearest step boundary.
    fn agent_steer(&self, session_id: &str, message: &Value) -> Result<(), String> {
        self.link
            .require_json(
                agent::SERVICE_NAME,
                agent::METHOD_STEER,
                &json!({ "sessionId": session_id, "message": message }),
            )
            .map(|_reply| ())
    }

    /// Builds the context user message for a non-empty merged context list.
    fn context_message(&self, texts: &[String]) -> Option<Value> {
        if texts.is_empty() {
            return None;
        }
        let content: Vec<Value> = texts
            .iter()
            .map(|text| json!({ "type": "text", "text": text }))
            .collect();
        Some(json!({
            "role": "user",
            "id": uuid::Uuid::new_v4().to_string(),
            "content": content,
            "source": { "kind": self.dialect.source_kind() },
        }))
    }

    /// Runs every matching hook command for one point and folds the outcome.
    #[expect(
        clippy::too_many_lines,
        reason = "the dsh runPoint flow keeps selection, workdir resolution, hook loop, and outcome folding in one ordered body"
    )]
    fn run_point(
        &self,
        point: &str,
        match_query: &str,
        mut payload: Value,
        options: RunPointOptions<'_>,
    ) -> Result<MergedHookOutcome, String> {
        if !self.active {
            return Ok(merge_hook_outputs(&[]));
        }
        let groups = select_hook_groups(
            self.hooks.get(point).map(Vec::as_slice),
            match_query,
            self.dialect.matcher_mode(),
        );
        if groups.is_empty() {
            return Ok(merge_hook_outputs(&[]));
        }
        let workdir = match options.workdir {
            WorkdirMode::Ensure => options
                .session_id
                .map(|session| self.working_directory_ensure(session))
                .transpose()?,
            WorkdirMode::Fixed(value) => value,
        };
        let cwd = workdir
            .clone()
            .or_else(|| {
                std::env::current_dir()
                    .ok()
                    .map(|path| path.to_string_lossy().into_owned())
            })
            .unwrap_or_default();
        if let Some(object) = payload.as_object_mut() {
            object.insert("cwd".to_owned(), json!(cwd));
        }
        let project_dir = self
            .settings
            .project_dir
            .clone()
            .or_else(|| workdir.clone());
        let env = if self.dialect == Dialect::ClaudeCode {
            project_dir
                .map(|directory| BTreeMap::from([("CLAUDE_PROJECT_DIR".to_owned(), directory)]))
        } else {
            None
        };
        let mut outputs = Vec::new();
        for group in groups {
            for hook in &group.hooks {
                let counter = self.counter.fetch_add(1, Ordering::Relaxed) + 1;
                let handler_id =
                    format!("{}:{point}:{counter}", self.dialect.hook_dialect().as_str());
                if let (Some(session_id), Some(turn)) = (options.session_id, options.turn) {
                    let invocation = HookInvocation {
                        turn,
                        point: point.to_owned(),
                        dialect: self.dialect.hook_dialect(),
                        handler_id: handler_id.clone(),
                        matcher: group.matcher.clone(),
                    };
                    self.append_event(
                        session_id,
                        HOOK_INVOKED,
                        &hook_invoked_payload(&invocation),
                    )?;
                }
                let run_options = RunHookOptions {
                    payload: &payload,
                    env: env.as_ref(),
                    cwd: workdir.as_deref(),
                    cancelled: options.cancelled,
                    trailing_newline: self.dialect == Dialect::ClaudeCode,
                    default_timeout_ms: self.settings.default_timeout_ms,
                    expected_event_name: Some(point),
                };
                let run = run_hook(&self.link, hook, &run_options, &now_millis);
                let mut output = run.output;
                if options.plain_stdout_as_context
                    && output.exit_code == Some(0)
                    && output.additional_context.is_none()
                    && !output.stdout.is_empty()
                    && !output.stdout.starts_with('{')
                {
                    output.additional_context = Some(output.stdout.clone());
                }
                if self.dialect == Dialect::ClaudeCode && output.updated_input.is_some() {
                    eprintln!(
                        "{}: {point} hook requested updatedInput, which is not yet honored (ignored)",
                        self.dialect.plugin_name()
                    );
                }
                if output.system_message.is_some() {
                    eprintln!(
                        "{}: {point} hook emitted a systemMessage, which is not yet surfaced (ignored)",
                        self.dialect.plugin_name()
                    );
                }
                if let (Some(session_id), Some(turn)) = (options.session_id, options.turn) {
                    let record = HookResultRecord {
                        turn,
                        point: point.to_owned(),
                        handler_id,
                        output: output.clone(),
                        stderr_summary_max_chars: self.settings.stderr_summary_max_chars,
                        duration_ms: run.duration_ms,
                    };
                    self.append_event(session_id, HOOK_RESULT, &hook_result_payload(&record))?;
                }
                outputs.push(output);
            }
        }
        Ok(merge_hook_outputs(&outputs))
    }

    /// The Claude Code / Codex base payload fields.
    fn base_payload(&self, session_id: &str, event: &str) -> Map<String, Value> {
        let mut payload = Map::new();
        payload.insert("session_id".to_owned(), json!(session_id));
        match self.dialect {
            Dialect::ClaudeCode => {
                payload.insert("transcript_path".to_owned(), json!(""));
                payload.insert("hook_event_name".to_owned(), json!(event));
            }
            Dialect::Codex => {
                payload.insert("transcript_path".to_owned(), Value::Null);
                payload.insert("hook_event_name".to_owned(), json!(event));
                payload.insert("model".to_owned(), json!(self.settings.model));
                payload.insert("permission_mode".to_owned(), json!("default"));
            }
        }
        payload
    }

    /// The Codex turn-scoped base payload.
    fn turn_base_payload(&self, session_id: &str, event: &str, turn: u64) -> Map<String, Value> {
        let mut payload = self.base_payload(session_id, event);
        payload.insert("turn_id".to_owned(), json!(turn.to_string()));
        payload
    }

    /// Builds the `SessionStart` payload.
    fn session_start_payload(&self, session_id: &str, source: &str) -> Value {
        let mut payload = self.base_payload(session_id, "SessionStart");
        payload.insert("source".to_owned(), json!(source));
        Value::Object(payload)
    }

    /// Builds the `UserPromptSubmit` payload.
    fn user_prompt_payload(&self, session_id: &str, turn: u64, prompt: &str) -> Value {
        let mut payload = match self.dialect {
            Dialect::ClaudeCode => self.base_payload(session_id, "UserPromptSubmit"),
            Dialect::Codex => self.turn_base_payload(session_id, "UserPromptSubmit", turn),
        };
        payload.insert("prompt".to_owned(), json!(prompt));
        Value::Object(payload)
    }

    /// Builds the `PreToolUse` payload.
    fn pre_tool_payload(&self, session_id: &str, turn: u64, call: &ToolCallFrame) -> Value {
        let mut payload = match self.dialect {
            Dialect::ClaudeCode => self.base_payload(session_id, "PreToolUse"),
            Dialect::Codex => self.turn_base_payload(session_id, "PreToolUse", turn),
        };
        payload.insert("tool_name".to_owned(), json!(call.name));
        let tool_input = match self.dialect {
            Dialect::ClaudeCode => call.arguments.clone(),
            Dialect::Codex => json!({ "command": command_of(&call.arguments) }),
        };
        payload.insert("tool_input".to_owned(), tool_input);
        payload.insert("tool_use_id".to_owned(), json!(call.call_id));
        Value::Object(payload)
    }

    /// Builds the `PostToolUse` payload.
    fn post_tool_payload(
        &self,
        session_id: &str,
        turn: u64,
        call: &ToolCallFrame,
        result: &Value,
    ) -> Value {
        let mut payload = match self.dialect {
            Dialect::ClaudeCode => self.base_payload(session_id, "PostToolUse"),
            Dialect::Codex => self.turn_base_payload(session_id, "PostToolUse", turn),
        };
        payload.insert("tool_name".to_owned(), json!(call.name));
        let tool_input = match self.dialect {
            Dialect::ClaudeCode => call.arguments.clone(),
            Dialect::Codex => json!({ "command": command_of(&call.arguments) }),
        };
        payload.insert("tool_input".to_owned(), tool_input);
        payload.insert("tool_use_id".to_owned(), json!(call.call_id));
        payload.insert(
            "tool_response".to_owned(),
            json!(result_content_text(result)),
        );
        Value::Object(payload)
    }

    /// Builds the Stop payload.
    fn stop_payload(&self, session_id: &str, _turn: u64) -> Result<Value, String> {
        let mut payload = match self.dialect {
            Dialect::ClaudeCode => self.base_payload(session_id, "Stop"),
            Dialect::Codex => {
                let projection_turn = self.last_turn(Some(session_id))?;
                self.turn_base_payload(session_id, "Stop", projection_turn)
            }
        };
        payload.insert("stop_hook_active".to_owned(), json!(false));
        if self.dialect == Dialect::Codex {
            payload.insert("last_assistant_message".to_owned(), Value::Null);
        }
        Ok(Value::Object(payload))
    }

    /// Builds a Claude Code subagent lifecycle payload.
    fn subagent_payload(&self, event: &str, id: &str, child_available: bool) -> Value {
        let session_id = if child_available { id } else { "" };
        let mut payload = self.base_payload(session_id, event);
        payload.insert("agent_id".to_owned(), json!(id));
        payload.insert("agent_type".to_owned(), json!(SUBAGENT_TYPE));
        if event == "SubagentStop" {
            payload.insert("stop_hook_active".to_owned(), json!(false));
        }
        Value::Object(payload)
    }

    /// Handles the serial `agent/created` event (`SessionStart` point).
    fn handle_agent_created(&self, payload: &[u8]) -> Result<(), String> {
        if !self.active {
            return Ok(());
        }
        let value: Value =
            serde_json::from_slice(payload).map_err(|error| format!("agent/created: {error}"))?;
        let session_id = value
            .get("sessionId")
            .and_then(Value::as_str)
            .ok_or_else(|| "agent/created payload requires sessionId".to_owned())?;
        let source = value
            .get("source")
            .and_then(Value::as_str)
            .ok_or_else(|| "agent/created payload requires source".to_owned())?;
        let cancel = || !self.alive();
        let payload = self.session_start_payload(session_id, source);
        let options = RunPointOptions {
            session_id: Some(session_id),
            turn: None,
            workdir: WorkdirMode::Ensure,
            cancelled: &cancel,
            plain_stdout_as_context: self.dialect == Dialect::Codex,
        };
        match self.run_point("SessionStart", source, payload, options) {
            Ok(merged) => {
                if let Some(context) = self.context_message(&merged.additional_context) {
                    self.pending_start
                        .lock()
                        .unwrap_or_else(std::sync::PoisonError::into_inner)
                        .entry(session_id.to_owned())
                        .or_default()
                        .push(context);
                }
            }
            Err(error) => {
                eprintln!(
                    "{}: SessionStart hook failed: {error}",
                    self.dialect.plugin_name()
                );
            }
        }
        Ok(())
    }

    /// Handles the `agent/pre-step` waterfall listener.
    fn handle_pre_step(&self, payload: &[u8], next_available: u32) -> Result<EventReply, String> {
        // The activation lock spans every deferred waterfall continuation,
        // so a pending continuation still present when a new pre-step
        // arrives belongs to an invocation that never settled (its
        // downstream chain failed or was cancelled). Drop it before it can
        // leak into this batch.
        let _stale = self
            .pending_pre_step
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .take();
        let original: Value =
            serde_json::from_slice(payload).map_err(|error| format!("agent/pre-step: {error}"))?;
        let session_id = original
            .get("sessionId")
            .and_then(Value::as_str)
            .ok_or_else(|| "agent/pre-step payload requires sessionId".to_owned())?
            .to_owned();
        let claimed: Vec<Value> = original
            .get("messages")
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default();
        let pending_context = self
            .pending_start
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .remove(&session_id)
            .unwrap_or_default();
        let had_pending = !pending_context.is_empty();
        let mut effective_messages = pending_context;
        effective_messages.extend(claimed);
        if !self.active || effective_messages.is_empty() {
            return Ok(passive_pre_step(payload, next_available));
        }
        let turn = original.get("turn").and_then(Value::as_u64).unwrap_or(0);
        let prompt = messages_to_text(&effective_messages);
        let user_payload = self.user_prompt_payload(&session_id, turn, &prompt);
        let cancel = || !self.alive() || self.agent_cancel_pending(&session_id);
        let options = RunPointOptions {
            session_id: Some(session_id.as_str()),
            turn: Some(turn),
            workdir: WorkdirMode::Ensure,
            cancelled: &cancel,
            plain_stdout_as_context: self.dialect == Dialect::Codex,
        };
        let merged = self.run_point("UserPromptSubmit", "", user_payload, options)?;
        if merged.decision == MergedDecision::Deny {
            return Ok(EventReply::Reply(
                serde_json::to_vec(&json!({ "kind": "reject" }))
                    .map_err(|error| format!("pre-step reject encode: {error}"))?,
            ));
        }
        let user_context = self.context_message(&merged.additional_context);
        let changed = had_pending || user_context.is_some();
        if !changed {
            return Ok(passive_pre_step(payload, next_available));
        }
        if next_available == 1 {
            *self
                .pending_pre_step
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner) = Some(PendingPreStep {
                session_id,
                user_context,
            });
            if had_pending {
                let mut effective = original;
                effective["messages"] = Value::Array(effective_messages);
                let bytes = serde_json::to_vec(&effective)
                    .map_err(|error| format!("pre-step payload encode: {error}"))?;
                return Ok(EventReply::Deferred(Some(bytes)));
            }
            return Ok(EventReply::Deferred(None));
        }
        let mut decision_messages = effective_messages;
        if let Some(context) = user_context {
            decision_messages.push(context);
        }
        let decision = json!({ "kind": "enter", "messages": decision_messages });
        Ok(EventReply::Reply(serde_json::to_vec(&decision).map_err(
            |error| format!("pre-step decision encode: {error}"),
        )?))
    }

    /// Finishes one deferred pre-step continuation.
    fn handle_pre_step_next(&self, chain: &[u8]) -> Result<Vec<u8>, String> {
        let pending = self
            .pending_pre_step
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .take();
        let Some(pending) = pending else {
            return Ok(chain.to_vec());
        };
        let Ok(mut value) = serde_json::from_slice::<Value>(chain) else {
            return Ok(chain.to_vec());
        };
        let kind = value.get("kind").and_then(Value::as_str).map(str::to_owned);
        if kind.as_deref() == Some("reject") {
            let _ = pending.session_id;
            return Ok(chain.to_vec());
        }
        if kind.as_deref() == Some("enter") {
            if let Some(context) = pending.user_context
                && let Some(messages) = value.get_mut("messages").and_then(Value::as_array_mut)
            {
                messages.push(context);
            }
            return serde_json::to_vec(&value)
                .map_err(|error| format!("pre-step decision encode: {error}"));
        }
        if let Some(messages) = value.get("messages").and_then(Value::as_array).cloned() {
            let mut messages = messages;
            if let Some(context) = pending.user_context {
                messages.push(context);
            }
            let decision = json!({ "kind": "enter", "messages": messages });
            return serde_json::to_vec(&decision)
                .map_err(|error| format!("pre-step decision encode: {error}"));
        }
        let _ = pending.session_id;
        Ok(chain.to_vec())
    }

    /// Handles the serial `agent/turn-stopping` event (Stop point).
    fn handle_turn_stopping(&self, payload: &[u8]) -> Result<(), String> {
        if !self.active {
            return Ok(());
        }
        let value: Value = serde_json::from_slice(payload)
            .map_err(|error| format!("agent/turn-stopping: {error}"))?;
        let session_id = value
            .get("sessionId")
            .and_then(Value::as_str)
            .ok_or_else(|| "agent/turn-stopping payload requires sessionId".to_owned())?;
        let turn = value.get("turn").and_then(Value::as_u64).unwrap_or(0);
        let stop_payload = self.stop_payload(session_id, turn)?;
        let cancel = || !self.alive() || self.agent_cancel_pending(session_id);
        let options = RunPointOptions {
            session_id: Some(session_id),
            turn: Some(turn),
            workdir: WorkdirMode::Ensure,
            cancelled: &cancel,
            plain_stdout_as_context: false,
        };
        let merged = self.run_point("Stop", "", stop_payload, options)?;
        if merged.decision == MergedDecision::Deny {
            let text = merged
                .reason
                .unwrap_or_else(|| "continue: blocked by Stop hook".to_owned());
            if let Some(message) = self.context_message(&[text]) {
                self.agent_steer(session_id, &message)?;
            }
        }
        Ok(())
    }

    /// Handles the session disposal cleanup edge.
    fn handle_session_disposed(&self, payload: &[u8]) -> Result<(), String> {
        let value: Value = serde_json::from_slice(payload)
            .map_err(|error| format!("session/disposed: {error}"))?;
        let session_id = value
            .get("sessionId")
            .and_then(Value::as_str)
            .ok_or_else(|| "session/disposed payload requires sessionId".to_owned())?;
        self.pending_start
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .remove(session_id);
        self.pending_post
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .retain(|_token, pending| pending.session_id.as_deref() != Some(session_id));
        let mut pending_pre_step = self
            .pending_pre_step
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if pending_pre_step
            .as_ref()
            .is_some_and(|pending| pending.session_id == session_id)
        {
            *pending_pre_step = None;
        }
        drop(pending_pre_step);
        self.subagent_children
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .remove(session_id);
        self.subagent_cwds
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .remove(session_id);
        Ok(())
    }

    /// Worker body for `SubagentStart` (runs detached).
    fn run_subagent_start_worker(&self, id: &str, child_available: bool, payload: Value) {
        let cancel = || !self.alive();
        let options = RunPointOptions {
            session_id: child_available.then_some(id),
            turn: None,
            workdir: WorkdirMode::Ensure,
            cancelled: &cancel,
            plain_stdout_as_context: false,
        };
        match self.run_point("SubagentStart", SUBAGENT_TYPE, payload, options) {
            Ok(merged) => {
                if child_available
                    && let Some(context) = self.context_message(&merged.additional_context)
                    && let Err(error) = self.agent_inject(id, &context)
                {
                    eprintln!(
                        "{}: SubagentStart hook failed: {error}",
                        self.dialect.plugin_name()
                    );
                }
            }
            Err(error) => {
                eprintln!(
                    "{}: SubagentStart hook failed: {error}",
                    self.dialect.plugin_name()
                );
            }
        }
    }

    /// Worker body for `SubagentStop` (runs detached).
    fn run_subagent_stop_worker(&self, id: &str, child_available: bool, payload: Value) {
        let cancel = || !self.alive();
        let workdir = if child_available {
            match self.working_directory_get(id) {
                Ok(cwd) => Some(cwd),
                Err(error) => {
                    let fallback = self
                        .subagent_cwds
                        .lock()
                        .unwrap_or_else(std::sync::PoisonError::into_inner)
                        .remove(id);
                    if let Some(cwd) = fallback {
                        Some(cwd)
                    } else {
                        eprintln!(
                            "{}: SubagentStop hook failed: {error}",
                            self.dialect.plugin_name()
                        );
                        return;
                    }
                }
            }
        } else {
            None
        };
        let options = RunPointOptions {
            session_id: child_available.then_some(id),
            turn: None,
            workdir: WorkdirMode::Fixed(workdir),
            cancelled: &cancel,
            plain_stdout_as_context: false,
        };
        if let Err(error) = self.run_point("SubagentStop", SUBAGENT_TYPE, payload, options) {
            eprintln!(
                "{}: SubagentStop hook failed: {error}",
                self.dialect.plugin_name()
            );
        }
    }

    /// Serves the tools pre-execute callback (enter/exit legs).
    fn serve_pre_execute(&self, payload: &[u8]) -> Result<Vec<u8>, String> {
        let value: Value = serde_json::from_slice(payload)
            .map_err(|error| format!("pre-execute frame: {error}"))?;
        let leg = value
            .get("leg")
            .and_then(Value::as_str)
            .ok_or_else(|| "pre-execute frame requires leg".to_owned())?;
        if leg == "exit" {
            let frame: PreExitFrame = serde_json::from_value(value)
                .map_err(|error| format!("pre-execute exit frame: {error}"))?;
            if frame.stage != "pre-execute" || frame.leg != "exit" {
                return Err("pre-execute exit frame carries a mismatched stage/leg".to_owned());
            }
            return encode_final_decision(&frame.decision);
        }
        let frame: PreEnterFrame = serde_json::from_value(value)
            .map_err(|error| format!("pre-execute enter frame: {error}"))?;
        if frame.stage != "pre-execute" || frame.leg != "enter" {
            return Err("pre-execute enter frame carries a mismatched stage/leg".to_owned());
        }
        let _ = frame.token;
        if !self.active {
            return Ok(br#"{"kind":"delegate"}"#.to_vec());
        }
        let session_id = frame.call.agent.as_deref();
        let turn = self.last_turn(session_id)?;
        let tool_payload = self.pre_tool_payload(session_id.unwrap_or_default(), turn, &frame.call);
        let cancel = || !self.alive() || self.tool_aborted(frame.call.token);
        let options = RunPointOptions {
            session_id,
            turn: Some(turn),
            workdir: WorkdirMode::Ensure,
            cancelled: &cancel,
            plain_stdout_as_context: false,
        };
        let merged = self.run_point("PreToolUse", &frame.call.name, tool_payload, options)?;
        match merged.decision {
            MergedDecision::Deny => {
                let reason = merged
                    .reason
                    .unwrap_or_else(|| "blocked by PreToolUse hook".to_owned());
                Ok(json!({
                    "kind": "final",
                    "decision": { "kind": "deny", "reason": reason },
                })
                .to_string()
                .into_bytes())
            }
            MergedDecision::Ask if self.dialect == Dialect::ClaudeCode => {
                let decision = merged.reason.map_or_else(
                    || json!({ "kind": "ask" }),
                    |reason| json!({ "kind": "ask", "reason": reason }),
                );
                Ok(json!({ "kind": "final", "decision": decision })
                    .to_string()
                    .into_bytes())
            }
            _ => Ok(br#"{"kind":"delegate"}"#.to_vec()),
        }
    }

    /// Serves the tools post-execute callback (enter/exit legs).
    fn serve_post_execute(&self, payload: &[u8]) -> Result<Vec<u8>, String> {
        let value: Value = serde_json::from_slice(payload)
            .map_err(|error| format!("post-execute frame: {error}"))?;
        let leg = value
            .get("leg")
            .and_then(Value::as_str)
            .ok_or_else(|| "post-execute frame requires leg".to_owned())?;
        if leg == "exit" {
            let frame: PostExitFrame = serde_json::from_value(value)
                .map_err(|error| format!("post-execute exit frame: {error}"))?;
            if frame.stage != "post-execute" || frame.leg != "exit" {
                return Err("post-execute exit frame carries a mismatched stage/leg".to_owned());
            }
            let pending = self
                .pending_post
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .remove(&frame.token);
            let decision = match pending {
                None => frame.decision,
                Some(pending) => prepend_post_context(frame.decision, pending.context),
            };
            return encode_final_decision(&decision);
        }
        let frame: PostEnterFrame = serde_json::from_value(value)
            .map_err(|error| format!("post-execute enter frame: {error}"))?;
        if frame.stage != "post-execute" || frame.leg != "enter" {
            return Err("post-execute enter frame carries a mismatched stage/leg".to_owned());
        }
        if !self.active {
            return Ok(br#"{"kind":"delegate"}"#.to_vec());
        }
        let session_id = frame.call.agent.as_deref();
        let turn = self.last_turn(session_id)?;
        let tool_payload = self.post_tool_payload(
            session_id.unwrap_or_default(),
            turn,
            &frame.call,
            &frame.result,
        );
        let cancel = || !self.alive() || self.tool_aborted(frame.call.token);
        let options = RunPointOptions {
            session_id,
            turn: Some(turn),
            workdir: WorkdirMode::Ensure,
            cancelled: &cancel,
            plain_stdout_as_context: false,
        };
        let merged = self.run_point("PostToolUse", &frame.call.name, tool_payload, options)?;
        let context = self.context_message(&merged.additional_context);
        if merged.decision == MergedDecision::Deny {
            let reason = merged
                .reason
                .unwrap_or_else(|| "blocked by PostToolUse hook".to_owned());
            let mut decision = Map::new();
            decision.insert("kind".to_owned(), json!("block"));
            decision.insert(
                "feedback".to_owned(),
                json!([{ "type": "text", "text": reason }]),
            );
            let contexts = context.map_or_else(Vec::new, |context| vec![context]);
            decision.insert("additionalContexts".to_owned(), json!(contexts));
            return encode_final_decision(&Value::Object(decision));
        }
        if let Some(context) = context {
            self.pending_post
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .insert(
                    frame.token,
                    PendingPost {
                        session_id: session_id.map(str::to_owned),
                        context,
                    },
                );
        }
        Ok(br#"{"kind":"delegate"}"#.to_vec())
    }
}

impl BridgeInner {
    /// Dispatches an event, supplying the worker-spawning context.
    fn on_event_with_workers(
        &self,
        event: u32,
        payload: &[u8],
        next_available: u32,
        shared: &Arc<Self>,
    ) -> Result<EventReply, String> {
        match event {
            EV_AGENT_CREATED => {
                self.handle_agent_created(payload)?;
                Ok(EventReply::Reply(b"null".to_vec()))
            }
            EV_PRE_STEP => self.handle_pre_step(payload, next_available),
            EV_TURN_STOPPING => {
                self.handle_turn_stopping(payload)?;
                Ok(EventReply::Reply(b"null".to_vec()))
            }
            EV_SUBAGENT_START => {
                self.handle_subagent_start_shared(payload, shared)?;
                Ok(EventReply::Reply(b"null".to_vec()))
            }
            EV_SUBAGENT_END => {
                self.handle_subagent_end_shared(payload, shared)?;
                Ok(EventReply::Reply(b"null".to_vec()))
            }
            EV_SESSION_DISPOSED => {
                self.handle_session_disposed(payload)?;
                Ok(EventReply::Reply(b"null".to_vec()))
            }
            other => Err(format!(
                "{} listens to no event id {other}",
                self.dialect.plugin_name()
            )),
        }
    }

    fn handle_subagent_start_shared(
        &self,
        payload: &[u8],
        shared: &Arc<Self>,
    ) -> Result<(), String> {
        if !self.active || self.dialect == Dialect::Codex {
            return Ok(());
        }
        let value: Value =
            serde_json::from_slice(payload).map_err(|error| format!("subagent/start: {error}"))?;
        let id = value
            .get("id")
            .and_then(Value::as_str)
            .ok_or_else(|| "subagent/start payload requires id".to_owned())?
            .to_owned();
        let child_available = self.agent_live(&id);
        if child_available {
            self.subagent_children
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .insert(id.clone());
            let start_groups = select_hook_groups(
                self.hooks.get("SubagentStart").map(Vec::as_slice),
                SUBAGENT_TYPE,
                self.dialect.matcher_mode(),
            );
            if !start_groups.is_empty()
                && let Ok(cwd) = self.working_directory_ensure(&id)
            {
                self.subagent_cwds
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner)
                    .insert(id.clone(), cwd);
            }
        }
        let payload = self.subagent_payload("SubagentStart", &id, child_available);
        let inner = Arc::clone(shared);
        self.detached.spawn(move || {
            inner.run_subagent_start_worker(&id, child_available, payload);
        });
        Ok(())
    }

    fn handle_subagent_end_shared(&self, payload: &[u8], shared: &Arc<Self>) -> Result<(), String> {
        if !self.active || self.dialect == Dialect::Codex {
            return Ok(());
        }
        let value: Value =
            serde_json::from_slice(payload).map_err(|error| format!("subagent/end: {error}"))?;
        let id = value
            .get("id")
            .and_then(Value::as_str)
            .ok_or_else(|| "subagent/end payload requires id".to_owned())?
            .to_owned();
        let known_child = self
            .subagent_children
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .remove(&id);
        let child_available = known_child || self.agent_live(&id);
        let payload = self.subagent_payload("SubagentStop", &id, child_available);
        let inner = Arc::clone(shared);
        self.detached.spawn(move || {
            inner.run_subagent_stop_worker(&id, child_available, payload);
        });
        Ok(())
    }
}

/// Returns the passive waterfall reply for a listener with nothing to do.
fn passive_pre_step(payload: &[u8], next_available: u32) -> EventReply {
    if next_available == 1 {
        EventReply::Deferred(None)
    } else {
        EventReply::Reply(payload.to_vec())
    }
}

/// Encodes one `{"kind":"final","decision": ...}` endpoint reply.
fn encode_final_decision(decision: &Value) -> Result<Vec<u8>, String> {
    serde_json::to_vec(&json!({ "kind": "final", "decision": decision }))
        .map_err(|error| format!("final decision encode: {error}"))
}

/// Prepends the hook context message to a downstream post-execute decision.
fn prepend_post_context(mut decision: Value, context: Value) -> Value {
    let Some(object) = decision.as_object_mut() else {
        return decision;
    };
    let mut contexts = vec![context];
    if let Some(existing) = object.get("additionalContexts").and_then(Value::as_array) {
        contexts.extend(existing.iter().cloned());
    }
    object.insert("additionalContexts".to_owned(), Value::Array(contexts));
    decision
}

/// Flattens one message list's text content blocks (the dsh `blocksToText`).
fn messages_to_text(messages: &[Value]) -> String {
    let mut out = String::new();
    for message in messages {
        if let Some(content) = message.get("content").and_then(Value::as_array) {
            for block in content {
                if block.get("type").and_then(Value::as_str) == Some("text") {
                    out.push_str(block.get("text").and_then(Value::as_str).unwrap_or(""));
                }
            }
        }
    }
    out
}

/// Flattens one tool result's text content blocks.
fn result_content_text(result: &Value) -> String {
    let mut out = String::new();
    if let Some(content) = result.get("content").and_then(Value::as_array) {
        for block in content {
            if block.get("type").and_then(Value::as_str) == Some("text") {
                out.push_str(block.get("text").and_then(Value::as_str).unwrap_or(""));
            }
        }
    }
    out
}

/// Extracts the `command` argument string, or the empty string.
fn command_of(arguments: &Value) -> String {
    arguments
        .get("command")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_owned()
}

/// The wall-clock millisecond clock used for hook result durations.
fn now_millis() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .ok()
        .and_then(|duration| u64::try_from(duration.as_millis()).ok())
        .unwrap_or(0)
}
