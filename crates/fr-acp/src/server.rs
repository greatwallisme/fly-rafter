//! The ACP server state: one connection's sessions, the method handlers,
//! the session-scoped MCP mounts, the approval bridge, and the
//! composition-event mirror.
//!
//! Publication order follows dsh (`acp/src/index.ts`): workspace and MCP
//! declarations validate before the agent exists, the agent is created
//! or resumed next, the session is inserted, and only then are the
//! configuration options read and the persistence flush committed — a
//! failure anywhere rolls the unpublished session back.

use std::collections::{HashMap, HashSet};
use std::path::{Component, Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use fr_wire::acp::{
    self, CancelParams, CloseSessionParams, InitializeResult, ListSessionsParams,
    ListSessionsResult, NewSessionParams, NewSessionResult, RequestPermissionParams,
    ResumeSessionParams, ResumeSessionResult, RpcError, SessionInfo, SetSessionConfigParams,
    SetSessionConfigResult,
};
use fr_wire::event::SessionEvent;
use fr_wire::services::{agent, mcp, session_persistence};
use serde_json::{Value, json};
use uuid::Uuid;

use crate::engine::{Connection, RequestToken};
use crate::link::Link;
use crate::model_control::{ModelControl, Selection};
use crate::session::Session;

/// The ACP bridge implementation identity (the dsh brand string).
pub const AGENT_NAME: &str = "fly-rafter-acp";
/// The ACP bridge implementation version.
pub const AGENT_VERSION: &str = "0.0.1";

/// The deployment selection when both configured fields are present.
fn initial_selection(provider: Option<&str>, model: Option<&str>) -> Option<Selection> {
    match (provider, model) {
        (Some(provider), Some(model)) => Some(Selection {
            provider: provider.to_owned(),
            model: model.to_owned(),
            reasoning_effort: None,
        }),
        _ => None,
    }
}

/// Restores the latest logged route before falling back to the
/// deployment config (the dsh `selectionFor`).
fn selection_for(logged: Option<&Value>, fallback: Option<Selection>) -> Option<Selection> {
    let Some(logged) = logged else {
        return fallback;
    };
    let provider = logged.pointer("/config/provider").and_then(Value::as_str)?;
    let model = logged.pointer("/config/model").and_then(Value::as_str)?;
    let effort = logged
        .pointer("/config/reasoningEffort")
        .and_then(Value::as_str);
    let adapter_default = logged
        .pointer("/adapterDefaults/reasoningEffort")
        .and_then(Value::as_bool)
        == Some(true);
    Some(Selection {
        provider: provider.to_owned(),
        model: model.to_owned(),
        reasoning_effort: match effort {
            Some(effort) if !adapter_default => Some(effort.to_owned()),
            _ => None,
        },
    })
}

/// The most ids one batch liveness call carries: the request and its reply
/// stay small enough that a large store degrades a chunk, never the page.
const LIVE_SET_CHUNK: usize = 64;

/// One `session/list` continuation key.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Cursor {
    created_at: i64,
    session_id: String,
}

/// One retained session-list entry.
#[derive(Debug, Clone)]
struct ListEntry {
    session_id: String,
    cwd: String,
    created_at: i64,
}

/// Encodes one continuation key as an opaque base64url token.
fn encode_cursor(entry: &Cursor) -> String {
    let document = serde_json::to_string(&json!([entry.created_at, entry.session_id]))
        .unwrap_or_else(|_| String::new());
    let mut text = fr_wire::base64::encode_base64(document.as_bytes())
        .replace('+', "-")
        .replace('/', "_");
    while text.ends_with('=') {
        text.pop();
    }
    text
}

/// Decodes one continuation key with the dsh canonical rules.
///
/// # Errors
///
/// Returns the cursor refusal text.
fn decode_cursor(text: &str) -> Result<Cursor, String> {
    let invalid = || "session/list cursor is invalid".to_owned();
    if text.is_empty()
        || !text
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-' || byte == b'_')
    {
        return Err(invalid());
    }
    let mut padded = text.replace('-', "+").replace('_', "/");
    while !padded.len().is_multiple_of(4) {
        padded.push('=');
    }
    let bytes = fr_wire::base64::decode_base64(&padded).map_err(|_error| invalid())?;
    let document: Value = serde_json::from_slice(&bytes).map_err(|_error| invalid())?;
    let Some(array) = document.as_array() else {
        return Err(invalid());
    };
    if array.len() != 2 {
        return Err(invalid());
    }
    let created_at = array[0].as_i64().filter(|value| *value >= 0);
    let session_id = array[1]
        .as_str()
        .filter(|value| !value.is_empty())
        .map(str::to_owned);
    let (Some(created_at), Some(session_id)) = (created_at, session_id) else {
        return Err(invalid());
    };
    let cursor = Cursor {
        created_at,
        session_id,
    };
    if encode_cursor(&cursor) != text {
        return Err(invalid());
    }
    Ok(cursor)
}

/// Whether one entry follows the cursor in newest-first order.
fn after_cursor(entry: &ListEntry, cursor: &Cursor) -> bool {
    entry.created_at < cursor.created_at
        || (entry.created_at == cursor.created_at
            && entry.session_id.as_bytes() > cursor.session_id.as_bytes())
}

/// Compares existing directories by physical identity and missing paths
/// lexically (the dsh `sameDirectory`).
fn same_directory(left: Option<&str>, right: &str) -> bool {
    let Some(left) = left else {
        return false;
    };
    if let (Ok(real_left), Ok(real_right)) =
        (std::fs::canonicalize(left), std::fs::canonicalize(right))
    {
        return real_left == real_right;
    }
    lexical_absolute(left) == lexical_absolute(right)
}

/// The lexical absolute normalization (the dsh `path.resolve` twin).
fn lexical_absolute(path: &str) -> PathBuf {
    let source = Path::new(path);
    let mut out = if source.is_absolute() {
        PathBuf::from("/")
    } else {
        PathBuf::new()
    };
    let mut stack: Vec<Component<'_>> = Vec::new();
    for component in source.components() {
        match component {
            Component::Prefix(_) | Component::RootDir | Component::CurDir => {}
            Component::ParentDir => {
                stack.pop();
            }
            Component::Normal(part) => stack.push(Component::Normal(part)),
        }
    }
    for component in stack {
        out.push(component.as_os_str());
    }
    out
}

/// The server's mutable registry.
#[derive(Debug, Default)]
struct ServerState {
    sessions: HashMap<String, Arc<Session>>,
    activating: HashSet<String>,
    closed: bool,
    shutdown: bool,
}

/// One connection's ACP server state.
#[derive(Debug)]
pub struct Server {
    link: Arc<dyn Link>,
    conn: Arc<Connection>,
    provider: Option<String>,
    model: Option<String>,
    page_size: u64,
    image_enabled: AtomicBool,
    state: Mutex<ServerState>,
}

