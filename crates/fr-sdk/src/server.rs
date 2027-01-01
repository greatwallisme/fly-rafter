//! The SDK session server: the eight request methods, the session
//! table, the route state, and the single-flight shutdown (the dsh
//! `HarnessSdkJsonRpcServer` port).
//!
//! Semantics ride the dsh wire authority: `initialize` validates the
//! route against the live provider catalog (the composition-equivalent
//! of the dsh fallback mount: the bundle's `llm-primary` row always
//! provides `deepseek-official`, so an unlisted provider refuses), the
//! client capability flags, and waits up to `startup-wait-ms` for MCP
//! first connections; `session/prompt` validates/canonicalizes the prompt
//! time zone and queues a followup (an enqueue receipt, never turn
//! output); `session/query` routes native builtins through `commands`
//! and everything else to the prompt path; `session/resume` accepts only
//! `sessionId` plus optional `permissionMode`; `session/wait` never
//! creates and rethrows a live uncured failure; the working-directory
//! family lazily creates without a model turn; `shutdown` converges once
//! (pending creations settle first, descendants drain, handles dispose,
//! failures aggregate).

use std::collections::{HashMap, HashSet};
use std::path::{Component, Path};
use std::sync::mpsc::Sender;
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

use serde_json::{Value, json};
use uuid::Uuid;

use fr_wire::services::{
    agent, commands, goals, llm, mcp_manager, permission_presets, session_persistence, subagents,
    time_context, working_directory,
};

use crate::config::Config;
use crate::engine::Connection;
use crate::link::Link;
use crate::notify::Job;
use crate::outbound::{CancelCause, OutboundFailure};
use crate::presets;
use crate::query::{self, ActivityRegistry};
use crate::session::{CreationSlot, SessionRecord, SessionSlot};
use crate::sync;
use crate::wire;

/// The dsh server-field fallbacks (`provider = 'deepseek-official'`,
/// `model = 'deepseek-official'`); `initialize` always overwrites both.
const FALLBACK_PROVIDER: &str = "deepseek-official";
const FALLBACK_MODEL: &str = "deepseek-official";

/// The maximum accepted `maxTokens` (the dsh safe-integer ceiling).
const MAX_SAFE_INTEGER: u64 = fr_wire::ids::SAFE_INTEGER_MAX;

/// The same ceiling as an exact f64 constant (2^53 - 1 fits the 52-bit
/// mantissa; the dsh Number.isSafeInteger rule reads a JSON `1.0` as the
/// same number as `1`).
const SAFE_INTEGER_CEILING: f64 = 9_007_199_254_740_991.0;

/// Writes one diagnostic to stderr without the print-macro lint family.
fn warn(message: &str) {
    let mut err = std::io::stderr().lock();
    let _ = std::io::Write::write_fmt(&mut err, format_args!("fr: sdk: {message}\n"));
}

/// The one-flight shutdown cell (the dsh `shutdownTask ??=` twin).
#[derive(Debug, Default)]
struct ShutdownFlight {
    inner: Mutex<Option<Result<(), String>>>,
    cv: Condvar,
}

impl ShutdownFlight {
    /// Parks until the flight settles and returns the shared outcome.
    fn wait(&self) -> Result<(), String> {
        let mut inner = sync::lock(&self.inner);
        loop {
            if let Some(outcome) = inner.as_ref() {
                return outcome.clone();
            }
            inner = sync::wait(&self.cv, inner);
        }
    }

    /// Publishes the flight outcome and wakes the followers.
    fn settle(&self, outcome: Result<(), String>) {
        {
            let mut inner = sync::lock(&self.inner);
            if inner.is_some() {
                return;
            }
            *inner = Some(outcome);
        }
        self.cv.notify_all();
    }
}

/// The server's mutable state.
#[derive(Debug, Default)]
struct State {
    initialized: bool,
    cwd: Option<String>,
    provider: Option<String>,
    model: Option<String>,
    reasoning_effort: Option<String>,
    max_tokens: Option<u64>,
    shutting_down: bool,
    capabilities: ClientCapabilities,
    sessions: HashMap<String, SessionSlot>,
    creations: HashMap<String, Arc<CreationSlot>>,
    seen_children: HashSet<String>,
    active_requests: HashMap<u64, ActiveRequest>,
    next_active_request: u64,
    answerer_tokens: AnswererTokens,
}

/// One pending server-to-client request (the answerer bridge's
/// active table entry; cancellation marks it before the waiter's frame
/// write lands so the tiny register/write window cannot leak a wait).
#[derive(Debug)]
struct ActiveRequest {
    outbound_id: String,
    session_id: String,
    cancelled: Option<CancelCause>,
}

/// The answerer endpoint registration tokens returned by the two
/// providers (unregistered on shutdown).
#[derive(Debug, Default)]
pub(crate) struct AnswererTokens {
    pub(crate) approval: Option<u64>,
    pub(crate) questions: Option<u64>,
}

/// The client capabilities advertised at `initialize`.
#[derive(Debug, Default)]
struct ClientCapabilities {
    approval_requests: bool,
    user_questions: bool,
}

/// Whether this shutdown caller leads the one flight.
enum FlightRole {
    Leader(Arc<ShutdownFlight>),
    Follower(Arc<ShutdownFlight>),
}

/// The SDK session server.
pub struct Server {
    link: Arc<dyn Link>,
    connection: Arc<Connection>,
    config: Config,
    state: Mutex<State>,
    active_cv: Condvar,
    shutdown_flight: Mutex<Option<Arc<ShutdownFlight>>>,
    jobs: Mutex<Option<Sender<Job>>>,
    activities: Arc<ActivityRegistry>,
}

impl std::fmt::Debug for Server {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Server").finish_non_exhaustive()
    }
}

impl Server {
    /// Builds one server over a link, a connection, and the row config.
    #[must_use]
    pub fn new(link: Arc<dyn Link>, connection: Arc<Connection>, config: &Config) -> Self {
        Self {
            link,
            connection,
            config: config.clone(),
            state: Mutex::new(State {
                provider: Some(FALLBACK_PROVIDER.to_owned()),
                model: Some(FALLBACK_MODEL.to_owned()),
                ..State::default()
            }),
            active_cv: Condvar::new(),
            shutdown_flight: Mutex::new(None),
            jobs: Mutex::new(None),
            activities: Arc::new(ActivityRegistry::default()),
        }
    }

