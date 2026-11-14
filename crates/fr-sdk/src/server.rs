//! The SDK session server: the seven request methods, the session
//! table, the route state, and the single-flight shutdown (the dsh
//! `HarnessSdkJsonRpcServer` port).
//!
//! Semantics ride the dsh wire authority: `initialize` validates the
//! route against the live provider catalog (the composition-equivalent
//! of the dsh fallback mount: the bundle's `llm-primary` row always
//! provides `deepseek-official`, so an unlisted provider refuses);
//! `session/prompt` queues a followup (an enqueue receipt, never turn
//! output); `session/wait` never creates and rethrows a live uncured
//! failure; the working-directory family lazily creates without a model
//! turn; `shutdown` converges once (pending creations settle first,
//! descendants drain, handles dispose, failures aggregate).

use std::collections::{HashMap, HashSet};
use std::path::{Component, Path};
use std::sync::mpsc::Sender;
use std::sync::{Arc, Condvar, Mutex};

use serde_json::{Value, json};
use uuid::Uuid;

use fr_wire::services::working_directory;
use fr_wire::services::{agent, llm, subagents};

use crate::config::Config;
use crate::engine::Connection;
use crate::link::Link;
use crate::notify::Job;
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
    sessions: HashMap<String, SessionSlot>,
    creations: HashMap<String, Arc<CreationSlot>>,
    seen_children: HashSet<String>,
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
    shutdown_flight: Mutex<Option<Arc<ShutdownFlight>>>,
    jobs: Mutex<Option<Sender<Job>>>,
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
            config: *config,
            state: Mutex::new(State {
                provider: Some(FALLBACK_PROVIDER.to_owned()),
                model: Some(FALLBACK_MODEL.to_owned()),
                ..State::default()
            }),
            shutdown_flight: Mutex::new(None),
            jobs: Mutex::new(None),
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
            wire::methods::SESSION_PROMPT => self.prompt(params),
            wire::methods::SESSION_RESUME => {
                let session_id = wire_session_id(
                    params,
                    true,
                    "session/resume requires a non-empty sessionId string",
                )?;
                self.resume(&session_id)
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
        {
            let mut state = sync::lock(&self.state);
            state.cwd = Some(resolved_cwd);
            state.provider = Some(provider.to_owned());
            state.model = Some(model.to_owned());
            state.reasoning_effort = reasoning_effort;
            state.max_tokens = max_tokens;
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
        let session_id = params
            .get("sessionId")
            .and_then(Value::as_str)
            .ok_or_else(|| "session/prompt requires a sessionId string".to_owned())?;
        let blocks = params
            .get("contentBlocks")
            .and_then(Value::as_array)
            .ok_or_else(|| "session/prompt requires a contentBlocks array".to_owned())?;
        self.get_or_create_session(session_id)?;
        self.assert_live_agent(session_id)?;
        let content = crate::content::admit_prompt_content(self.link.as_ref(), blocks)?;
        // The admission crosses a store boundary where shutdown or an
        // agent-loop reload may detach the retained handle.
        self.assert_live_agent(session_id)?;
        let message = json!({
            "role": "user",
            "id": Uuid::new_v4().to_string(),
            "content": content,
            "source": { "kind": "user" },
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

    /// Restores one persisted session without sending input (the dsh
    /// `resume`); a missing or occupied session refuses, never a
    /// replacement.
    fn resume(&self, session_id: &str) -> Result<Value, String> {
        self.require_initialized()?;
        if sync::lock(&self.state).shutting_down {
            return Err("SDK server is shutting down".to_owned());
        }
        self.open_session(session_id, true)?;
        Ok(json!({}))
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
        self.open_session(session_id, false)
    }

    /// Opens one session (the dsh `openSession`): the creation slot
    /// dedups racers onto one shared outcome; a resume refuses an
    /// occupied session instead of replacing it.
    fn open_session(&self, session_id: &str, resume: bool) -> Result<SessionSlot, String> {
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
        let outcome = self.create_session(session_id, resume);
        slot.settle(outcome.clone());
        sync::lock(&self.state).creations.remove(session_id);
        outcome
    }

    /// Creates the session record over the agent face (the dsh
    /// `createSession`): the initialize route rides every SDK-created
    /// agent; a resume keeps the stored identity and directory.
    fn create_session(&self, session_id: &str, resume: bool) -> Result<SessionSlot, String> {
        let mut payload = if resume {
            json!({ "sessionId": session_id })
        } else {
            json!({
                "sessionId": session_id,
                "cwd": sync::lock(&self.state).cwd.clone(),
            })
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
        let record = SessionRecord::new(session_id);
        sync::lock(&self.state)
            .sessions
            .insert(session_id.to_owned(), Arc::clone(&record));
        Ok(record)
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
mod tests {
    use std::sync::Arc;
    use std::time::Duration;

    use serde_json::{Value, json};

    use super::{Server, safe_positive_integer};
    use crate::config::Config;
    use crate::engine::Connection;
    use crate::link::ScriptedLink;

    /// The service faces (the fr-wire vocabulary spellings).
    const AGENT: &str = fr_wire::services::agent::SERVICE_NAME;
    const LLM: &str = fr_wire::services::llm::SERVICE_NAME;
    const WD: &str = fr_wire::services::working_directory::SERVICE_NAME;
    const SUBAGENTS: &str = fr_wire::services::subagents::SERVICE_NAME;

    /// Builds a scripted link answering the SDK service faces.
    fn scripted(
        handler: impl Fn(&str, u32, &Value) -> Result<Value, String> + Send + Sync + 'static,
    ) -> Arc<ScriptedLink> {
        ScriptedLink::new(handler)
    }

    /// One initialized server over the scripted link.
    fn server_with(link: Arc<ScriptedLink>) -> Arc<Server> {
        let connection = Arc::new(Connection::new(Arc::new(crate::engine::StdioWriter)));
        Arc::new(Server::new(link, connection, &Config::default()))
    }

    fn initialize(server: &Server, overrides: &Value) -> Result<Value, String> {
        let mut params = json!({
            "cwd": "/work",
            "provider": "deepseek-official",
            "model": "deepseek-flash"
        });
        if let Some(object) = overrides.as_object() {
            for (key, value) in object {
                if value.is_null() {
                    params.as_object_mut().expect("object").remove(key);
                } else {
                    params[key] = value.clone();
                }
            }
        }
        server.handle_request("initialize", &params)
    }

    /// Scripts the happy llm faces: the deepseek route listed and
    /// resolved, the flash model declaring both efforts.
    fn llm_ok(service: &str, method: u32, _payload: &Value) -> Result<Value, String> {
        if service == LLM && method == fr_wire::services::llm::METHOD_LIST_PROVIDERS {
            return Ok(json!({ "providers": [{ "id": "deepseek-official", "name": "DeepSeek" }] }));
        }
        if service == LLM && method == fr_wire::services::llm::METHOD_RESOLVE_MODEL_INFO {
            return Ok(json!({
                "inputModalities": ["text"],
                "reasoning": { "efforts": [{ "id": "low" }, { "id": "high" }], "defaultEffort": "low" }
            }));
        }
        Err(format!("service {service} method {method} is not scripted"))
    }

    #[test]
    fn initialize_answers_the_wire_stable_serverinfo() {
        let server = server_with(scripted(llm_ok));
        let reply = initialize(&server, &json!({})).expect("initialized");
        assert_eq!(reply["serverInfo"]["name"], json!("fly-rafter-sdk-runtime"));
        assert_eq!(
            reply["serverInfo"]["version"],
            json!(env!("CARGO_PKG_VERSION"))
        );
    }

    #[test]
    fn initialize_refuses_an_empty_effort_and_a_non_positive_max_tokens() {
        let server = server_with(scripted(llm_ok));
        let error =
            initialize(&server, &json!({ "reasoningEffort": "" })).expect_err("empty effort");
        assert!(
            error.contains("reasoningEffort must be a non-empty string"),
            "{error}"
        );
        for bad in [json!(0), json!(-3), json!(1.5), json!("ten")] {
            let error = initialize(&server, &json!({ "maxTokens": bad })).expect_err("bad tokens");
            assert!(
                error.contains("maxTokens must be a positive safe integer"),
                "{bad}: {error}"
            );
        }
        let ok = initialize(
            &server,
            &json!({ "reasoningEffort": "low", "maxTokens": 1024 }),
        )
        .expect("legal route");
        assert_eq!(ok["serverInfo"]["name"], json!("fly-rafter-sdk-runtime"));
    }

    #[test]
    fn initialize_refuses_an_unlisted_provider_with_the_verbatim_wording() {
        let server = server_with(scripted(llm_ok));
        let error = initialize(&server, &json!({ "provider": "openai" })).expect_err("no adapter");
        assert_eq!(error, "no adapter registered for provider \"openai\"");
    }

    #[test]
    fn initialize_refuses_an_effort_the_model_does_not_declare() {
        let server = server_with(scripted(llm_ok));
        let error = initialize(&server, &json!({ "reasoningEffort": "max" }))
            .expect_err("unsupported effort");
        assert!(
            error.contains("reasoning effort \"max\" is not supported"),
            "{error}"
        );
    }

    #[test]
    fn initialize_resolves_a_relative_cwd_against_the_process_directory() {
        let server = server_with(scripted(llm_ok));
        initialize(&server, &json!({ "cwd": "relative/dir" })).expect("initialized");
        let facts = server.adopted_cwd().expect("the resolved cwd stored");
        let current = std::env::current_dir().expect("process cwd");
        assert_eq!(
            facts,
            current.join("relative/dir").to_string_lossy().into_owned()
        );
    }

    #[test]
    fn the_three_pre_initialize_families_refuse() {
        let server = server_with(scripted(|_service, _method, _payload| Ok(json!({}))));
        for (method, params) in [
            (
                "session/prompt",
                json!({ "sessionId": "s", "contentBlocks": [] }),
            ),
            ("session/resume", json!({ "sessionId": "s" })),
            ("session/working-directory/get", json!({ "sessionId": "s" })),
        ] {
            let error = server.handle_request(method, &params).expect_err(method);
            assert_eq!(error, "SDK server is not initialized", "{method}");
        }
    }

    #[test]
    fn prompt_lazily_creates_and_queues_a_followup_with_the_route() {
        let calls = Arc::new(std::sync::Mutex::new(Vec::new()));
        let calls_sink = Arc::clone(&calls);
        let link = scripted(move |service, method, payload| {
            if service == LLM {
                return llm_ok(service, method, payload);
            }
            calls_sink.lock().expect("calls lock").push((
                service.to_owned(),
                method,
                payload.clone(),
            ));
            if service == AGENT && method == fr_wire::services::agent::METHOD_LIVE {
                return Ok(json!({ "live": true }));
            }
            if service == AGENT && method == fr_wire::services::agent::METHOD_CREATE {
                return Ok(json!({ "sessionId": payload["sessionId"] }));
            }
            if service == AGENT && method == fr_wire::services::agent::METHOD_FOLLOWUP {
                return Ok(json!({}));
            }
            Ok(json!({}))
        });
        let server = server_with(link);
        initialize(&server, &json!({ "maxTokens": 512 })).expect("initialized");
        let reply = server
            .handle_request(
                "session/prompt",
                &json!({
                    "sessionId": "sdk-session",
                    "contentBlocks": [{ "type": "text", "text": "hi" }]
                }),
            )
            .expect("prompt queued");
        assert!(reply["messageId"].as_str().is_some_and(|id| !id.is_empty()));
        let recorded = calls.lock().expect("calls lock").clone();
        let create = recorded
            .iter()
            .find(|(_, method, _)| *method == fr_wire::services::agent::METHOD_CREATE)
            .expect("the create call");
        assert_eq!(create.2["sessionId"], json!("sdk-session"));
        assert_eq!(create.2["cwd"], json!("/work"));
        assert_eq!(create.2["maxTokens"], json!(512));
        let followup = recorded
            .iter()
            .find(|(_, method, _)| *method == fr_wire::services::agent::METHOD_FOLLOWUP)
            .expect("the followup call");
        assert_eq!(followup.2["sessionId"], json!("sdk-session"));
        assert_eq!(followup.2["message"]["source"], json!({ "kind": "user" }));
    }

    #[test]
    fn overlapping_prompts_both_queue_without_blocking_each_other() {
        let followups = Arc::new(std::sync::Mutex::new(0_usize));
        let followups_sink = Arc::clone(&followups);
        let link = scripted(move |service, method, payload| {
            if service == LLM {
                return llm_ok(service, method, payload);
            }
            if service == AGENT && method == fr_wire::services::agent::METHOD_LIVE {
                return Ok(json!({ "live": true }));
            }
            if service == AGENT && method == fr_wire::services::agent::METHOD_CREATE {
                return Ok(json!({ "sessionId": payload["sessionId"] }));
            }
            if service == AGENT && method == fr_wire::services::agent::METHOD_FOLLOWUP {
                *followups_sink.lock().expect("followups lock") += 1;
                return Ok(json!({}));
            }
            Ok(json!({}))
        });
        let server = server_with(link);
        initialize(&server, &json!({})).expect("initialized");
        let params = json!({
            "sessionId": "sdk-session",
            "contentBlocks": [{ "type": "text", "text": "one" }]
        });
        let first = server.handle_request("session/prompt", &params);
        let second = server.handle_request("session/prompt", &params);
        first.expect("first prompt");
        second.expect("second prompt");
        assert_eq!(*followups.lock().expect("followups lock"), 2);
    }

    #[test]
    fn concurrent_first_prompts_share_one_creation() {
        let creates = Arc::new(std::sync::Mutex::new(0_usize));
        let creates_sink = Arc::clone(&creates);
        let link = scripted(move |service, method, payload| {
            if service == LLM {
                return llm_ok(service, method, payload);
            }
            if service == AGENT && method == fr_wire::services::agent::METHOD_LIVE {
                // Hold the liveness probe briefly so both prompts race
                // the creation window.
                std::thread::sleep(Duration::from_millis(20));
                return Ok(json!({ "live": true }));
            }
            if service == AGENT && method == fr_wire::services::agent::METHOD_CREATE {
                *creates_sink.lock().expect("creates lock") += 1;
                std::thread::sleep(Duration::from_millis(30));
                return Ok(json!({ "sessionId": payload["sessionId"] }));
            }
            Ok(json!({}))
        });
        let server = server_with(link);
        initialize(&server, &json!({})).expect("initialized");
        let params = json!({
            "sessionId": "shared",
            "contentBlocks": [{ "type": "text", "text": "x" }]
        });
        let server_a = Arc::clone(&server);
        let server_b = Arc::clone(&server);
        let params_a = params.clone();
        let params_b = params;
        let a = std::thread::spawn(move || server_a.handle_request("session/prompt", &params_a));
        let b = std::thread::spawn(move || server_b.handle_request("session/prompt", &params_b));
        a.join().expect("thread a").expect("prompt a");
        b.join().expect("thread b").expect("prompt b");
        assert_eq!(*creates.lock().expect("creates lock"), 1, "one create");
    }

    #[test]
    fn resume_refuses_an_open_or_occupied_session_and_never_replays() {
        let calls = Arc::new(std::sync::Mutex::new(Vec::new()));
        let calls_sink = Arc::clone(&calls);
        let link = scripted(move |service, method, payload| {
            if service == LLM {
                return llm_ok(service, method, payload);
            }
            calls_sink.lock().expect("calls lock").push((
                service.to_owned(),
                method,
                payload.clone(),
            ));
            Ok(json!({}))
        });
        let server = server_with(link);
        initialize(&server, &json!({})).expect("initialized");
        server
            .handle_request("session/resume", &json!({ "sessionId": "stored" }))
            .expect("first resume");
        let error = server
            .handle_request("session/resume", &json!({ "sessionId": "stored" }))
            .expect_err("already open");
        assert_eq!(error, "SDK session is already open or opening: stored");
        let error = server
            .handle_request("session/resume", &json!({ "sessionId": "" }))
            .expect_err("empty id");
        assert_eq!(
            error,
            "session/resume requires a non-empty sessionId string"
        );
        // The resume touches the agent face only: the server carries no
        // history-replay machinery, so a resumed session streams only
        // newly committed events (the dsh resume semantics).
        let recorded = calls.lock().expect("calls lock").clone();
        assert!(
            recorded.iter().all(|(service, method, _)| service == AGENT
                && *method == fr_wire::services::agent::METHOD_RESUME),
            "resume rides the agent face alone: {recorded:?}"
        );
        let resumes = recorded
            .iter()
            .filter(|(_, method, _)| *method == fr_wire::services::agent::METHOD_RESUME)
            .count();
        assert_eq!(resumes, 1, "one resume");
    }

    #[test]
    fn wait_refuses_an_unknown_session_without_creating_one() {
        let calls = Arc::new(std::sync::Mutex::new(Vec::new()));
        let calls_sink = Arc::clone(&calls);
        let link = scripted(move |service, method, payload| {
            if service == LLM {
                return llm_ok(service, method, payload);
            }
            calls_sink.lock().expect("calls lock").push((
                service.to_owned(),
                method,
                payload.clone(),
            ));
            Ok(json!({}))
        });
        let server = server_with(link);
        initialize(&server, &json!({})).expect("initialized");
        let error = server
            .handle_request("session/wait", &json!({ "sessionId": "ghost" }))
            .expect_err("unknown");
        assert_eq!(error, "unknown SDK session: ghost");
        let methods: Vec<u32> = {
            let recorded = calls.lock().expect("calls lock");
            recorded.iter().map(|(_, method, _)| *method).collect()
        };
        assert!(
            !methods.contains(&fr_wire::services::agent::METHOD_CREATE),
            "wait never creates: {methods:?}"
        );
    }

    #[test]
    fn wait_rethrows_a_live_failure_and_a_cured_terminal_clears_it() {
        let link = scripted(move |service, method, payload| {
            if service == LLM {
                return llm_ok(service, method, payload);
            }
            if service == AGENT && method == fr_wire::services::agent::METHOD_LIVE {
                return Ok(json!({ "live": true }));
            }
            if service == SUBAGENTS
                && method == fr_wire::services::subagents::METHOD_WAIT_FOR_CHILDREN
            {
                return Ok(json!({ "progressing": false }));
            }
            Ok(json!({}))
        });
        let server = server_with(link);
        initialize(&server, &json!({})).expect("initialized");
        server
            .handle_request(
                "session/prompt",
                &json!({
                    "sessionId": "s", "contentBlocks": []
                }),
            )
            .expect("the session creates");
        let record = server.record("s").expect("the record");
        record.note_failure(crate::session::Failure {
            message: "the model exploded".to_owned(),
            at_seq: 4,
        });
        let error = server
            .handle_request("session/wait", &json!({ "sessionId": "s" }))
            .expect_err("live failure");
        assert_eq!(error, "the model exploded");
        // A committed terminal at or past the failure seq cures it.
        record.cure_failure("turn/end", 5);
        server
            .handle_request("session/wait", &json!({ "sessionId": "s" }))
            .expect("the failure cured");
    }

    #[test]
    fn working_directory_lazily_creates_and_answers_the_directory() {
        let calls = Arc::new(std::sync::Mutex::new(Vec::new()));
        let calls_sink = Arc::clone(&calls);
        let link = scripted(move |service, method, payload| {
            if service == LLM {
                return llm_ok(service, method, payload);
            }
            calls_sink.lock().expect("calls lock").push((
                service.to_owned(),
                method,
                payload.clone(),
            ));
            if service == AGENT && method == fr_wire::services::agent::METHOD_LIVE {
                return Ok(json!({ "live": true }));
            }
            if service == AGENT && method == fr_wire::services::agent::METHOD_CREATE {
                return Ok(json!({ "sessionId": payload["sessionId"] }));
            }
            if service == WD && method == fr_wire::services::working_directory::METHOD_ENSURE {
                return Ok(json!({ "cwd": "/work/lazy" }));
            }
            if service == WD && method == fr_wire::services::working_directory::METHOD_SET {
                return Ok(json!({ "cwd": "/work/changed" }));
            }
            Ok(json!({}))
        });
        let server = server_with(link);
        initialize(&server, &json!({ "cwd": "/work" })).expect("initialized");
        let reply = server
            .handle_request(
                "session/working-directory/get",
                &json!({ "sessionId": "fresh" }),
            )
            .expect("wd get");
        assert_eq!(reply["cwd"], json!("/work/lazy"));
        let reply = server
            .handle_request(
                "session/working-directory/set",
                &json!({ "sessionId": "fresh", "path": "../elsewhere" }),
            )
            .expect("wd set");
        assert_eq!(reply["cwd"], json!("/work/changed"));
        let error = server
            .handle_request(
                "session/working-directory/set",
                &json!({ "sessionId": "fresh", "path": 7 }),
            )
            .expect_err("bad path");
        assert_eq!(error, "working-directory set requires a path string");
        let recorded = calls.lock().expect("calls lock").clone();
        let ensure = recorded
            .iter()
            .find(|(_, method, _)| *method == fr_wire::services::working_directory::METHOD_ENSURE)
            .expect("the ensure call");
        assert_eq!(ensure.2["agent"], json!("fresh"));
    }

    #[test]
    fn shutdown_runs_one_flight_and_drains_before_disposal() {
        let calls = Arc::new(std::sync::Mutex::new(Vec::new()));
        let calls_sink = Arc::clone(&calls);
        let link = scripted(move |service, method, payload| {
            if service == LLM {
                return llm_ok(service, method, payload);
            }
            if service == AGENT && method == fr_wire::services::agent::METHOD_LIVE {
                return Ok(json!({ "live": true }));
            }
            if service == AGENT && method == fr_wire::services::agent::METHOD_CREATE {
                return Ok(json!({ "sessionId": payload["sessionId"] }));
            }
            calls_sink.lock().expect("calls lock").push((
                service.to_owned(),
                method,
                payload.clone(),
            ));
            Ok(json!({}))
        });
        let server = server_with(link);
        initialize(&server, &json!({})).expect("initialized");
        server
            .handle_request(
                "session/prompt",
                &json!({
                    "sessionId": "s", "contentBlocks": []
                }),
            )
            .expect("the session creates");
        let server_a = Arc::clone(&server);
        let server_b = Arc::clone(&server);
        let a = std::thread::spawn(move || server_a.shutdown());
        let b = std::thread::spawn(move || server_b.shutdown());
        a.join().expect("flight a").expect("shutdown a");
        b.join().expect("flight b").expect("shutdown b");
        let recorded = calls.lock().expect("calls lock").clone();
        let drain_index = recorded
            .iter()
            .position(|(_, method, _)| {
                *method == fr_wire::services::subagents::METHOD_DRAIN_DESCENDANTS
            })
            .expect("the drain call");
        let dispose_index = recorded
            .iter()
            .position(|(_, method, _)| *method == fr_wire::services::agent::METHOD_DISPOSE)
            .expect("the dispose call");
        assert!(
            drain_index < dispose_index,
            "descendants drain before the root handles dispose: {recorded:?}"
        );
        let drain = recorded
            .iter()
            .find(|(_, method, _)| {
                *method == fr_wire::services::subagents::METHOD_DRAIN_DESCENDANTS
            })
            .expect("the drain payload");
        assert_eq!(drain.2["sessionIds"], json!(["s"]));
        let disposes = recorded
            .iter()
            .filter(|(_, method, _)| *method == fr_wire::services::agent::METHOD_DISPOSE)
            .count();
        assert_eq!(disposes, 1, "exactly one dispose per record");
        // A prompt after shutdown refuses.
        let error = server
            .handle_request(
                "session/prompt",
                &json!({
                    "sessionId": "late", "contentBlocks": []
                }),
            )
            .expect_err("shutting down");
        assert_eq!(error, "SDK server is shutting down");
    }

    #[test]
    fn shutdown_aggregates_failures_across_the_drain_and_disposal() {
        let link = scripted(move |service, method, payload| {
            if service == LLM {
                return llm_ok(service, method, payload);
            }
            if service == AGENT && method == fr_wire::services::agent::METHOD_LIVE {
                return Ok(json!({ "live": true }));
            }
            if service == SUBAGENTS
                && method == fr_wire::services::subagents::METHOD_DRAIN_DESCENDANTS
            {
                return Err("the drain exploded".to_owned());
            }
            if service == AGENT && method == fr_wire::services::agent::METHOD_DISPOSE {
                return Err("the handle refused".to_owned());
            }
            Ok(json!({}))
        });
        let server = server_with(link);
        initialize(&server, &json!({})).expect("initialized");
        server
            .handle_request(
                "session/prompt",
                &json!({
                    "sessionId": "s", "contentBlocks": []
                }),
            )
            .expect("the session creates");
        let error = server.shutdown().expect_err("aggregated");
        assert!(
            error.contains("SDK server teardown failed")
                && error.contains("the drain exploded")
                && error.contains("the handle refused"),
            "{error}"
        );
    }

    #[test]
    fn the_status_edges_forward_without_owning_turn_results() {
        // session.status carries only idle|running (the notify edge is
        // pinned in the notify module); the mirror's no-news rule reads
        // idle before any flip.
        let server = server_with(scripted(llm_ok));
        initialize(&server, &json!({})).expect("initialized");
        let record = crate::session::SessionRecord::new("s");
        let (idle, seq) = record.mirror.observe();
        assert!(idle, "the no-news state is idle");
        assert_eq!(seq, 0);
        record.mirror.apply_status("running");
        let (idle, _) = record.mirror.observe();
        assert!(!idle);
        record.mirror.apply_seq(9);
        let (_, seq) = record.mirror.observe();
        assert_eq!(seq, 9);
    }

    #[test]
    fn safe_integer_admission_matches_the_dsh_rule() {
        assert_eq!(safe_positive_integer(&json!(1)), Some(1));
        assert_eq!(safe_positive_integer(&json!(1.0)), Some(1), "1.0 spells 1");
        assert_eq!(
            safe_positive_integer(&json!(9_007_199_254_740_991_u64)),
            Some(9_007_199_254_740_991)
        );
        assert_eq!(safe_positive_integer(&json!(1.5)), None);
        assert_eq!(safe_positive_integer(&json!(0)), None);
        assert_eq!(safe_positive_integer(&json!(-2)), None);
    }
}