impl Server {
    /// Builds one server over a link, connection, and row configuration.
    #[must_use]
    pub fn new(
        link: Arc<dyn Link>,
        conn: Arc<Connection>,
        config: &crate::config::Config,
    ) -> Arc<Self> {
        Arc::new(Self {
            link,
            conn,
            provider: config.provider.clone(),
            model: config.model.clone(),
            page_size: config.session_list_page_size,
            image_enabled: AtomicBool::new(false),
            state: Mutex::new(ServerState::default()),
        })
    }

    /// Whether the bridge has been disposed (the dsh `assertOpen`).
    fn assert_open(&self) -> Result<(), RpcError> {
        if crate::sync::lock(&self.state).closed {
            return Err(RpcError::internal_error("the ACP bridge has been disposed"));
        }
        Ok(())
    }

    /// The live session by id.
    #[must_use]
    pub fn session(&self, id: &str) -> Option<Arc<Session>> {
        crate::sync::lock(&self.state).sessions.get(id).cloned()
    }

    /// Inserts one published session; a disposed bridge refuses.
    fn insert_session(&self, session: &Arc<Session>) -> bool {
        let mut state = crate::sync::lock(&self.state);
        if state.closed {
            return false;
        }
        state
            .sessions
            .insert(session.id().to_owned(), Arc::clone(session));
        true
    }

    /// Removes one session record.
    fn remove_session(&self, id: &str) -> Option<Arc<Session>> {
        crate::sync::lock(&self.state).sessions.remove(id)
    }

    /// Requires the named live session.
    fn require_session(&self, id: &str) -> Result<Arc<Session>, RpcError> {
        self.session(id)
            .ok_or_else(|| RpcError::invalid_params(&format!("unknown session: {id}")))
    }

    /// Disposes every session (the connection-close quiesce).
    pub fn shutdown(&self) {
        let sessions = {
            let mut state = crate::sync::lock(&self.state);
            if state.shutdown {
                return;
            }
            state.shutdown = true;
            state.closed = true;
            std::mem::take(&mut state.sessions)
        };
        for session in sessions.into_values() {
            let _ = session.close("ACP bridge disposed");
        }
    }

    /// Handles one client request.
    ///
    /// # Errors
    ///
    /// Returns the JSON-RPC error the connection answers with (invalid
    /// params for caller-correctable input, internal for bridge
    /// failures, method not found for unknown methods).
    pub fn handle_request(
        &self,
        frame: &fr_wire::acp::RequestFrame,
        token: &RequestToken,
    ) -> Result<Value, RpcError> {
        match frame.method.as_str() {
            acp::methods::AGENT_INITIALIZE => self.initialize(),
            acp::methods::AGENT_AUTHENTICATE => Ok(json!({})),
            acp::methods::AGENT_SESSION_NEW => self.new_session(&frame.params),
            acp::methods::AGENT_SESSION_LIST => self.list_sessions(&frame.params),
            acp::methods::AGENT_SESSION_RESUME => self.resume_session(&frame.params),
            acp::methods::AGENT_SESSION_CLOSE => self.close_session(&frame.params),
            acp::methods::AGENT_SESSION_SET_CONFIG_OPTION => self.set_config_option(&frame.params),
            acp::methods::AGENT_SESSION_PROMPT => self.prompt(&frame.params, token),
            other => Err(RpcError::method_not_found(other)),
        }
    }

    /// Handles one client notification (`session/cancel`).
    pub fn handle_notification(&self, frame: &fr_wire::acp::NotificationFrame) {
        if frame.method != acp::methods::AGENT_SESSION_CANCEL {
            return;
        }
        let Ok(params) = serde_json::from_value::<CancelParams>(frame.params.clone()) else {
            return;
        };
        if let Some(session) = self.session(&params.session_id) {
            session.cancel();
        }
    }

    /// Serves the `initialize` request: the capability face and the
    /// conditional image advertisement.
    fn initialize(&self) -> Result<Value, RpcError> {
        let image = crate::content::supports_image_prompts(
            self.link.as_ref(),
            self.provider.as_deref(),
            self.model.as_deref(),
        );
        self.image_enabled.store(image, Ordering::Release);
        let result = InitializeResult {
            protocol_version: acp::PROTOCOL_VERSION,
            agent_info: Some(acp::Implementation {
                name: AGENT_NAME.to_owned(),
                title: None,
                version: Some(AGENT_VERSION.to_owned()),
            }),
            agent_capabilities: acp::AgentCapabilities {
                mcp_capabilities: acp::McpCapabilities { http: true },
                prompt_capabilities: acp::PromptCapabilities {
                    image,
                    audio: false,
                    embedded_context: false,
                },
                session_capabilities: acp::SessionCapabilities {
                    list: Some(json!({})),
                    resume: Some(json!({})),
                    close: Some(json!({})),
                },
            },
            auth_methods: Vec::new(),
        };
        serde_json::to_value(&result).map_err(|error| {
            RpcError::internal_error(&format!("initialize encode failed: {error}"))
        })
    }

    /// Validates the workspace parameters shared by new and resume.
    fn validate_workspace(cwd: &str, additional: Option<&Vec<String>>) -> Result<(), RpcError> {
        if !Path::new(cwd).is_absolute() {
            return Err(RpcError::invalid_params(&format!(
                "cwd must be an absolute path: {cwd}"
            )));
        }
        if additional.is_some_and(|dirs| !dirs.is_empty()) {
            return Err(RpcError::invalid_params(
                "additionalDirectories is not supported",
            ));
        }
        Ok(())
    }