    /// The client capabilities advertised at `initialize`
    /// (`approvalRequests`, `capabilities.userQuestions`).
    #[must_use]
    pub fn client_capabilities(&self) -> (bool, bool) {
        let state = sync::lock(&self.state);
        (
            state.capabilities.approval_requests,
            state.capabilities.user_questions,
        )
    }

    /// Routes one committed session event to the active query observers.
    pub fn observe_session_event(&self, session_id: &str, event: &Value) {
        self.activities.observe_event(session_id, event);
    }

    /// Routes one loop-status flip to the active query observers.
    pub fn observe_status(&self, session_id: &str, status: &str) {
        self.activities.observe_status(session_id, status);
    }

    /// Routes one live driver failure to the active query observers.
    pub fn observe_agent_error(&self, session_id: &str) {
        self.activities.observe_agent_error(session_id);
    }

    /// Ends the active query observers of one disposed session and
    /// cancels its pending answerer requests.
    pub fn observe_session_disposed(&self, session_id: &str) {
        if let Some(record) = self.record(session_id) {
            record.mark_disposed();
        }
        self.cancel_session_requests(session_id);
        self.activities.observe_disposed(session_id);
    }

    /// Whether the approval bridge may claim asks (initialized, not
    /// shutting down, and the client enabled `approvalRequests`).
    pub(crate) fn approval_bridge_enabled(&self) -> bool {
        let state = sync::lock(&self.state);
        state.initialized && !state.shutting_down && state.capabilities.approval_requests
    }

    /// Whether the user-question bridge may claim asks (initialized, not
    /// shutting down, and the client advertised `capabilities.userQuestions`).
    pub(crate) fn question_bridge_enabled(&self) -> bool {
        let state = sync::lock(&self.state);
        state.initialized && !state.shutting_down && state.capabilities.user_questions
    }

    /// Whether the server has entered its single-flight shutdown.
    pub(crate) fn is_shutting_down(&self) -> bool {
        sync::lock(&self.state).shutting_down
    }

    /// Registers one pending outbound request under its session for
    /// session-disposal cancellation.
    pub(crate) fn begin_active_request(&self, outbound_id: &str, session_id: &str) -> u64 {
        let mut state = sync::lock(&self.state);
        let token = state.next_active_request.wrapping_add(1);
        state.next_active_request = token;
        let cancelled = state
            .sessions
            .get(session_id)
            .is_some_and(|record| record.is_disposed())
            .then_some(CancelCause::SessionDisposed);
        state.active_requests.insert(
            token,
            ActiveRequest {
                outbound_id: outbound_id.to_owned(),
                session_id: session_id.to_owned(),
                cancelled,
            },
        );
        token
    }

    /// Removes one active request entry.
    pub(crate) fn finish_active_request(&self, token: u64) {
        let removed = sync::lock(&self.state)
            .active_requests
            .remove(&token)
            .is_some();
        if removed {
            self.active_cv.notify_all();
        }
    }

    /// Marks every active request cancelled for shutdown and wakes
    /// every pending waiter; returns once the active table drains (the
    /// cancellation notices are written before the connection closes).
    fn cancel_all_active_requests(&self) {
        {
            let mut state = sync::lock(&self.state);
            for request in state.active_requests.values_mut() {
                request.cancelled.get_or_insert(CancelCause::Shutdown);
            }
        }
        self.connection
            .cancel_all_requests(&OutboundFailure::Cancelled(CancelCause::Shutdown));
        let deadline = Instant::now() + Duration::from_secs(5);
        let mut state = sync::lock(&self.state);
        while !state.active_requests.is_empty() {
            let now = Instant::now();
            if now >= deadline {
                warn(&format!(
                    "shutdown continues with {} pending answerer request(s) still settling",
                    state.active_requests.len()
                ));
                return;
            }
            let (guard, _) = self
                .active_cv
                .wait_timeout(state, deadline.saturating_duration_since(now))
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            state = guard;
        }
        drop(state);
    }

    /// Reads whether an active request was already cancelled (the
    /// register/write window close: the caller cancels its newly
    /// pending entry before waiting).
    pub(crate) fn active_request_cancel(&self, token: u64) -> Option<CancelCause> {
        sync::lock(&self.state)
            .active_requests
            .get(&token)
            .and_then(|request| request.cancelled)
    }

    /// Cancels every active outbound request owned by one disposed
    /// session.
    pub(crate) fn cancel_session_requests(&self, session_id: &str) {
        let targets: Vec<String> = {
            let mut state = sync::lock(&self.state);
            let mut ids = Vec::new();
            for request in state.active_requests.values_mut() {
                if request.session_id == session_id {
                    request
                        .cancelled
                        .get_or_insert(CancelCause::SessionDisposed);
                    ids.push(request.outbound_id.clone());
                }
            }
            drop(state);
            ids
        };
        for outbound_id in targets {
            self.connection.cancel_request(
                &outbound_id,
                &OutboundFailure::Cancelled(CancelCause::SessionDisposed),
            );
        }
    }

    /// Stores the answerer endpoint registration tokens.
    pub(crate) fn install_answerer_tokens(&self, approval: u64, questions: u64) {
        let mut state = sync::lock(&self.state);
        state.answerer_tokens = AnswererTokens {
            approval: Some(approval),
            questions: Some(questions),
        };
    }

    /// Takes the answerer endpoint tokens (shutdown cleanup).
    pub(crate) fn take_answerer_tokens(&self) -> AnswererTokens {
        std::mem::take(&mut sync::lock(&self.state).answerer_tokens)
    }

