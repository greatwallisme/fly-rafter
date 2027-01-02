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
use fr_wire::services::{agent, fs, mcp, session_persistence};
use serde_json::{Value, json};
use uuid::Uuid;

use crate::engine::{Connection, RequestToken};
use crate::link::Link;
use crate::model_control::{ModelControl, Selection, recorded_selection};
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

/// One resume payload carrying the recorded selection as authoritative
/// (the agent loop does not continue a logged header effort over it).
fn resume_payload(session_id: &str, selection: Option<&Selection>) -> Value {
    let mut payload = json!({
        "sessionId": session_id,
        "selectionRecorded": selection.is_some(),
    });
    if let Some(selection) = selection {
        payload["provider"] = Value::String(selection.provider.clone());
        payload["model"] = Value::String(selection.model.clone());
        if let Some(effort) = &selection.reasoning_effort {
            payload["reasoningEffort"] = Value::String(effort.clone());
        }
    }
    payload
}

/// Extracts one fs body-level `{error: {code, message}}` refusal detail.
fn fs_reply_error(reply: &Value) -> Option<String> {
    let error = reply.get("error")?.as_object()?;
    let code = error.get("code").and_then(Value::as_str);
    let message = error.get("message").and_then(Value::as_str);
    Some(match (code, message) {
        (Some(code), Some(message)) => format!("{code}: {message}"),
        (Some(code), None) => code.to_owned(),
        (None, Some(message)) => message.to_owned(),
        (None, None) => "fs refused the request".to_owned(),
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
        let cwd = self.canonical_workspace(&params.cwd)?;
        let servers = crate::mcp::resolve_servers(&params.mcp_servers, &params.cwd)
            .map_err(|error| RpcError::invalid_params(&error))?;
        let session_id = Uuid::new_v4().to_string();
        let mut create = json!({
            "sessionId": session_id,
            "cwd": cwd,
            "meta": { "cwd": cwd },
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
            session_id.clone(),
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

    /// Resolves the requested workspace into the canonical spelling the
    /// Session header records (the dsh `fs.resolve` + `fs.processPath`).
    /// `fs` is optional (descriptor `optional`, ABI v11): its absence keeps
    /// the requested spelling, matching the dsh `fs === undefined` arm.
    fn canonical_workspace(&self, cwd: &str) -> Result<String, RpcError> {
        let reply = match self.link.require(
            fs::SERVICE_NAME,
            fs::METHOD_RESOLVE,
            &json!({ "path": cwd }),
        ) {
            Ok(reply) => reply,
            Err(error) if fr_wire::outbound::is_inactive_dependency(&error) => {
                return Ok(cwd.to_owned());
            }
            Err(error) => {
                return Err(RpcError::internal_error(&format!(
                    "session/new workspace resolve failed: {error}"
                )));
            }
        };
        if let Some(detail) = fs_reply_error(&reply) {
            return Err(RpcError::internal_error(&format!(
                "session/new workspace resolve failed: {detail}"
            )));
        }
        let target = reply.get("target").cloned().ok_or_else(|| {
            RpcError::internal_error("session/new workspace resolve reply carries no target")
        })?;
        let reply = self
            .link
            .require(
                fs::SERVICE_NAME,
                fs::METHOD_PROCESS_PATH,
                &json!({ "target": target }),
            )
            .map_err(|error| {
                RpcError::internal_error(&format!(
                    "session/new workspace process-path failed: {error}"
                ))
            })?;
        if let Some(detail) = fs_reply_error(&reply) {
            return Err(RpcError::internal_error(&format!(
                "session/new workspace process-path failed: {detail}"
            )));
        }
        reply
            .get("path")
            .and_then(Value::as_str)
            .map(str::to_owned)
            .ok_or_else(|| {
                RpcError::internal_error("session/new workspace process-path reply carries no path")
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

    /// The selection a resumed session runs under: its recorded model
    /// selection, else the deployment fallback.
    fn resume_selection(&self, session_id: &str) -> Result<Option<Selection>, RpcError> {
        let recorded = recorded_selection(self.link.as_ref(), session_id).map_err(|error| {
            RpcError::internal_error(&format!(
                "session/resume model selection read failed: {error}"
            ))
        })?;
        Ok(recorded.or_else(|| initial_selection(self.provider.as_deref(), self.model.as_deref())))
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
        if header.get("origin").and_then(Value::as_str) == Some("subagent") {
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
        let selection = self.resume_selection(session_id)?;
        let resume = resume_payload(session_id, selection.as_ref());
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
        let model = Arc::new(ModelControl::new(
            Arc::clone(&self.link),
            session_id.clone(),
            initial_selection(self.provider.as_deref(), self.model.as_deref()),
        ));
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
mod handler_tests;