    /// `session/new`: validate, create, publish, read options, flush,
    /// mount.
    fn new_session(&self, params: &Value) -> Result<Value, RpcError> {
        self.assert_open()?;
        let params: NewSessionParams = serde_json::from_value(params.clone()).map_err(|error| {
            RpcError::invalid_params(&format!("session/new params are invalid: {error}"))
        })?;
        Self::validate_workspace(&params.cwd, params.additional_directories.as_ref())?;
        let servers = crate::mcp::resolve_servers(&params.mcp_servers, &params.cwd)
            .map_err(|error| RpcError::invalid_params(&error))?;
        let session_id = Uuid::new_v4().to_string();
        let mut create = json!({
            "sessionId": session_id,
            "cwd": params.cwd,
            "meta": { "cwd": params.cwd },
        });
        if let Some(provider) = &self.provider {
            create["provider"] = Value::String(provider.clone());
        }
        if let Some(model) = &self.model {
            create["model"] = Value::String(model.clone());
        }
        self.link
            .require(agent::SERVICE_NAME, agent::METHOD_CREATE, &create)
            .map_err(|error| RpcError::internal_error(&format!("session/new failed: {error}")))?;
        if self.assert_open().is_err() {
            self.rollback(&session_id);
            return Err(RpcError::internal_error(
                "connection closed during session/new",
            ));
        }
        let model = Arc::new(ModelControl::new(
            Arc::clone(&self.link),
            initial_selection(self.provider.as_deref(), self.model.as_deref()),
        ));
        let session = Session::new(
            session_id.clone(),
            Arc::clone(&self.link),
            Arc::clone(&self.conn),
            model,
        );
        if !self.insert_session(&session) {
            let _ = session.close("connection closed during session/new");
            return Err(RpcError::internal_error(
                "connection closed during session/new",
            ));
        }
        let options = match session.config_options() {
            Ok(options) => options,
            Err(error) => {
                self.remove_session(&session_id);
                let _ = session.close("session/new activation failed");
                return Err(error.into());
            }
        };
        if let Err(error) = self.link.require(
            session_persistence::SERVICE_NAME,
            session_persistence::METHOD_SESSION_FLUSH,
            &json!({ "id": session_id }),
        ) {
            self.remove_session(&session_id);
            let _ = session.close("session/new flush failed");
            return Err(RpcError::internal_error(&format!(
                "session/new flush failed: {error}"
            )));
        }
        if !servers.is_empty()
            && let Err(error) = self.link.require(
                mcp::SERVICE_NAME,
                mcp::METHOD_MOUNT,
                &json!({ "sessionId": session_id, "servers": servers }),
            )
        {
            self.remove_session(&session_id);
            let _ = session.close("session/new MCP mount failed");
            return Err(RpcError::internal_error(&format!(
                "session/new MCP mount failed: {error}"
            )));
        }
        let result = NewSessionResult {
            session_id,
            config_options: Some(options),
        };
        serde_json::to_value(&result).map_err(|error| {
            RpcError::internal_error(&format!("session/new encode failed: {error}"))
        })
    }

    /// Disposes one unpublished agent (the rollback path).
    fn rollback(&self, session_id: &str) {
        let _ = self.link.require(
            agent::SERVICE_NAME,
            agent::METHOD_DISPOSE,
            &json!({ "sessionId": session_id }),
        );
    }

    /// `session/list`: newest-first persistent recoverable root sessions.
    fn list_sessions(&self, params: &Value) -> Result<Value, RpcError> {
        self.assert_open()?;
        let params: ListSessionsParams =
            serde_json::from_value(params.clone()).map_err(|error| {
                RpcError::invalid_params(&format!("session/list params are invalid: {error}"))
            })?;
        if let Some(cwd) = &params.cwd
            && !Path::new(cwd).is_absolute()
        {
            return Err(RpcError::invalid_params(&format!(
                "cwd must be an absolute path: {cwd}"
            )));
        }
        let cursor = match &params.cursor {
            Some(cursor) => {
                Some(decode_cursor(cursor).map_err(|error| RpcError::invalid_params(&error))?)
            }
            None => None,
        };
        let headers = self.persisted_headers()?;
        // The local filters run first, so the batch liveness read below only
        // carries the plausible rows: the per-header probe it replaced cost
        // one cross-plugin round trip per stored row, and probing every
        // stored id would also grow the request without bound.
        let candidates: Vec<ListEntry> = headers
            .iter()
            .filter_map(|header| self.list_entry_of(header, params.cwd.as_deref()))
            .collect();
        let live = self.agent_live_set(
            &candidates
                .iter()
                .map(|entry| entry.session_id.clone())
                .collect::<Vec<_>>(),
        );
        let mut entries: Vec<ListEntry> = candidates
            .into_iter()
            .filter(|entry| !live.get(&entry.session_id).copied().unwrap_or(false))
            .collect();
        entries.sort_by(|left, right| {
            right
                .created_at
                .cmp(&left.created_at)
                .then_with(|| left.session_id.as_bytes().cmp(right.session_id.as_bytes()))
        });
        let remaining: Vec<ListEntry> = match &cursor {
            Some(cursor) => entries
                .into_iter()
                .filter(|entry| after_cursor(entry, cursor))
                .collect(),
            None => entries,
        };
        let page_len = usize::try_from(self.page_size).unwrap_or(usize::MAX);
        let page: Vec<&ListEntry> = remaining.iter().take(page_len).collect();
        let next = remaining
            .len()
            .checked_sub(page.len())
            .filter(|remaining| *remaining > 0)
            .and_then(|_| page.last().copied());
        let sessions: Vec<SessionInfo> = page
            .iter()
            .map(|entry| SessionInfo {
                session_id: entry.session_id.clone(),
                cwd: entry.cwd.clone(),
            })
            .collect();
        let result = ListSessionsResult {
            sessions,
            next_cursor: next.map(|entry| {
                encode_cursor(&Cursor {
                    created_at: entry.created_at,
                    session_id: entry.session_id.clone(),
                })
            }),
        };
        serde_json::to_value(&result).map_err(|error| {
            RpcError::internal_error(&format!("session/list encode failed: {error}"))
        })
    }

    /// The persisted session headers (`PERSISTED_LIST`).
    fn persisted_headers(&self) -> Result<Vec<Value>, RpcError> {
        let reply = self
            .link
            .require(
                session_persistence::SERVICE_NAME,
                session_persistence::METHOD_PERSISTED_LIST,
                &json!({}),
            )
            .map_err(|error| {
                RpcError::internal_error(&format!("session persistence listing failed: {error}"))
            })?;
        let Some(sessions) = reply.get("sessions").and_then(Value::as_array) else {
            return Ok(Vec::new());
        };
        Ok(sessions
            .iter()
            .filter_map(|row| row.get("header").cloned())
            .collect())
    }

    /// The listing entry one stored header contributes, or `None` when the
    /// header is not a recoverable root session of this process (owned
    /// here, activating, a subagent or child, missing an absolute cwd,
    /// outside the `cwd` filter, or missing its creation instant).
    ///
    /// Liveness is not decided here: the caller batches that read over the
    /// returned candidates.
    fn list_entry_of(&self, header: &Value, filter: Option<&str>) -> Option<ListEntry> {
        let session_id = header.get("id").and_then(Value::as_str)?;
        if self.session(session_id).is_some()
            || crate::sync::lock(&self.state)
                .activating
                .contains(session_id)
            || header.get("origin").and_then(Value::as_str) == Some("subagent")
            || header
                .get("parentSession")
                .and_then(Value::as_str)
                .is_some_and(|parent| !parent.is_empty())
        {
            return None;
        }
        let cwd = header.get("cwd").and_then(Value::as_str)?;
        if !Path::new(cwd).is_absolute() {
            return None;
        }
        if let Some(filter) = filter
            && !same_directory(Some(cwd), filter)
        {
            return None;
        }
        let created_at = header.get("createdAt").and_then(Value::as_i64)?;
        Some(ListEntry {
            session_id: session_id.to_owned(),
            cwd: cwd.to_owned(),
            created_at,
        })
    }