    /// Applies one process-local `goal/activation-changed` edge: a
    /// disarmed goal that is still active settles its query observers as
    /// stopped (the dsh `QueryActivity` listener).
    pub fn observe_goal_activation(&self, payload: &Value) {
        if payload.pointer("/goal/activation").and_then(Value::as_str) != Some("disarmed") {
            return;
        }
        let (Some(session_id), Some(goal_id)) = (
            payload.get("sessionId").and_then(Value::as_str),
            payload.pointer("/goal/id").and_then(Value::as_str),
        ) else {
            return;
        };
        let active = self
            .link
            .require(
                goals::SERVICE_NAME,
                goals::METHOD_GET,
                &json!({ "agent": session_id }),
            )
            .is_ok_and(|reply| {
                reply.pointer("/goal/phase").and_then(Value::as_str) == Some("active")
            });
        if active {
            self.activities.observe_goal_stopped(session_id, goal_id);
        }
    }

    /// The cross-plugin link (the engine's exit emission face).
    #[must_use]
    pub const fn link(&self) -> &Arc<dyn Link> {
        &self.link
    }

    /// The shared connection (the notify worker's frame writer).
    #[must_use]
    pub const fn connection(&self) -> &Arc<Connection> {
        &self.connection
    }

    /// The row config (the status mapping reads the deployment key).
    #[must_use]
    pub const fn config(&self) -> &Config {
        &self.config
    }

    /// The resolved initialize cwd (the test observation face).
    #[cfg(test)]
    #[must_use]
    pub fn adopted_cwd(&self) -> Option<String> {
        sync::lock(&self.state).cwd.clone()
    }

    /// Installs the notify worker's job sender (the shell spawns the
    /// worker after the server).
    pub fn install_jobs(&self, sender: Sender<Job>) {
        *sync::lock(&self.jobs) = Some(sender);
    }

    /// Enqueues one mirror job; a closed bridge drops it (teardown).
    pub fn enqueue(&self, job: Job) {
        let sender = sync::lock(&self.jobs).clone();
        if let Some(sender) = sender {
            let _ = sender.send(job);
        }
    }

    /// Waits until every job queued before this call has been processed
    /// by the notify worker (a no-op when no worker is installed). The
    /// query handler uses this to observe its command's synchronous
    /// events before deciding the command-admitted input state.
    pub fn flush_notify(&self) {
        let sender = sync::lock(&self.jobs).clone();
        let Some(sender) = sender else {
            return;
        };
        let (ack, receiver) = std::sync::mpsc::channel();
        if sender.send(Job::Barrier(ack)).is_ok() {
            let _ = receiver.recv();
        }
    }

    /// Reads one record by session id.
    #[must_use]
    pub fn record(&self, session_id: &str) -> Option<SessionSlot> {
        sync::lock(&self.state).sessions.get(session_id).cloned()
    }

    /// Wakes every parked watcher (any event may settle a descendant).
    pub fn wake_all(&self) {
        for record in sync::lock(&self.state).sessions.values() {
            record.wake();
        }
    }

    /// Marks one child id started and returns the `subagent.started`
    /// payload for the first edge (the per-run start edges dedup to one
    /// child-creation notification, the dsh created+header twin).
    #[must_use]
    pub fn note_subagent_start(&self, payload: &Value) -> Option<Value> {
        let id = payload.get("id").and_then(Value::as_str)?;
        let parent = payload.get("parent").and_then(Value::as_str)?;
        if payload.get("local").and_then(Value::as_bool) != Some(true) {
            // The protocol reports only in-process child sessions.
            return None;
        }
        let mut state = sync::lock(&self.state);
        state
            .seen_children
            .insert(id.to_owned())
            .then(|| json!({ "parentSessionId": parent, "childSessionId": id }))
    }

    /// Dispatches one request (the dsh `handleRequest` method table); an
    /// unknown method is an ordinary handler failure (`-32603` — the
    /// default handler is always installed). The sessionId/path type
    /// checks ride the dispatch arms (the dsh order: they precede the
    /// handlers' initialized gate).
    ///
    /// # Errors
    ///
    /// Returns the handler failure text (the `-32603` message).
    pub fn handle_request(&self, method: &str, params: &Value) -> Result<Value, String> {
        match method {
            wire::methods::INITIALIZE => self.initialize(params),
            wire::methods::SESSION_PROMPT => {
                if let Some(zone) = params.get("timeZone")
                    && !zone.is_string()
                {
                    return Err("session/prompt timeZone must be a string".to_owned());
                }
                self.prompt(params)
            }
            wire::methods::SESSION_QUERY => self.query_request(params),
            wire::methods::SESSION_RESUME => {
                let session_id = wire_session_id(
                    params,
                    true,
                    "session/resume requires a non-empty sessionId string",
                )?;
                if let Some(params) = params.as_object()
                    && let Some(key) = params
                        .keys()
                        .find(|key| *key != "sessionId" && *key != "permissionMode")
                {
                    return Err(format!(
                        "unknown session/resume parameter {key:?}; expected sessionId and optional permissionMode"
                    ));
                }
                let permission_mode = match params.get("permissionMode") {
                    None => None,
                    Some(value) => Some(
                        value
                            .as_str()
                            .filter(|mode| !mode.is_empty())
                            .ok_or_else(|| {
                                "session/resume permissionMode must be a non-empty string"
                                    .to_owned()
                            })?
                            .to_owned(),
                    ),
                };
                self.resume(&session_id, permission_mode.as_deref())
            }
            wire::methods::SESSION_WAIT => {
                let session_id =
                    wire_session_id(params, false, "session/wait requires a sessionId string")?;
                self.wait(&session_id)
            }
            wire::methods::SESSION_WORKING_DIRECTORY_GET => {
                let session_id = wire_session_id(
                    params,
                    true,
                    "working-directory requests require a non-empty sessionId",
                )?;
                self.working_directory(&session_id, None)
            }
            wire::methods::SESSION_WORKING_DIRECTORY_SET => {
                let session_id = wire_session_id(
                    params,
                    true,
                    "working-directory requests require a non-empty sessionId",
                )?;
                let path = params
                    .get("path")
                    .and_then(Value::as_str)
                    .ok_or_else(|| "working-directory set requires a path string".to_owned())?;
                self.working_directory(&session_id, Some(path))
            }
            wire::methods::SHUTDOWN => self.shutdown().map(|()| json!({})),
            other => Err(format!("unknown Fly Rafter SDK runtime method: {other}")),
        }
    }