    /// Whether one session is live in this process (`agent LIVE`).
    fn agent_live(&self, session_id: &str) -> bool {
        self.link
            .require(
                agent::SERVICE_NAME,
                agent::METHOD_LIVE,
                &json!({ "sessionId": session_id }),
            )
            .ok()
            .and_then(|reply| reply.get("live").and_then(Value::as_bool))
            .unwrap_or(false)
    }

    /// The batch liveness read (`agent LIVE_SET`): one round trip for a
    /// bounded chunk of candidate ids.
    ///
    /// Chunking keeps one request under [`LIVE_SET_CHUNK`] ids, so the
    /// request and its reply stay bounded by the page rather than by the
    /// store. A failed chunk falls back to the per-id probe for its ids only
    /// — one bad chunk can never turn the whole listing fail-open. An id the
    /// reply omits reads as not live (the single-probe shape).
    fn agent_live_set(&self, session_ids: &[String]) -> std::collections::HashMap<String, bool> {
        let mut live = std::collections::HashMap::with_capacity(session_ids.len());
        for chunk in session_ids.chunks(LIVE_SET_CHUNK) {
            match self.link.require(
                agent::SERVICE_NAME,
                agent::METHOD_LIVE_SET,
                &json!({ "sessionIds": chunk }),
            ) {
                Ok(reply) => {
                    if let Some(map) = reply.get("live").and_then(Value::as_object) {
                        for (id, flag) in map {
                            if let Some(flag) = flag.as_bool() {
                                live.insert(id.clone(), flag);
                            }
                        }
                    }
                }
                Err(_error) => {
                    for id in chunk {
                        live.insert(id.clone(), self.agent_live(id));
                    }
                }
            }
        }
        live
    }

    /// `session/resume`: restore one inactive persistent root session.
    fn resume_session(&self, params: &Value) -> Result<Value, RpcError> {
        self.assert_open()?;
        let params: ResumeSessionParams =
            serde_json::from_value(params.clone()).map_err(|error| {
                RpcError::invalid_params(&format!("session/resume params are invalid: {error}"))
            })?;
        Self::validate_workspace(&params.cwd, params.additional_directories.as_ref())?;
        let session_id = params.session_id.clone();
        if self.session(&session_id).is_some()
            || crate::sync::lock(&self.state)
                .activating
                .contains(&session_id)
            || self.agent_live(&session_id)
        {
            return Err(RpcError::invalid_params(&format!(
                "session is already active: {session_id}"
            )));
        }
        {
            let mut state = crate::sync::lock(&self.state);
            state.activating.insert(session_id.clone());
        }
        let outcome = self.resume_body(&params);
        crate::sync::lock(&self.state)
            .activating
            .remove(&session_id);
        outcome
    }

    /// The resume body behind the activating guard.
    fn resume_body(&self, params: &ResumeSessionParams) -> Result<Value, RpcError> {
        let session_id = &params.session_id;
        let headers = self.persisted_headers()?;
        let header = headers
            .iter()
            .find(|header| header.get("id").and_then(Value::as_str) == Some(session_id.as_str()));
        let Some(header) = header else {
            return Err(RpcError::invalid_params(&format!(
                "session is not resumable: {session_id}"
            )));
        };
        if header.get("origin").and_then(Value::as_str) == Some("subagent")
            || header
                .get("parentSession")
                .and_then(Value::as_str)
                .is_some_and(|parent| !parent.is_empty())
        {
            return Err(RpcError::invalid_params(&format!(
                "session is not resumable: {session_id}"
            )));
        }
        let persisted_cwd = header.get("cwd").and_then(Value::as_str);
        if !same_directory(persisted_cwd, &params.cwd) {
            return Err(RpcError::invalid_params(&format!(
                "session cwd does not match: {}",
                params.cwd
            )));
        }
        let servers = crate::mcp::resolve_servers(&params.mcp_servers, &params.cwd)
            .map_err(|error| RpcError::invalid_params(&error))?;
        let logged = self.persisted_request_header(session_id)?;
        let selection = selection_for(
            logged.as_ref(),
            initial_selection(self.provider.as_deref(), self.model.as_deref()),
        );
        let mut resume = json!({ "sessionId": session_id });
        if let Some(selection) = &selection {
            resume["provider"] = Value::String(selection.provider.clone());
            resume["model"] = Value::String(selection.model.clone());
            if let Some(effort) = &selection.reasoning_effort {
                resume["reasoningEffort"] = Value::String(effort.clone());
            }
        }
        self.link
            .require(agent::SERVICE_NAME, agent::METHOD_RESUME, &resume)
            .map_err(|error| {
                RpcError::internal_error(&format!("session/resume failed: {error}"))
            })?;
        if self.assert_open().is_err() {
            self.rollback(session_id);
            return Err(RpcError::internal_error(
                "connection closed during session/resume",
            ));
        }
        let model = Arc::new(ModelControl::new(Arc::clone(&self.link), selection));
        let session = Session::new(
            session_id.clone(),
            Arc::clone(&self.link),
            Arc::clone(&self.conn),
            model,
        );
        if !self.insert_session(&session) {
            let _ = session.close("connection closed during session/resume");
            return Err(RpcError::internal_error(
                "connection closed during session/resume",
            ));
        }
        if !servers.is_empty()
            && let Err(error) = self.link.require(
                mcp::SERVICE_NAME,
                mcp::METHOD_MOUNT,
                &json!({ "sessionId": session_id, "servers": servers }),
            )
        {
            self.remove_session(session_id);
            let _ = session.close("session/resume MCP mount failed");
            return Err(RpcError::internal_error(&format!(
                "session/resume MCP mount failed: {error}"
            )));
        }
        let options = match session.config_options() {
            Ok(options) => options,
            Err(error) => {
                self.remove_session(session_id);
                let _ = session.close("session/resume option discovery failed");
                return Err(error.into());
            }
        };
        let result = ResumeSessionResult {
            config_options: Some(options),
        };
        serde_json::to_value(&result).map_err(|error| {
            RpcError::internal_error(&format!("session/resume encode failed: {error}"))
        })
    }

    /// The stored log's latest route header (`PERSISTED_REQUEST_HEADER`).
    fn persisted_request_header(&self, session_id: &str) -> Result<Option<Value>, RpcError> {
        let reply = self
            .link
            .require(
                session_persistence::SERVICE_NAME,
                session_persistence::METHOD_PERSISTED_REQUEST_HEADER,
                &json!({ "id": session_id }),
            )
            .map_err(|error| {
                RpcError::internal_error(&format!("persisted request-header read failed: {error}"))
            })?;
        Ok(reply
            .get("header")
            .cloned()
            .filter(|value| !value.is_null()))
    }

    /// `session/close`: cancel, drain, dispose descendants, flush, and
    /// dispose the session scope.
    fn close_session(&self, params: &Value) -> Result<Value, RpcError> {
        self.assert_open()?;
        let params: CloseSessionParams =
            serde_json::from_value(params.clone()).map_err(|error| {
                RpcError::invalid_params(&format!("session/close params are invalid: {error}"))
            })?;
        let session = self.require_session(&params.session_id)?;
        let result = session.close("ACP session closed");
        self.remove_session(&params.session_id);
        if let Err(error) = result {
            return Err(RpcError::internal_error(&format!(
                "session close failed: {error}"
            )));
        }
        Ok(json!({}))
    }

    /// `session/set_config_option`: mutate the selection and answer the
    /// complete resulting state.
    fn set_config_option(&self, params: &Value) -> Result<Value, RpcError> {
        self.assert_open()?;
        let params: SetSessionConfigParams =
            serde_json::from_value(params.clone()).map_err(|error| {
                RpcError::invalid_params(&format!(
                    "session/set_config_option params are invalid: {error}"
                ))
            })?;
        let session = self.require_session(&params.session_id)?;
        let options = session.set_config(&params.config_id, &params.value)?;
        let result = SetSessionConfigResult {
            config_options: options,
        };
        serde_json::to_value(&result).map_err(|error| {
            RpcError::internal_error(&format!("session/set_config_option encode failed: {error}"))
        })
    }

    /// `session/prompt`: admit one prompt and wait for its settlement.
    fn prompt(&self, params: &Value, token: &RequestToken) -> Result<Value, RpcError> {
        self.assert_open()?;
        let params: acp::PromptParams =
            serde_json::from_value(params.clone()).map_err(|error| {
                RpcError::invalid_params(&format!("session/prompt params are invalid: {error}"))
            })?;
        let session = self.require_session(&params.session_id)?;
        let image_enabled = self.image_enabled.load(Ordering::Acquire);
        let reason = session.prompt(&params.prompt, image_enabled, token)?;
        let result = acp::PromptResult {
            stop_reason: reason,
        };
        serde_json::to_value(&result).map_err(|error| {
            RpcError::internal_error(&format!("session/prompt encode failed: {error}"))
        })
    }

    /// Answers one approval ask over `session/request_permission` (the
    /// approval answerer endpoint).
    ///
    /// # Errors
    ///
    /// Returns the transport failure text (the approval chain contains it
    /// as `unavailable`).
    pub fn approval_ask(&self, request: &Value) -> Result<Value, String> {
        let agent_id = request
            .get("agent")
            .and_then(Value::as_str)
            .unwrap_or_default();
        let Some(call_id) = request.get("call_id").and_then(Value::as_str) else {
            return Ok(json!({ "answer": "delegate" }));
        };
        let Some(session) = self.session(agent_id) else {
            return Ok(json!({ "answer": "delegate" }));
        };
        session.drain_updates();
        let params = RequestPermissionParams {
            session_id: agent_id.to_owned(),
            tool_call: acp::PermissionToolCall {
                tool_call_id: call_id.to_owned(),
            },
            options: vec![
                acp::PermissionOption {
                    option_id: "allow-once".to_owned(),
                    name: "Allow once".to_owned(),
                    kind: "allow_once".to_owned(),
                },
                acp::PermissionOption {
                    option_id: "reject-once".to_owned(),
                    name: "Reject".to_owned(),
                    kind: "reject_once".to_owned(),
                },
            ],
        };
        let payload = serde_json::to_value(&params)
            .map_err(|error| format!("request-permission encode failed: {error}"))?;
        let reply = self
            .conn
            .request(acp::methods::CLIENT_SESSION_REQUEST_PERMISSION, &payload)
            .map_err(|error| format!("request-permission failed: {}", error.message))?;
        let outcome: acp::PermissionOutcome = serde_json::from_value(reply)
            .map_err(|error| format!("request-permission reply is invalid: {error}"))?;
        let answer = match outcome {
            acp::PermissionOutcome::Cancelled => "cancelled",
            acp::PermissionOutcome::Selected { option_id } if option_id == "allow-once" => {
                "allowed-once"
            }
            acp::PermissionOutcome::Selected { .. } => "rejected",
        };
        Ok(json!({ "answer": answer }))
    }