    /// Validates and stores the SDK route (the dsh `initialize`).
    fn initialize(&self, params: &Value) -> Result<Value, String> {
        // The readiness boundary is structural: the engine starts only
        // after the boot facts land (the host relays them post-join), so
        // every request here already observes a settled tree.
        if let Some(approval) = params.get("approvalRequests")
            && !approval.is_boolean()
        {
            return Err("initialize approvalRequests must be a boolean".to_owned());
        }
        let approval_requests = params
            .get("approvalRequests")
            .and_then(Value::as_bool)
            .unwrap_or(false);
        let user_questions = params
            .pointer("/capabilities/userQuestions")
            .and_then(Value::as_bool)
            == Some(true);
        let reasoning_effort = match params.get("reasoningEffort") {
            None | Some(Value::Null) => None,
            Some(value) => {
                let text = value
                    .as_str()
                    .filter(|text| !text.is_empty())
                    .ok_or_else(|| {
                        "initialize reasoningEffort must be a non-empty string".to_owned()
                    })?;
                Some(text.to_owned())
            }
        };
        let max_tokens = match params.get("maxTokens") {
            None | Some(Value::Null) => None,
            Some(value) => Some(safe_positive_integer(value).ok_or_else(|| {
                "initialize maxTokens must be a positive safe integer".to_owned()
            })?),
        };
        let cwd = params
            .get("cwd")
            .and_then(Value::as_str)
            .ok_or_else(|| "initialize requires a cwd string".to_owned())?;
        let provider = params
            .get("provider")
            .and_then(Value::as_str)
            .ok_or_else(|| "initialize requires a provider string".to_owned())?;
        let model = params
            .get("model")
            .and_then(Value::as_str)
            .ok_or_else(|| "initialize requires a model string".to_owned())?;
        // The adapter-presence read (the dsh `hasAdapterFor` over the
        // live provider catalog).
        let catalog =
            self.link
                .require(llm::SERVICE_NAME, llm::METHOD_LIST_PROVIDERS, &json!({}))?;
        let listed = catalog
            .get("providers")
            .and_then(Value::as_array)
            .is_some_and(|entries| {
                entries
                    .iter()
                    .any(|entry| entry.get("id").and_then(Value::as_str) == Some(provider))
            });
        if !listed {
            return Err(format!("no adapter registered for provider \"{provider}\""));
        }
        // The exact-route precheck (the dsh `resolveCallConfig`): the
        // route resolves and a declared effort is one the model accepts.
        let info = self.link.require(
            llm::SERVICE_NAME,
            llm::METHOD_RESOLVE_MODEL_INFO,
            &json!({ "provider": provider, "model": model }),
        )?;
        if let Some(effort) = &reasoning_effort {
            let accepted = info
                .pointer("/reasoning/efforts")
                .and_then(Value::as_array)
                .is_some_and(|efforts| {
                    efforts
                        .iter()
                        .any(|entry| entry.get("id").and_then(Value::as_str) == Some(effort))
                });
            if !accepted {
                return Err(format!(
                    "reasoning effort \"{effort}\" is not supported by provider \"{provider}\" model \"{model}\""
                ));
            }
        }
        let resolved_cwd = resolve_path(cwd)?;
        // The dsh `awaitStartup`: give MCP first connections the
        // configured budget before the handshake answers; exhausted
        // budget logs what is still pending and leaves that work running.
        self.await_startup();
        {
            let mut state = sync::lock(&self.state);
            state.cwd = Some(resolved_cwd);
            state.provider = Some(provider.to_owned());
            state.model = Some(model.to_owned());
            state.reasoning_effort = reasoning_effort;
            state.max_tokens = max_tokens;
            state.capabilities = ClientCapabilities {
                approval_requests,
                user_questions,
            };
            state.initialized = true;
        }
        Ok(json!({
            "serverInfo": {
                "name": wire::SERVER_INFO_NAME,
                "version": env!("CARGO_PKG_VERSION"),
            }
        }))
    }

    /// Queues one identified prompt (the dsh `prompt`): the session
    /// lazily creates, images admit through the store, and the message
    /// rides a followup (an enqueue receipt).
    fn prompt(&self, params: &Value) -> Result<Value, String> {
        self.require_initialized()?;
        let time_zone = self.prompt_time_zone(params.get("timeZone"))?;
        let session_id = params
            .get("sessionId")
            .and_then(Value::as_str)
            .ok_or_else(|| "session/prompt requires a sessionId string".to_owned())?;
        let blocks = params
            .get("contentBlocks")
            .and_then(Value::as_array)
            .ok_or_else(|| "session/prompt requires a contentBlocks array".to_owned())?;
        self.prompt_with_zone(session_id, blocks, time_zone)
    }

    /// The prompt body after the time zone resolved.
    fn prompt_with_zone(
        &self,
        session_id: &str,
        blocks: &[Value],
        time_zone: Option<String>,
    ) -> Result<Value, String> {
        self.get_or_create_session(session_id)?;
        self.assert_live_agent(session_id)?;
        let content = crate::content::admit_prompt_content(self.link.as_ref(), blocks)?;
        // The admission crosses a store boundary where shutdown or an
        // agent-loop reload may detach the retained handle.
        self.assert_live_agent(session_id)?;
        let source = time_zone.map_or_else(
            || json!({ "kind": "user" }),
            |zone| json!({ "kind": "user", "clientTimeZone": zone }),
        );
        let message = json!({
            "role": "user",
            "id": Uuid::new_v4().to_string(),
            "content": content,
            "source": source,
        });
        let message_id = message
            .get("id")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_owned();
        self.link.require(
            agent::SERVICE_NAME,
            agent::METHOD_FOLLOWUP,
            &json!({ "sessionId": session_id, "message": message }),
        )?;
        Ok(json!({ "messageId": message_id }))
    }