    /// Mirrors one listened composition event into the session state.
    pub fn on_event(&self, listen_id: u32, payload: &[u8]) {
        let Ok(value) = serde_json::from_slice::<Value>(payload) else {
            return;
        };
        let Some(session_id) = value.get("sessionId").and_then(Value::as_str) else {
            return;
        };
        let session = self.session(session_id);
        match listen_id {
            crate::wire::LISTEN_ID_STATUS => {
                if let (Some(session), Some(status)) =
                    (session, value.get("status").and_then(Value::as_str))
                {
                    session.watch().apply_status(status);
                }
            }
            crate::wire::LISTEN_ID_ERROR => {
                if let Some(session) = session {
                    let message = value
                        .pointer("/error/message")
                        .and_then(Value::as_str)
                        .unwrap_or("agent boundary failure");
                    session.watch().note_error(message);
                }
            }
            crate::wire::LISTEN_ID_SESSION_EVENT => {
                if let Some(session) = session
                    && let Some(event) = value.get("event")
                    && let Ok(event) = serde_json::from_value::<SessionEvent>(event.clone())
                {
                    session.on_session_event(event);
                }
            }
            _ => {}
        }
        // Any composition event may settle a descendant; wake every
        // settlement waiter so the child-progress probe re-runs.
        let sessions: Vec<Arc<Session>> = crate::sync::lock(&self.state)
            .sessions
            .values()
            .cloned()
            .collect();
        for session in sessions {
            session.watch().touch();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{
        Cursor, after_cursor, decode_cursor, encode_cursor, same_directory, selection_for,
    };
    use crate::model_control::Selection;
    use serde_json::json;

    #[test]
    fn cursors_round_trip_canonically_and_refuse_tampering() {
        let cursor = Cursor {
            created_at: 1_700_000_000_000,
            session_id: "session-1".to_owned(),
        };
        let encoded = encode_cursor(&cursor);
        assert!(!encoded.contains('='), "base64url is unpadded");
        assert_eq!(decode_cursor(&encoded).expect("decode"), cursor);
        let mut tampered = encoded;
        tampered.push('A');
        decode_cursor(&tampered).expect_err("tampered cursor");
        decode_cursor("bad+char").expect_err("bad alphabet");
        decode_cursor("").expect_err("empty cursor");
    }

    #[test]
    fn cursor_order_is_newest_first_with_byte_tiebreak() {
        let cursor = Cursor {
            created_at: 10,
            session_id: "b".to_owned(),
        };
        let older = super::ListEntry {
            session_id: "z".to_owned(),
            cwd: "/w".to_owned(),
            created_at: 9,
        };
        let newer = super::ListEntry {
            session_id: "a".to_owned(),
            cwd: "/w".to_owned(),
            created_at: 11,
        };
        let same_time_after = super::ListEntry {
            session_id: "c".to_owned(),
            cwd: "/w".to_owned(),
            created_at: 10,
        };
        let same_time_before = super::ListEntry {
            session_id: "a".to_owned(),
            cwd: "/w".to_owned(),
            created_at: 10,
        };
        assert!(after_cursor(&older, &cursor));
        assert!(!after_cursor(&newer, &cursor));
        assert!(after_cursor(&same_time_after, &cursor));
        assert!(!after_cursor(&same_time_before, &cursor));
    }

    #[test]
    fn directories_compare_physically_then_lexically() {
        let temp = std::env::temp_dir();
        let path = temp.to_string_lossy().into_owned();
        assert!(same_directory(Some(&path), &path));
        assert!(!same_directory(None, &path));
        assert!(same_directory(Some("/work/a/../a"), "/work/a"));
        assert!(!same_directory(Some("/work/a"), "/work/b"));
    }

    #[test]
    fn selection_prefers_the_logged_route_but_drops_materialized_defaults() {
        let fallback = Some(Selection {
            provider: "p".to_owned(),
            model: "m".to_owned(),
            reasoning_effort: None,
        });
        assert_eq!(selection_for(None, fallback.clone()), fallback);
        let logged = json!({
            "config": { "provider": "x", "model": "y", "reasoningEffort": "high" },
            "adapterDefaults": { "reasoningEffort": true }
        });
        assert_eq!(
            selection_for(Some(&logged), fallback.clone())
                .and_then(|selection| selection.reasoning_effort),
            None,
            "a materialized adapter default is not a caller selection"
        );
        let explicit = json!({
            "config": { "provider": "x", "model": "y", "reasoningEffort": "high" }
        });
        assert_eq!(
            selection_for(Some(&explicit), fallback)
                .and_then(|selection| selection.reasoning_effort),
            Some("high".to_owned())
        );
    }

    use std::sync::Arc;
    use std::time::{Duration, Instant};

    use crate::config::Config;
    use crate::engine::{Connection, LineWriter, RecordingWriter};
    use crate::link::ScriptedLink;
    use fr_wire::acp::Id;
    use fr_wire::services::{agent, llm, mcp, session_persistence, subagents};
    use serde_json::Value;

    /// One scripted host for the server handlers: creation, flush,
    /// listing, resume, mounts, and the live probe.
    fn host_link(rows: serde_json::Value, logged: serde_json::Value) -> Arc<ScriptedLink> {
        ScriptedLink::new(move |service, method, payload| match (service, method) {
            (
                agent::SERVICE_NAME,
                agent::METHOD_CREATE
                | agent::METHOD_RESUME
                | agent::METHOD_DISPOSE
                | agent::METHOD_CANCEL
                | agent::METHOD_SET_OPTIONS,
            )
            | (mcp::SERVICE_NAME, mcp::METHOD_MOUNT | mcp::METHOD_UNMOUNT)
            | (subagents::SERVICE_NAME, subagents::METHOD_DRAIN_DESCENDANTS) => Ok(json!({})),
            (agent::SERVICE_NAME, agent::METHOD_LIVE) => Ok(json!({ "live": false })),
            (agent::SERVICE_NAME, agent::METHOD_LIVE_SET) => {
                // Every asked id is dead: the batch arm answers the same
                // shape the single probe's "not live" does.
                let live = payload
                    .get("sessionIds")
                    .and_then(Value::as_array)
                    .map(|ids| {
                        ids.iter()
                            .filter_map(Value::as_str)
                            .map(|id| (id.to_owned(), Value::Bool(false)))
                            .collect::<serde_json::Map<String, Value>>()
                    })
                    .unwrap_or_default();
                Ok(json!({ "live": live }))
            }
            (session_persistence::SERVICE_NAME, session_persistence::METHOD_SESSION_FLUSH) => {
                Ok(json!({ "participated": true }))
            }
            (session_persistence::SERVICE_NAME, session_persistence::METHOD_SESSION_READ) => {
                Ok(json!({ "events": [] }))
            }
            (session_persistence::SERVICE_NAME, session_persistence::METHOD_PERSISTED_LIST) => {
                Ok(json!({ "sessions": rows }))
            }
            (
                session_persistence::SERVICE_NAME,
                session_persistence::METHOD_PERSISTED_REQUEST_HEADER,
            ) => Ok(json!({ "header": logged })),
            (subagents::SERVICE_NAME, subagents::METHOD_WAIT_FOR_CHILDREN) => {
                Ok(json!({ "progressing": false }))
            }
            (llm::SERVICE_NAME, llm::METHOD_LIST_PROVIDERS) => Ok(json!({
                "providers": [{ "id": "alpha", "name": "Alpha" }]
            })),
            (llm::SERVICE_NAME, llm::METHOD_LIST_MODELS) => Ok(json!({
                "models": [{ "id": "a-1", "name": "A One" }]
            })),
            (llm::SERVICE_NAME, llm::METHOD_RESOLVE_MODEL_INFO) => Ok(json!({
                "provider": payload["provider"],
                "id": payload["model"],
                "name": "A One",
                "inputModalities": ["text"],
                "reasoning": { "efforts": [{ "id": "low", "name": "Low" }] }
            })),
            _ => Err(format!("unscripted {service}/{method}")),
        })
    }

    /// One server over a scripted host and a recording writer.
    fn server_at(
        link: Arc<ScriptedLink>,
        config: &Config,
    ) -> (Arc<super::Server>, Arc<RecordingWriter>) {
        let writer = RecordingWriter::new();
        let line_writer: Arc<dyn LineWriter> = Arc::clone(&writer) as Arc<dyn LineWriter>;
        let connection = Arc::new(Connection::new(line_writer));
        let service: Arc<dyn crate::link::Link> = link;
        (super::Server::new(service, connection, config), writer)
    }

    /// The default server (no deployment route, declared page size).
    fn server_with(link: Arc<ScriptedLink>) -> (Arc<super::Server>, Arc<RecordingWriter>) {
        server_at(link, &Config::default())
    }

    #[test]
    fn new_session_publishes_with_the_complete_config_options() {
        let (server, _writer) = server_with(host_link(json!([]), json!(null)));
        let result = server
            .new_session(&json!({ "cwd": "/", "mcpServers": [] }))
            .expect("the session publishes");
        let session_id = result["sessionId"].as_str().expect("the session id");
        assert_eq!(result["configOptions"], json!([]));
        assert!(
            server.session(session_id).is_some(),
            "the created session is retained"
        );
        assert_eq!(server.state.lock().expect("state lock").sessions.len(), 1);
        server.shutdown();
    }

    #[test]
    fn new_session_refuses_before_publishing_invalid_declarations() {
        let link = host_link(json!([]), json!(null));
        let (server, _writer) = server_with(Arc::clone(&link));
        let error = server
            .new_session(&json!({ "cwd": "relative", "mcpServers": [] }))
            .expect_err("a relative cwd refuses");
        assert!(error.message.contains("cwd must be an absolute path"));
        let error = server
            .new_session(&json!({
                "cwd": "/",
                "mcpServers": [
                    { "name": "dup", "command": "/bin/true" },
                    { "name": "dup", "command": "/bin/true" }
                ]
            }))
            .expect_err("duplicate MCP names refuse");
        assert!(error.message.contains("duplicate"), "{error:?}");
        assert!(
            !link.calls().iter().any(|(service, method, _)| {
                service == agent::SERVICE_NAME && *method == agent::METHOD_CREATE
            }),
            "no agent was created before validation"
        );
        assert!(
            server.state.lock().expect("state lock").sessions.is_empty(),
            "no session was published"
        );
        server.shutdown();
    }

    #[test]
    fn list_sessions_filters_and_pages_newest_first() {
        let rows = json!([
            { "header": { "id": "s-new", "cwd": "/w", "createdAt": 30 } },
            { "header": { "id": "s-old", "cwd": "/w", "createdAt": 10 } },
            { "header": { "id": "s-mid", "cwd": "/w", "createdAt": 20 } },
            { "header": { "id": "s-sub", "cwd": "/w", "createdAt": 40, "origin": "subagent" } },
            { "header": { "id": "s-child", "cwd": "/w", "createdAt": 41, "parentSession": "p" } },
            { "header": { "id": "s-relative", "cwd": "rel", "createdAt": 42 } },
            { "header": { "id": "s-no-cwd", "createdAt": 43 } }
        ]);
        let (server, _writer) = server_at(
            host_link(rows, json!(null)),
            &Config {
                session_list_page_size: 2,
                ..Config::default()
            },
        );
        let first = server.list_sessions(&json!({})).expect("page one");
        assert_eq!(
            first["sessions"],
            json!([
                { "sessionId": "s-new", "cwd": "/w" },
                { "sessionId": "s-mid", "cwd": "/w" }
            ]),
            "filtered, newest first, page-sized"
        );
        let cursor = first["nextCursor"].as_str().expect("the next cursor");
        let second = server
            .list_sessions(&json!({ "cursor": cursor }))
            .expect("page two");
        assert_eq!(
            second["sessions"],
            json!([{ "sessionId": "s-old", "cwd": "/w" }])
        );
        assert!(
            second["nextCursor"].is_null(),
            "the last page carries no cursor"
        );
        server.shutdown();
        // Same-instant entries break the tie by session-id byte order.
        let ties = json!([
            { "header": { "id": "b", "cwd": "/w", "createdAt": 5 } },
            { "header": { "id": "a", "cwd": "/w", "createdAt": 5 } },
            { "header": { "id": "c", "cwd": "/w", "createdAt": 6 } }
        ]);
        let (tie_server, _tie_writer) = server_with(host_link(ties, json!(null)));
        let ordered = tie_server.list_sessions(&json!({})).expect("the tie order");
        assert_eq!(
            ordered["sessions"],
            json!([
                { "sessionId": "c", "cwd": "/w" },
                { "sessionId": "a", "cwd": "/w" },
                { "sessionId": "b", "cwd": "/w" }
            ])
        );
        tie_server.shutdown();
    }

    /// The listing filters live sessions with ONE batch liveness call:
    /// the per-header probe it replaced cost a cross-plugin round trip per
    /// stored row.
    #[test]
    fn list_sessions_asks_liveness_once_for_the_whole_page() {
        let rows = json!([
            { "header": { "id": "s-live", "cwd": "/w", "createdAt": 30 } },
            { "header": { "id": "s-dead", "cwd": "/w", "createdAt": 20 } },
            { "header": { "id": "s-also-dead", "cwd": "/w", "createdAt": 10 } }
        ]);
        let link = ScriptedLink::new(move |service, method, payload| {
            match (service, method) {
                (agent::SERVICE_NAME, agent::METHOD_LIVE_SET) => {
                    // One id is live; the other two are not.
                    let live = payload
                        .get("sessionIds")
                        .and_then(Value::as_array)
                        .map(|ids| {
                            ids.iter()
                                .filter_map(Value::as_str)
                                .map(|id| (id.to_owned(), Value::Bool(id == "s-live")))
                                .collect::<serde_json::Map<String, Value>>()
                        })
                        .unwrap_or_default();
                    Ok(json!({ "live": live }))
                }
                (session_persistence::SERVICE_NAME, session_persistence::METHOD_PERSISTED_LIST) => {
                    Ok(json!({ "sessions": rows }))
                }
                _ => Err(format!("unscripted {service}/{method}")),
            }
        });
        let (server, _writer) = server_with(Arc::clone(&link));
        let page = server.list_sessions(&json!({})).expect("the listing");
        assert_eq!(
            page["sessions"],
            json!([
                { "sessionId": "s-dead", "cwd": "/w" },
                { "sessionId": "s-also-dead", "cwd": "/w" }
            ]),
            "the live session is filtered out of the listing"
        );
        let calls = link.calls();
        assert_eq!(
            calls
                .iter()
                .filter(|(service, method, _)| {
                    service == agent::SERVICE_NAME && *method == agent::METHOD_LIVE_SET
                })
                .count(),
            1,
            "the batch arm answers the whole page"
        );
        assert!(
            !calls.iter().any(|(service, method, _)| {
                service == agent::SERVICE_NAME && *method == agent::METHOD_LIVE
            }),
            "no per-header probe remains"
        );
        let batch = calls
            .iter()
            .find(|(service, method, _)| {
                service == agent::SERVICE_NAME && *method == agent::METHOD_LIVE_SET
            })
            .map(|(_, _, payload)| payload)
            .expect("the batch call");
        assert_eq!(
            batch["sessionIds"],
            json!(["s-live", "s-dead", "s-also-dead"]),
            "the batch carries the plausible candidates in stored order"
        );
        server.shutdown();
    }

    /// A refused batch chunk falls back to the per-id probe for its ids, so
    /// one failed call cannot fail the whole listing open (a live session
    /// would otherwise be listed as resumable).
    #[test]
    fn a_refused_liveness_batch_falls_back_to_the_single_probe() {
        let rows = json!([
            { "header": { "id": "s-live", "cwd": "/w", "createdAt": 30 } },
            { "header": { "id": "s-dead", "cwd": "/w", "createdAt": 20 } }
        ]);
        let link = ScriptedLink::new(move |service, method, payload| match (service, method) {
            (agent::SERVICE_NAME, agent::METHOD_LIVE_SET) => {
                Err("live-set is not served by this host".to_owned())
            }
            (agent::SERVICE_NAME, agent::METHOD_LIVE) => {
                let live = payload["sessionId"] == "s-live";
                Ok(json!({ "live": live }))
            }
            (session_persistence::SERVICE_NAME, session_persistence::METHOD_PERSISTED_LIST) => {
                Ok(json!({ "sessions": rows }))
            }
            _ => Err(format!("unscripted {service}/{method}")),
        });
        let (server, _writer) = server_with(Arc::clone(&link));
        let page = server.list_sessions(&json!({})).expect("the listing");
        assert_eq!(
            page["sessions"],
            json!([{ "sessionId": "s-dead", "cwd": "/w" }]),
            "the live session is still filtered out through the fallback probe"
        );
        assert!(
            link.calls().iter().any(|(service, method, _)| {
                service == agent::SERVICE_NAME && *method == agent::METHOD_LIVE
            }),
            "the fallback probe ran"
        );
        server.shutdown();
    }

    #[test]
    fn list_sessions_refuses_tampered_cursors_and_filters_by_cwd() {
        let rows = json!([
            { "header": { "id": "s-a", "cwd": "/w", "createdAt": 10 } },
            { "header": { "id": "s-b", "cwd": "/other", "createdAt": 20 } }
        ]);
        let (server, _writer) = server_with(host_link(rows, json!(null)));
        let mut tampered = encode_cursor(&Cursor {
            created_at: 10,
            session_id: "s-a".to_owned(),
        });
        tampered.push('A');
        let error = server
            .list_sessions(&json!({ "cursor": tampered }))
            .expect_err("a tampered cursor refuses");
        assert!(error.message.contains("cursor is invalid"));
        let error = server
            .list_sessions(&json!({ "cwd": "relative" }))
            .expect_err("a relative filter refuses");
        assert!(error.message.contains("cwd must be an absolute path"));
        let filtered = server
            .list_sessions(&json!({ "cwd": "/w" }))
            .expect("the cwd filter");
        assert_eq!(
            filtered["sessions"],
            json!([{ "sessionId": "s-a", "cwd": "/w" }])
        );
        server.shutdown();
    }

    #[test]
    fn resume_restores_the_logged_route_without_replaying_updates() {
        let rows = json!([{ "header": { "id": "s1", "cwd": "/w", "createdAt": 1 } }]);
        let logged = json!({
            "config": { "provider": "alpha", "model": "a-1" },
            "adapterDefaults": { "reasoningEffort": true }
        });
        let link = host_link(rows, logged);
        let (server, writer) = server_with(Arc::clone(&link));
        let result = server
            .resume_session(&json!({ "sessionId": "s1", "cwd": "/w", "mcpServers": [] }))
            .expect("the session resumes");
        assert!(
            result["configOptions"].is_array(),
            "the option state returns"
        );
        assert!(server.session("s1").is_some(), "the session is published");
        let resumed = link
            .calls()
            .into_iter()
            .find(|(service, method, _)| {
                service == agent::SERVICE_NAME && *method == agent::METHOD_RESUME
            })
            .expect("the resume call");
        assert_eq!(resumed.2["provider"], json!("alpha"));
        assert_eq!(resumed.2["model"], json!("a-1"));
        assert!(
            !resumed
                .2
                .get("reasoningEffort")
                .is_some_and(serde_json::Value::is_string),
            "a materialized adapter default is not replayed: {resumed:?}"
        );
        assert!(
            writer
                .lines()
                .iter()
                .all(|line| !line.contains("session/update")),
            "resume does not replay pre-resume updates"
        );
        server.shutdown();
    }

    #[test]
    fn resume_refuses_active_subagent_and_fork_sessions() {
        let rows = json!([
            { "header": { "id": "s-active", "cwd": "/w", "createdAt": 1 } },
            { "header": { "id": "s-sub", "cwd": "/w", "createdAt": 2, "origin": "subagent" } },
            { "header": { "id": "s-fork", "cwd": "/w", "createdAt": 3, "parentSession": "p" } },
            { "header": { "id": "s-cwd", "cwd": "/w", "createdAt": 4 } }
        ]);
        let link = host_link(rows, json!(null));
        let (server, _writer) = server_with(link);
        let created = server
            .new_session(&json!({ "cwd": "/", "mcpServers": [] }))
            .expect("the active session");
        let active_id = created["sessionId"].as_str().expect("id");
        let error = server
            .resume_session(&json!({ "sessionId": active_id, "cwd": "/", "mcpServers": [] }))
            .expect_err("an active session refuses");
        assert!(error.message.contains("already active"));
        for session_id in ["s-sub", "s-fork"] {
            let error = server
                .resume_session(&json!({ "sessionId": session_id, "cwd": "/w", "mcpServers": [] }))
                .expect_err("a child session refuses");
            assert!(
                error.message.contains("not resumable"),
                "{session_id}: {error:?}"
            );
        }
        let error = server
            .resume_session(&json!({ "sessionId": "s-cwd", "cwd": "/elsewhere", "mcpServers": [] }))
            .expect_err("a mismatched cwd refuses");
        assert!(error.message.contains("cwd does not match"));
        server.shutdown();
    }

    #[test]
    fn approval_asks_gate_and_round_trip_through_the_client() {
        let (server, writer) = server_with(host_link(json!([]), json!(null)));
        let created = server
            .new_session(&json!({ "cwd": "/", "mcpServers": [] }))
            .expect("the session");
        let session_id = created["sessionId"].as_str().expect("id").to_owned();
        assert_eq!(
            server
                .approval_ask(&json!({ "agent": session_id }))
                .expect("a call without an id delegates"),
            json!({ "answer": "delegate" })
        );
        assert_eq!(
            server
                .approval_ask(&json!({ "agent": "ghost", "call_id": "c" }))
                .expect("a foreign session delegates"),
            json!({ "answer": "delegate" })
        );
        let conn = Arc::clone(&server.conn);
        let ask_server = Arc::clone(&server);
        let ask_id = session_id;
        let responder = std::thread::spawn(move || {
            ask_server.approval_ask(&json!({ "agent": ask_id, "call_id": "call-1" }))
        });
        let deadline = Instant::now() + Duration::from_secs(5);
        let request = loop {
            if let Some(line) = writer
                .lines()
                .into_iter()
                .find(|line| line.contains("session/request_permission"))
            {
                break line;
            }
            assert!(
                Instant::now() < deadline,
                "the permission request goes down"
            );
            std::thread::sleep(Duration::from_millis(5));
        };
        let frame: serde_json::Value = serde_json::from_str(&request).expect("the frame");
        let request_id: Id = serde_json::from_value(frame["id"].clone()).expect("the request id");
        assert_eq!(frame["params"]["options"][0]["kind"], "allow_once");
        assert_eq!(frame["params"]["options"][1]["kind"], "reject_once");
        conn.route_response(
            &request_id,
            Ok(json!({ "outcome": "selected", "optionId": "allow-once" })),
        );
        let answer = responder
            .join()
            .expect("the ask thread")
            .expect("the answer");
        assert_eq!(answer, json!({ "answer": "allowed-once" }));
        server.shutdown();
    }
}