    /// Validates `session/query` dispatch parameters and content blocks
    /// before routing (the dsh `handleRequest` case arm).
    fn query_request(&self, params: &Value) -> Result<Value, String> {
        let valid_keys = params.as_object().is_some_and(|object| {
            object
                .keys()
                .all(|key| matches!(key.as_str(), "sessionId" | "contentBlocks" | "timeZone"))
        });
        let session_id = params
            .get("sessionId")
            .and_then(Value::as_str)
            .filter(|session| !session.is_empty() && valid_keys)
            .ok_or_else(|| {
                "session/query requires a non-empty sessionId and contentBlocks, with an optional timeZone"
                    .to_owned()
            })?;
        if let Some(zone) = params.get("timeZone")
            && !zone.is_string()
        {
            return Err("session/query timeZone must be a string".to_owned());
        }
        let blocks = query::query_content(params.get("contentBlocks"))?;
        self.query(session_id, &blocks, params.get("timeZone"))
    }

    /// Dispatches one validated query: a recognized native command runs
    /// through the `commands` service and returns its execution receipt;
    /// every other input keeps its block order and rides the prompt path
    /// (the dsh `query`).
    fn query(
        &self,
        session_id: &str,
        blocks: &[Value],
        time_zone: Option<&Value>,
    ) -> Result<Value, String> {
        self.require_initialized()?;
        if sync::lock(&self.state).shutting_down {
            return Err("SDK server is shutting down".to_owned());
        }
        let resolved_zone = self.prompt_time_zone(time_zone)?;
        let first_text = blocks.iter().enumerate().find_map(|(index, block)| {
            (block.get("type").and_then(Value::as_str) == Some("text"))
                .then(|| block.get("text").and_then(Value::as_str))
                .flatten()
                .map(|text| (index, text))
        });
        if let Some((text_index, text)) = first_text
            && query::trim_js(text).starts_with('/')
        {
            self.get_or_create_session(session_id)?;
            self.assert_live_agent(session_id)?;
            let listed = self.link.require(
                commands::SERVICE_NAME,
                commands::METHOD_LIST,
                &json!({ "agent": session_id }),
            );
            if let Ok(listed) = listed {
                let descriptors: &[Value] = listed
                    .get("commands")
                    .and_then(Value::as_array)
                    .map_or(&[], Vec::as_slice);
                if let Some(line) = query::query_command(text, descriptors) {
                    let images = query::query_command_images(blocks, text_index)?;
                    // The dsh command executor admits encoded images into
                    // the durable store before the handler sees its
                    // attachments; the wire has no in-process store, so
                    // admit them here through the same store face.
                    let prompt_blocks: Vec<Value> = images
                        .iter()
                        .map(|image| {
                            let mut block = json!({
                                "type": "image",
                                "data": image.get("data").cloned().unwrap_or(Value::Null),
                                "mimeType": image.get("mediaType").cloned().unwrap_or(Value::Null),
                            });
                            if let Some(name) = image.get("name") {
                                block["name"] = name.clone();
                            }
                            block
                        })
                        .collect();
                    let attachments =
                        crate::content::admit_prompt_content(self.link.as_ref(), &prompt_blocks)?;
                    let activity = self
                        .activities
                        .begin(session_id, Arc::clone(&self.connection));
                    let execution = self.execute_query_command(session_id, &line, &attachments);
                    self.flush_notify();
                    activity.release_invocation();
                    match execution {
                        Ok(execution) => {
                            activity.accept(&execution);
                            return Ok(json!({ "kind": "command", "execution": execution }));
                        }
                        Err(error) => {
                            activity.close();
                            return Err(error);
                        }
                    }
                }
            }
        }
        let receipt = self.prompt_with_zone(session_id, blocks, resolved_zone)?;
        let mut reply = json!({ "kind": "prompt" });
        if let Some(object) = reply.as_object_mut()
            && let Some(message_id) = receipt.get("messageId")
        {
            object.insert("messageId".to_owned(), message_id.clone());
        }
        Ok(reply)
    }

    /// Executes one recognized native command line and projects its
    /// `CommandExecution` receipt (the dsh `commands.execute` arm).
    fn execute_query_command(
        &self,
        session_id: &str,
        line: &str,
        images: &[Value],
    ) -> Result<Value, String> {
        let reply = self.link.require(
            commands::SERVICE_NAME,
            commands::METHOD_EXECUTE,
            &json!({
                "agent": session_id,
                "rawInput": line,
                "attachments": images,
            }),
        )?;
        if reply.get("matched").and_then(Value::as_bool) != Some(true) {
            return Err("The selected command is unavailable in this SDK profile".to_owned());
        }
        Ok(json!({
            "commandId": reply.get("commandId").cloned().unwrap_or(Value::Null),
            "result": reply.get("result").cloned().unwrap_or(Value::Null),
        }))
    }

    /// Resolves the canonical prompt zone (the dsh `promptTimeZone`): an
    /// explicit value must canonicalize; an omitted value samples the
    /// process zone and canonicalizes it, or records none when unusable.
    fn prompt_time_zone(&self, requested: Option<&Value>) -> Result<Option<String>, String> {
        match requested {
            None => Ok(self.sampled_process_zone()),
            Some(Value::String(requested)) => {
                let reply = self.link.require(
                    time_context::SERVICE_NAME,
                    time_context::METHOD_CANONICALIZE_ZONE,
                    &json!({ "value": requested }),
                )?;
                reply.get("zone").and_then(Value::as_str).map_or_else(
                    || {
                        Err(format!(
                            "timeZone must be UTC or a valid IANA Area/Location name: {}",
                            serde_json::to_string(requested)
                                .unwrap_or_else(|_| format!("\"{requested}\""))
                        ))
                    },
                    |zone| Ok(Some(zone.to_owned())),
                )
            }
            Some(_) => Err("timeZone must be a string".to_owned()),
        }
    }

    /// Samples the process zone through the time-context owner.
    fn sampled_process_zone(&self) -> Option<String> {
        self.link
            .require(
                time_context::SERVICE_NAME,
                time_context::METHOD_PROCESS_ZONE,
                &json!({}),
            )
            .ok()
            .and_then(|reply| reply.get("zone").and_then(Value::as_str).map(str::to_owned))
    }

    /// Restores one persisted session without sending input (the dsh
    /// `resume`); a missing or occupied session refuses, never a
    /// replacement. An explicit permission preset resolves before the
    /// history opens and persists after the restore.
    fn resume(&self, session_id: &str, permission_mode: Option<&str>) -> Result<Value, String> {
        self.require_initialized()?;
        {
            let state = sync::lock(&self.state);
            if state.shutting_down {
                return Err("SDK server is shutting down".to_owned());
            }
            if state.sessions.contains_key(session_id) || state.creations.contains_key(session_id) {
                return Err(format!(
                    "SDK session is already open or opening: {session_id}"
                ));
            }
        }
        if let Some(mode) = permission_mode {
            self.link.require(
                permission_presets::SERVICE_NAME,
                permission_presets::METHOD_RESOLVE,
                &json!({ "name": mode }),
            )?;
        }
        self.refuse_subagent_resume(session_id)?;
        self.open_session(session_id, true, permission_mode)?;
        Ok(json!({}))
    }

    /// Refuses resuming a stored subagent session directly (the dsh
    /// `createSession` origin guard; the stored listing is the fr read
    /// face).
    fn refuse_subagent_resume(&self, session_id: &str) -> Result<(), String> {
        let listed = self.link.require(
            session_persistence::SERVICE_NAME,
            session_persistence::METHOD_PERSISTED_LIST,
            &json!({}),
        );
        if let Ok(listed) = listed {
            let subagent = listed
                .get("sessions")
                .and_then(Value::as_array)
                .is_some_and(|sessions| {
                    sessions.iter().any(|row| {
                        let header = row.get("header").unwrap_or(row);
                        header.get("id").and_then(Value::as_str) == Some(session_id)
                            && header.get("origin").and_then(Value::as_str) == Some("subagent")
                    })
                });
            if subagent {
                return Err(format!(
                    "subagent session \"{session_id}\" cannot be resumed directly; resume its root session instead"
                ));
            }
        }
        Ok(())
    }

    /// Waits up to the configured `startup-wait-ms` for MCP first
    /// connections to settle (the dsh `awaitStartup`); an exhausted budget
    /// logs what is still pending and continues.
    fn await_startup(&self) {
        let timeout_ms = self.config.startup_wait_ms;
        if timeout_ms == 0 {
            return;
        }
        let deadline = std::time::Instant::now() + std::time::Duration::from_millis(timeout_ms);
        loop {
            let reply = self.link.require(
                mcp_manager::SERVICE_NAME,
                mcp_manager::METHOD_WHEN_SETTLED,
                &json!({}),
            );
            let Ok(reply) = reply else {
                return;
            };
            let pending: Vec<String> = reply
                .get("pending")
                .and_then(Value::as_array)
                .map(|items| {
                    items
                        .iter()
                        .filter_map(Value::as_str)
                        .map(str::to_owned)
                        .collect()
                })
                .unwrap_or_default();
            if pending.is_empty() {
                return;
            }
            if std::time::Instant::now() >= deadline {
                let mut err = std::io::stderr().lock();
                let _ = std::io::Write::write_fmt(
                    &mut err,
                    format_args!(
                        "fr: sdk: initialize continues after {timeout_ms} ms while MCP servers are still connecting: {}\n",
                        pending.join(", ")
                    ),
                );
                return;
            }
            let pause = std::time::Duration::from_millis(25)
                .min(deadline.saturating_duration_since(std::time::Instant::now()));
            let pair = (std::sync::Mutex::new(()), std::sync::Condvar::new());
            let guard = sync::lock(&pair.0);
            let _ = pair
                .1
                .wait_timeout(guard, pause)
                .unwrap_or_else(std::sync::PoisonError::into_inner);
        }
    }

    /// Waits for an existing owned session and its managed descendants
    /// (the dsh `wait`): never creates, rethrows a live uncured failure,
    /// and exits only on the stable idle-seq recheck.
    fn wait(&self, session_id: &str) -> Result<Value, String> {
        self.require_initialized()?;
        let record = self
            .record(session_id)
            .ok_or_else(|| format!("unknown SDK session: {session_id}"))?;
        loop {
            self.assert_live_agent(session_id)?;
            record.mirror.wait_idle();
            let (_, idle_seq) = record.mirror.observe();
            let progressing = self.children_progressing(session_id);
            self.assert_live_agent(session_id)?;
            let (idle_now, seq_now) = record.mirror.observe();
            if !progressing && idle_now && seq_now == idle_seq {
                if let Some(failure) = record.live_failure() {
                    return Err(failure.message);
                }
                return Ok(json!({}));
            }
            // A shutdown cleared this record: the loop refuses instead
            // of parking on a bridge that no longer delivers news.
            if record.is_closing() {
                return Err("SDK server is shutting down".to_owned());
            }
        }
    }

    /// The working-directory family (the dsh `getWorkingDirectory` /
    /// `setWorkingDirectory`): lazy creation, no model turn.
    fn working_directory(&self, session_id: &str, path: Option<&str>) -> Result<Value, String> {
        self.require_initialized()?;
        let record = self.get_or_create_session(session_id)?;
        self.assert_live_agent(session_id)?;
        let reply = match path {
            None => self.link.require(
                working_directory::SERVICE_NAME,
                working_directory::METHOD_ENSURE,
                &json!({ "agent": record.session_id }),
            )?,
            Some(path) => self.link.require(
                working_directory::SERVICE_NAME,
                working_directory::METHOD_SET,
                &json!({ "agent": record.session_id, "path": path }),
            )?,
        };
        let cwd = reply
            .get("cwd")
            .and_then(Value::as_str)
            .ok_or_else(|| "working-directory reply carries no cwd".to_owned())?;
        Ok(json!({ "cwd": cwd }))
    }

    /// The process-level shutdown (the dsh `shutdown`): one flight; the
    /// racing callers share the outcome.
    ///
    /// # Errors
    ///
    /// Returns the single aggregated teardown failure.
    pub fn shutdown(&self) -> Result<(), String> {
        let role = {
            let mut guard = sync::lock(&self.shutdown_flight);
            let existing = guard.as_ref().map(Arc::clone);
            let role = existing.map_or_else(
                || {
                    let flight = Arc::new(ShutdownFlight::default());
                    *guard = Some(Arc::clone(&flight));
                    FlightRole::Leader(flight)
                },
                FlightRole::Follower,
            );
            drop(guard);
            role
        };
        match role {
            FlightRole::Leader(flight) => {
                let outcome = self.perform_shutdown();
                flight.settle(outcome.clone());
                outcome
            }
            FlightRole::Follower(flight) => flight.wait(),
        }
    }

    /// The shutdown sequence (the dsh `performShutdown` order): pending
    /// creations settle first, the table clears, notifications stop, the
    /// descendants drain, the handles dispose, failures aggregate.
    fn perform_shutdown(&self) -> Result<(), String> {
        sync::lock(&self.state).shutting_down = true;
        // Pending server-to-client requests settle before any provider
        // call below can block on a lock the asker thread holds; the
        // active table drains so cancellation notices are written before
        // the connection closes.
        self.cancel_all_active_requests();
        self.unregister_answerers();
        self.activities.close_all();
        // The in-flight creations settle (allSettled: failures
        // tolerated, only completion matters).
        let slots: Vec<Arc<CreationSlot>> = {
            let mut state = sync::lock(&self.state);
            std::mem::take(&mut state.creations).into_values().collect()
        };
        for slot in slots {
            let _ = slot.wait();
        }
        // The records close (in-flight waits wake and refuse) and the
        // table clears.
        let records: Vec<SessionSlot> = {
            let mut state = sync::lock(&self.state);
            std::mem::take(&mut state.sessions).into_values().collect()
        };
        for record in &records {
            record.mark_closing();
            record.wake();
        }
        // The notification bridge stops (the dsh disposer-pop point).
        *sync::lock(&self.jobs) = None;
        let mut failures: Vec<String> = Vec::new();
        let ids: Vec<String> = records
            .iter()
            .map(|record| record.session_id.clone())
            .collect();
        if let Err(error) = self.link.require(
            subagents::SERVICE_NAME,
            subagents::METHOD_DRAIN_DESCENDANTS,
            &json!({ "sessionIds": ids }),
        ) {
            failures.push(error);
        }
        for record in &records {
            if let Err(error) = self.link.require(
                agent::SERVICE_NAME,
                agent::METHOD_DISPOSE,
                &json!({ "sessionId": record.session_id }),
            ) {
                failures.push(error);
            }
        }
        if failures.len() == 1 {
            return Err(failures.remove(0));
        }
        if failures.len() > 1 {
            return Err(format!(
                "SDK server teardown failed: {}",
                failures.join("; ")
            ));
        }
        Ok(())
    }

    /// Whether the route is initialized.
    fn require_initialized(&self) -> Result<(), String> {
        if sync::lock(&self.state).initialized {
            Ok(())
        } else {
            Err("SDK server is not initialized".to_owned())
        }
    }

    /// The liveness probe (the dsh `assertLiveAgent`): a disposed
    /// handle refuses.
    fn assert_live_agent(&self, session_id: &str) -> Result<(), String> {
        let reply = self.link.require(
            agent::SERVICE_NAME,
            agent::METHOD_LIVE,
            &json!({ "sessionId": session_id }),
        )?;
        if reply.get("live").and_then(Value::as_bool) == Some(true) {
            Ok(())
        } else {
            Err(format!(
                "session agent was disposed outside the server: {session_id}"
            ))
        }
    }

    /// The descendant probe (the dsh `subagents?.waitForChildren`
    /// projection over the non-blocking wire join probe); an absent or
    /// refusing service reads no children.
    fn children_progressing(&self, session_id: &str) -> bool {
        self.link
            .require(
                subagents::SERVICE_NAME,
                subagents::METHOD_WAIT_FOR_CHILDREN,
                &json!({ "sessionId": session_id }),
            )
            .is_ok_and(|reply| {
                reply
                    .get("progressing")
                    .and_then(Value::as_bool)
                    .unwrap_or(false)
            })
    }

    /// The lazily created or retained session record (the dsh
    /// `getOrCreateSession`).
    fn get_or_create_session(&self, session_id: &str) -> Result<SessionSlot, String> {
        {
            let state = sync::lock(&self.state);
            if state.shutting_down {
                return Err("SDK server is shutting down".to_owned());
            }
            if let Some(record) = state.sessions.get(session_id) {
                return Ok(Arc::clone(record));
            }
        }
        self.open_session(session_id, false, None)
    }

    /// Opens one session (the dsh `openSession`): the creation slot
    /// dedups racers onto one shared outcome; a resume refuses an
    /// occupied session instead of replacing it.
    fn open_session(
        &self,
        session_id: &str,
        resume: bool,
        permission_mode: Option<&str>,
    ) -> Result<SessionSlot, String> {
        let slot = {
            let mut state = sync::lock(&self.state);
            if let Some(record) = state.sessions.get(session_id).map(Arc::clone) {
                if resume {
                    return Err(format!(
                        "SDK session is already open or opening: {session_id}"
                    ));
                }
                return Ok(record);
            }
            if let Some(slot) = state.creations.get(session_id).map(Arc::clone) {
                // The racer parks OUTSIDE the state lock: the return
                // expression evaluates before the guard drops, and the
                // creator needs this same lock for its route read.
                drop(state);
                return slot.wait();
            }
            let slot = Arc::new(CreationSlot::default());
            state
                .creations
                .insert(session_id.to_owned(), Arc::clone(&slot));
            slot
        };
        let outcome = self.create_session(session_id, resume, permission_mode);
        slot.settle(outcome.clone());
        sync::lock(&self.state).creations.remove(session_id);
        outcome
    }

    /// Creates the session record over the agent face (the dsh
    /// `createSession`): the initialize route rides every SDK-created
    /// agent; a resume keeps the stored identity and directory and
    /// applies its explicit permission preset before the record becomes
    /// visible.
    fn create_session(
        &self,
        session_id: &str,
        resume: bool,
        permission_mode: Option<&str>,
    ) -> Result<SessionSlot, String> {
        let created_preset = if resume || !self.config.agent_presets {
            None
        } else {
            Some(presets::resolve(self.link.as_ref(), None)?)
        };
        let mut payload = if resume {
            json!({ "sessionId": session_id })
        } else {
            let cwd = sync::lock(&self.state).cwd.clone();
            created_preset.as_ref().map_or_else(
                || json!({ "sessionId": session_id, "cwd": cwd }),
                |preset| {
                    json!({
                        "sessionId": session_id,
                        "meta": { "cwd": &cwd, "agentPreset": preset },
                        "cwd": cwd,
                    })
                },
            )
        };
        // The initialize route rides the agent-options projection;
        // absent optionals drop (the dsh conditional spread).
        let route = sync::lock(&self.state);
        if let Some(value) = &route.provider {
            payload["provider"] = json!(value);
        }
        if let Some(value) = &route.model {
            payload["model"] = json!(value);
        }
        if let Some(value) = &route.reasoning_effort {
            payload["reasoningEffort"] = json!(value);
        }
        if let Some(value) = &route.max_tokens {
            payload["maxTokens"] = json!(value);
        }
        drop(route);
        let (selector, face) = if resume {
            (agent::METHOD_RESUME, "resume")
        } else {
            (agent::METHOD_CREATE, "create")
        };
        self.link
            .require(agent::SERVICE_NAME, selector, &payload)
            .map_err(|error| format!("agent {face} failed: {error}"))?;
        let mounted_preset = if resume && self.config.agent_presets {
            match presets::recorded_preset(self.link.as_ref(), session_id)
                .and_then(|id| presets::resolve(self.link.as_ref(), id.as_deref()))
            {
                Ok(preset) => Some(preset),
                Err(error) => {
                    self.dispose_session(session_id);
                    return Err(error);
                }
            }
        } else {
            created_preset
        };
        if let Some(preset) = &mounted_preset
            && let Err(error) = presets::mount(self.link.as_ref(), session_id, preset)
        {
            self.dispose_session(session_id);
            return Err(error);
        }
        if let Some(mode) = permission_mode
            && let Err(error) = self.link.require(
                permission_presets::SERVICE_NAME,
                permission_presets::METHOD_SET,
                &json!({ "session": session_id, "name": mode }),
            )
        {
            // A failed preset write must not leave a live session with
            // the old permissions behind an already-claimed record.
            self.dispose_session(session_id);
            return Err(error);
        }
        let record = SessionRecord::new(session_id);
        sync::lock(&self.state)
            .sessions
            .insert(session_id.to_owned(), Arc::clone(&record));
        Ok(record)
    }

    /// Releases a created or restored Agent after a failed apply (the dsh
    /// setup-throw disposal); a failed dispose is a stderr diagnostic.
    fn dispose_session(&self, session_id: &str) {
        if let Err(error) = self.link.require(
            agent::SERVICE_NAME,
            agent::METHOD_DISPOSE,
            &json!({ "sessionId": session_id }),
        ) {
            let _ = std::io::Write::write_fmt(
                &mut std::io::stderr(),
                format_args!(
                    "fr: sdk: dispose of \"{session_id}\" after a failed session setup failed: {error}\n"
                ),
            );
        }
    }
}

/// The dispatch-level sessionId extraction (the dsh handleRequest case
/// arms: non-empty when required, plain string otherwise).
fn wire_session_id(params: &Value, non_empty: bool, refusal: &str) -> Result<String, String> {
    let text = params
        .get("sessionId")
        .and_then(Value::as_str)
        .filter(|candidate| !non_empty || !candidate.is_empty())
        .ok_or_else(|| refusal.to_owned())?;
    Ok(text.to_owned())
}

/// The dsh safe-integer admission: a positive integral value up to
/// `2^53 - 1` (a JSON `1.0` spells the same number as `1`).
fn safe_positive_integer(value: &Value) -> Option<u64> {
    if let Some(exact) = value.as_u64() {
        return (1..=MAX_SAFE_INTEGER).contains(&exact).then_some(exact);
    }
    let float = value.as_f64()?;
    if float.fract() != 0.0 || float < 1.0 || float > SAFE_INTEGER_CEILING {
        return None;
    }
    #[expect(
        clippy::cast_sign_loss,
        reason = "the 1.0 floor gate keeps the value positive"
    )]
    #[expect(
        clippy::cast_possible_truncation,
        reason = "the fract() gate makes the cast exact"
    )]
    let exact = float as u64;
    debug_assert!((1..=MAX_SAFE_INTEGER).contains(&exact));
    Some(exact)
}

/// Resolves one declared cwd the dsh `resolve` way: absolute paths stay,
/// relative paths join the process working directory, both normalize
/// lexically.
fn resolve_path(declared: &str) -> Result<String, String> {
    let path = Path::new(declared);
    let absolute = if path.is_absolute() {
        path.to_path_buf()
    } else {
        let current = std::env::current_dir()
            .map_err(|error| format!("the process working directory is unavailable: {error}"))?;
        current.join(path)
    };
    Ok(lexical_clean(&absolute))
}

/// The lexical normalization over an absolute path (`.` dropped, `..`
/// clamped at the root; the dsh `path.resolve` cleanup without
/// filesystem I/O).
fn lexical_clean(path: &Path) -> String {
    let mut parts: Vec<std::ffi::OsString> = vec![std::ffi::OsString::from("/")];
    for component in path.components() {
        match component {
            Component::RootDir | Component::CurDir => {}
            Component::ParentDir => {
                if parts.last().is_some_and(|part| part != "/") {
                    parts.pop();
                }
            }
            other => parts.push(other.as_os_str().to_owned()),
        }
    }
    let mut cleaned = std::path::PathBuf::new();
    for part in parts {
        cleaned.push(part);
    }
    cleaned.to_string_lossy().into_owned()
}

#[cfg(test)]
mod answerer_tests;
#[cfg(test)]
mod tests;
