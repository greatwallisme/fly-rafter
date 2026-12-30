// Rust guideline compliant 2026-12-30
//! The dylib shell for the `session-environment` plugin (dsh
//! `session-environment/src/index.ts` 1:1).

use std::collections::{HashMap, HashSet};
use std::ffi::c_void;
use std::sync::Mutex;

use dougong_abi::{ABI_VERSION, HostExports, STATUS_CAPACITY, STATUS_FAILED, STATUS_OK, write_out};
use fr_host_link::HostLink;
use fr_wire::services::{
    fs, sandbox_policy, session_environment, session_persistence, system_prompt, workspace,
};
use fr_wire::session_read::SessionLog;
use serde_json::{Value, json};

/// The dylib artifact's plugin name.
pub const PLUGIN_NAME: &str = "fr-session-environment";

/// The `agent/created` listener id.
pub const EV_AGENT_CREATED: u32 = 1;
/// The `agent/pre-step` listener id.
pub const EV_PRE_STEP: u32 = 2;
/// The `session/disposed` listener id.
pub const EV_SESSION_DISPOSED: u32 = 3;

/// The `OTHER_DIRECTORIES` runtime-context order (dsh `CONTEXT_ORDERS`).
const OTHER_DIRECTORIES_ORDER: f64 = 105.0;
/// The context registration name (dsh `session-environment:other-directories`).
const CONTEXT_NAME: &str = "session-environment:other-directories";
/// The durable event this plugin produces.
const ENVIRONMENT_CHANGE_EVENT: &str = "environment/change";

/// The descriptor the loader consumes.
pub(crate) fn descriptor_json() -> String {
    json!({
        "name": PLUGIN_NAME,
        "version": env!("CARGO_PKG_VERSION"),
        "provide": [session_environment::SERVICE_NAME],
        "inject": [
            "fs",
            "sandbox-policy",
            "system-prompt",
            "session-persistence",
            "workspace",
        ],
        "listen": {
            "agent/created": 1,
            "agent/pre-step": 2,
            "session/disposed": 3,
        },
    })
    .to_string()
}

/// What one live Session has registered.
#[derive(Debug, Default)]
struct Registered {
    /// The other directories listed at the Agent's first read or the
    /// current turn's start (kept for the rest of the turn).
    listed: Option<Vec<String>>,
    /// The granted directories, in the environment's order.
    directories: Vec<String>,
    /// The sandbox-policy registration tokens of `directories`.
    tokens: Vec<u64>,
}

/// The per-activation shell state.
pub struct ShellState {
    link: HostLink,
    sessions: Mutex<HashMap<String, Registered>>,
    warned: Mutex<HashSet<(String, String)>>,
}

impl std::fmt::Debug for ShellState {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ShellState").finish_non_exhaustive()
    }
}

/// The session facts the refresh reads from its log header and events.
#[derive(Debug, Default, Clone)]
struct SessionFacts {
    cwd: Option<String>,
    origin: Option<String>,
    parent_session: Option<String>,
    followed: Option<String>,
}

fn environment_id(log: &SessionLog) -> Option<String> {
    log.events.iter().rev().find_map(|event| {
        if event.get("type").and_then(Value::as_str) != Some(ENVIRONMENT_CHANGE_EVENT) {
            return None;
        }
        event
            .pointer("/data/id")
            .and_then(Value::as_str)
            .filter(|id| !id.is_empty())
            .map(str::to_owned)
    })
}

fn session_facts(log: &SessionLog) -> SessionFacts {
    let header = log.header.as_ref();
    SessionFacts {
        cwd: header
            .and_then(|header| header.get("cwd"))
            .and_then(Value::as_str)
            .map(str::to_owned),
        origin: header
            .and_then(|header| header.get("origin"))
            .and_then(Value::as_str)
            .map(str::to_owned),
        parent_session: header
            .and_then(|header| header.get("parentSession"))
            .and_then(Value::as_str)
            .map(str::to_owned),
        followed: environment_id(log),
    }
}

/// The other directories of one environment in the environment's order,
/// excluding the Session's header cwd.
pub(crate) fn other_directories(resources: &[String], cwd: Option<&str>) -> Vec<String> {
    resources
        .iter()
        .filter(|path| Some(path.as_str()) != cwd)
        .cloned()
        .collect()
}

/// Whether physical `path` is physical `root` or lies below it (lexical).
pub(crate) fn within(root: &str, path: &str) -> bool {
    if root == path {
        return true;
    }
    let root = root.trim_end_matches('/');
    if root.is_empty() {
        return path.starts_with('/');
    }
    path.strip_prefix(root)
        .is_some_and(|rest| rest.starts_with('/'))
}

/// Whether one path is an absolute execution-world path.
pub(crate) fn is_execution_absolute(path: &str) -> bool {
    let bytes = path.as_bytes();
    path.starts_with('/')
        || (bytes.first().is_some_and(u8::is_ascii_alphabetic)
            && bytes.get(1) == Some(&b':')
            && bytes
                .get(2)
                .is_some_and(|byte| *byte == b'/' || *byte == b'\\'))
}

/// Chooses the listed directories usable now, in listed order.
pub(crate) fn usable_from(
    roots: &[String],
    main: Option<&str>,
    inspect: &mut dyn FnMut(&str) -> Option<String>,
) -> Vec<String> {
    let mut candidates: Vec<String> = Vec::new();
    for root in roots {
        if is_execution_absolute(root) && !candidates.contains(root) {
            candidates.push(root.clone());
        }
    }
    let physical: Vec<Option<String>> = candidates.iter().map(|root| inspect(root)).collect();
    let present: Vec<String> = candidates
        .iter()
        .zip(physical)
        .filter(|(root, physical)| {
            physical.as_deref() == Some(root.as_str())
                && main.is_none_or(|main| !within(main, root))
        })
        .map(|(root, _)| root.clone())
        .collect();
    present
        .iter()
        .filter(|root| {
            !present
                .iter()
                .any(|other| other != *root && within(other, root))
        })
        .cloned()
        .collect()
}

/// The context text for one Session's granted directories.
pub(crate) fn context_text(directories: &[String]) -> String {
    if directories.is_empty() {
        return String::new();
    }
    let listed = serde_json::to_string(directories).unwrap_or_default();
    format!("Other directories of this session: {listed}.")
}

impl ShellState {
    /// Builds the state over one copied vtable (tests drive the pure
    /// helpers and the service face directly).
    #[must_use]
    pub fn new(link: HostLink) -> Self {
        Self {
            link,
            sessions: Mutex::new(HashMap::new()),
            warned: Mutex::new(HashSet::new()),
        }
    }

    fn call_json(&self, service: &str, method: u32, payload: &Value) -> Result<Value, String> {
        let bytes = serde_json::to_vec(payload)
            .map_err(|error| format!("session-environment payload encode failed: {error}"))?;
        let reply = self.link.require(service, method, &bytes)?;
        serde_json::from_slice(&reply)
            .map_err(|error| format!("session-environment reply decode failed: {error}"))
    }

    fn read_session(&self, session_id: &str) -> Result<Option<SessionLog>, String> {
        let link = &self.link;
        let mut require = |method: u32, payload: &[u8]| -> Result<Vec<u8>, String> {
            link.require(session_persistence::SERVICE_NAME, method, payload)
        };
        let live = fr_wire::session_read::read_live_log_from_filtered(
            session_id,
            0,
            &[ENVIRONMENT_CHANGE_EVENT],
            &mut require,
        )?;
        if live.is_some() {
            return Ok(live);
        }
        fr_wire::session_read::read_cold_log_from_filtered(
            session_id,
            0,
            &[ENVIRONMENT_CHANGE_EVENT],
            &mut require,
        )
    }

    fn append_environment_change(&self, session_id: &str, id: &str) -> Result<(), String> {
        self.call_json(
            session_persistence::SERVICE_NAME,
            session_persistence::METHOD_SESSION_APPEND,
            &json!({
                "id": session_id,
                "type": ENVIRONMENT_CHANGE_EVENT,
                "data": { "id": id },
            }),
        )
        .map(|_| ())
    }

    fn resolve_default(
        &self,
        session_id: &str,
        facts: &SessionFacts,
    ) -> Result<Option<String>, String> {
        let reply = self.call_json(
            workspace::SERVICE_NAME,
            workspace::METHOD_RESOLVE_BY_SESSION,
            &json!({ "sessionId": session_id }),
        )?;
        if let Some(id) = reply
            .pointer("/workspace/defaultEnvironmentId")
            .and_then(Value::as_str)
            .filter(|id| !id.is_empty())
        {
            return Ok(Some(id.to_owned()));
        }
        if facts.origin.as_deref() == Some("subagent")
            && let Some(parent) = facts.parent_session.as_deref()
            && let Some(log) = self.read_session(parent)?
        {
            return Ok(environment_id(&log));
        }
        Ok(None)
    }

    fn environment_resources(&self, environment_id: &str) -> Result<Vec<String>, String> {
        let reply = self.call_json(
            workspace::SERVICE_NAME,
            workspace::METHOD_ENVIRONMENT_GET,
            &json!({ "environmentId": environment_id }),
        )?;
        let environment = reply.get("environment").filter(|value| !value.is_null());
        let resources = environment
            .and_then(|environment| environment.get("resources"))
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default();
        Ok(resources
            .iter()
            .filter_map(|resource| {
                resource
                    .get("path")
                    .and_then(Value::as_str)
                    .map(str::to_owned)
            })
            .collect())
    }

    fn other_directories(
        &self,
        environment_id: &str,
        cwd: Option<&str>,
    ) -> Result<Vec<String>, String> {
        let resources = self.environment_resources(environment_id)?;
        Ok(other_directories(&resources, cwd))
    }

    fn report_unreadable(&self, session_id: &str, path: &str, error: &str) {
        let key = (session_id.to_owned(), path.to_owned());
        let first = self
            .warned
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .insert(key);
        if first {
            eprintln!(
                "fr: session-environment: could not inspect {} for Session {}; it is treated as missing: {error}",
                json!(path),
                json!(session_id)
            );
        }
    }

    fn inspect(&self, session_id: &str, path: &str) -> Option<String> {
        let target = match self.call_json(
            fs::SERVICE_NAME,
            fs::METHOD_RESOLVE,
            &json!({ "path": path }),
        ) {
            Ok(reply) => reply.get("target").cloned()?,
            Err(error) => {
                self.report_unreadable(session_id, path, &error);
                return None;
            }
        };
        let info = match self.call_json(
            fs::SERVICE_NAME,
            fs::METHOD_STAT,
            &json!({ "target": target }),
        ) {
            Ok(reply) => reply.get("info").cloned().unwrap_or(Value::Null),
            Err(error) => {
                self.report_unreadable(session_id, path, &error);
                return None;
            }
        };
        if info.get("kind").and_then(Value::as_str) != Some("directory") {
            return None;
        }
        match self.call_json(
            fs::SERVICE_NAME,
            fs::METHOD_PROCESS_PATH,
            &json!({ "target": target }),
        ) {
            Ok(reply) => reply.get("path").and_then(Value::as_str).map(str::to_owned),
            Err(error) => {
                self.report_unreadable(session_id, path, &error);
                None
            }
        }
    }

    fn unregister_token(&self, token: u64) {
        let _ = self.call_json(
            sandbox_policy::SERVICE_NAME,
            sandbox_policy::METHOD_UNREGISTER_WRITABLE_ROOT,
            &json!({ "token": token }),
        );
    }

    fn register_directories(&self, session_id: &str, directories: &[String]) {
        let mut tokens = Vec::new();
        for directory in directories {
            match self.call_json(
                sandbox_policy::SERVICE_NAME,
                sandbox_policy::METHOD_REGISTER_WRITABLE_ROOT,
                &json!({ "session": session_id, "directory": directory }),
            ) {
                Ok(reply) => {
                    let Some(token) = reply.get("token").and_then(Value::as_u64) else {
                        eprintln!(
                            "fr: session-environment: writable-root registration reply carries no token"
                        );
                        for token in tokens {
                            self.unregister_token(token);
                        }
                        return;
                    };
                    tokens.push(token);
                }
                Err(error) => {
                    eprintln!(
                        "fr: session-environment: could not register the directories of Session {}: {error}",
                        json!(session_id)
                    );
                    for token in tokens {
                        self.unregister_token(token);
                    }
                    return;
                }
            }
        }
        let mut sessions = self
            .sessions
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if let Some(state) = sessions.get_mut(session_id) {
            state.directories = directories.to_vec();
            state.tokens = tokens;
        } else {
            drop(sessions);
            for token in tokens {
                self.unregister_token(token);
            }
        }
    }

    /// Refreshes one Session's listed and granted directories.
    ///
    /// # Errors
    ///
    /// The log/registry/filesystem transport refusal.
    pub fn refresh(&self, session_id: &str, turn_start: bool) -> Result<(), String> {
        let Some(log) = self.read_session(session_id)? else {
            return Ok(());
        };
        let facts = session_facts(&log);
        let existing_listed = self
            .sessions
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .get(session_id)
            .and_then(|state| state.listed.clone());
        let mut listed = existing_listed;
        if turn_start {
            let mut followed = facts.followed.clone();
            if followed.is_none()
                && let Some(id) = self.resolve_default(session_id, &facts)?
            {
                self.append_environment_change(session_id, &id)?;
                followed = Some(id);
            }
            listed = Some(match &followed {
                Some(id) => self.other_directories(id, facts.cwd.as_deref())?,
                None => Vec::new(),
            });
        } else if listed.is_none() {
            listed = Some(match &facts.followed {
                Some(id) => self.other_directories(id, facts.cwd.as_deref())?,
                None => Vec::new(),
            });
        }
        let listed = listed.unwrap_or_default();
        let main = facts.cwd.as_deref().map(|cwd| {
            self.inspect(session_id, cwd)
                .unwrap_or_else(|| cwd.to_owned())
        });
        let mut inspect = |path: &str| self.inspect(session_id, path);
        let directories = usable_from(&listed, main.as_deref(), &mut inspect);
        let (old_tokens, changed) = {
            let mut sessions = self
                .sessions
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            let state = sessions.entry(session_id.to_owned()).or_default();
            state.listed = Some(listed);
            let outcome = if state.directories == directories {
                (Vec::new(), false)
            } else {
                let old = std::mem::take(&mut state.tokens);
                state.directories.clear();
                (old, true)
            };
            drop(sessions);
            outcome
        };
        if !changed {
            return Ok(());
        }
        for token in old_tokens {
            self.unregister_token(token);
        }
        if !directories.is_empty() {
            self.register_directories(session_id, &directories);
        }
        Ok(())
    }

    /// Releases one Session's registrations (the disposal edge).
    pub fn cleanup(&self, session_id: &str) {
        let state = self
            .sessions
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .remove(session_id);
        if let Some(state) = state {
            for token in state.tokens {
                self.unregister_token(token);
            }
        }
    }

    /// Releases every Session's registrations (plugin teardown).
    pub fn dispose(&self) {
        let sessions = std::mem::take(
            &mut *self
                .sessions
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner),
        );
        for state in sessions.into_values() {
            for token in state.tokens {
                self.unregister_token(token);
            }
        }
    }

    pub(crate) fn context_text_for(&self, session_id: Option<&str>) -> String {
        let Some(session_id) = session_id else {
            return String::new();
        };
        let directories = self
            .sessions
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .get(session_id)
            .map(|state| state.directories.clone())
            .unwrap_or_default();
        context_text(&directories)
    }

    fn serve(&self, method: u32, payload: &[u8]) -> Result<Vec<u8>, String> {
        let request: Value = if payload.is_empty() {
            json!({})
        } else {
            serde_json::from_slice(payload)
                .map_err(|error| format!("{PLUGIN_NAME} payload must be JSON: {error}"))?
        };
        let reply = match method {
            session_environment::METHOD_DESCRIBE => json!({
                "plugin": PLUGIN_NAME,
                "service": session_environment::SERVICE_NAME,
                "abiVersion": ABI_VERSION,
            }),
            session_environment::METHOD_CONTEXT_TEXT => {
                let session = fr_wire::context::context_session(&request)?;
                Value::String(self.context_text_for(session.as_deref()))
            }
            other => return Err(format!("unknown {PLUGIN_NAME} method {other}")),
        };
        serde_json::to_vec(&reply).map_err(|error| format!("reply encode: {error}"))
    }
}

/// Writes one activation refusal where an operator can read it.
fn report_setup_failure(message: &str) {
    use std::io::Write as _;
    let _ = writeln!(std::io::stderr(), "fr: {PLUGIN_NAME}: {message}");
}

pub(crate) unsafe extern "C" fn plugin_name(out: *mut u8, cap: usize, len: *mut usize) -> i32 {
    // SAFETY: host buffer contract.
    if unsafe { write_out(PLUGIN_NAME.as_bytes(), out, cap, len) } {
        STATUS_OK
    } else {
        STATUS_CAPACITY
    }
}

pub(crate) unsafe extern "C" fn descriptor(out: *mut u8, cap: usize, len: *mut usize) -> i32 {
    let text = descriptor_json();
    // SAFETY: host buffer contract.
    if unsafe { write_out(text.as_bytes(), out, cap, len) } {
        STATUS_OK
    } else {
        STATUS_CAPACITY
    }
}

fn context_registration() -> Value {
    json!({
        "name": CONTEXT_NAME,
        "order": OTHER_DIRECTORIES_ORDER,
        "text": {
            "textProvider": {
                "service": session_environment::SERVICE_NAME,
                "method": session_environment::METHOD_CONTEXT_TEXT,
            },
        },
        "interpolate": false,
        "required": true,
    })
}

pub(crate) unsafe extern "C" fn setup(
    host: *const HostExports,
    config: *const u8,
    config_len: usize,
) -> *mut c_void {
    if host.is_null() {
        report_setup_failure("setup requires a host vtable");
        return std::ptr::null_mut();
    }
    let config_bytes: &[u8] = if config.is_null() || config_len == 0 {
        b"null"
    } else {
        // SAFETY: the activation contract keeps `config` readable for this call.
        unsafe { fr_host_link::read_host_slice(config, config_len) }
    };
    let value: Value = match serde_json::from_slice(config_bytes) {
        Ok(value) => value,
        Err(error) => {
            report_setup_failure(&format!("config decode failed: {error}"));
            return std::ptr::null_mut();
        }
    };
    if !value.is_null() && !value.is_object() {
        report_setup_failure("config must be an object or null");
        return std::ptr::null_mut();
    }
    // SAFETY: the vtable pointer is valid for this call; the copy stays
    // callable until teardown returns.
    let link = HostLink::new(unsafe { *host });
    if let Err(error) = link.grant(
        system_prompt::SERVICE_NAME,
        session_environment::SERVICE_NAME,
    ) {
        report_setup_failure(&format!("grant failed: {error}"));
        return std::ptr::null_mut();
    }
    if let Err(error) = link.watch(
        system_prompt::SERVICE_NAME,
        system_prompt::METHOD_RELEASE_BY_OWNER,
    ) {
        report_setup_failure(&format!("context release watch failed: {error}"));
        return std::ptr::null_mut();
    }
    let registration = match serde_json::to_vec(&context_registration()) {
        Ok(bytes) => bytes,
        Err(error) => {
            report_setup_failure(&format!("context encode failed: {error}"));
            return std::ptr::null_mut();
        }
    };
    if let Err(error) = link.require(
        system_prompt::SERVICE_NAME,
        system_prompt::METHOD_REGISTER_CONTEXT,
        &registration,
    ) {
        report_setup_failure(&format!("context register failed: {error}"));
        return std::ptr::null_mut();
    }
    Box::into_raw(Box::new(ShellState::new(link))).cast::<c_void>()
}

pub(crate) unsafe extern "C" fn call(
    handle: *mut c_void,
    method: u32,
    payload: *const u8,
    payload_len: usize,
    out: *mut u8,
    out_cap: usize,
    out_len: *mut usize,
) -> i32 {
    if handle.is_null() {
        return STATUS_FAILED;
    }
    let payload: &[u8] = if payload.is_null() || payload_len == 0 {
        &[]
    } else {
        // SAFETY: the host delivers `payload_len` readable bytes.
        unsafe { fr_host_link::read_host_slice(payload, payload_len) }
    };
    // SAFETY: the handle was produced by `setup` and is valid until teardown.
    let state = unsafe { &*handle.cast::<ShellState>() };
    match state.serve(method, payload) {
        Ok(reply) => {
            // SAFETY: host buffer contract.
            if unsafe { write_out(&reply, out, out_cap, out_len) } {
                STATUS_OK
            } else {
                STATUS_CAPACITY
            }
        }
        Err(error) => {
            let body = json!({ "error": error }).to_string();
            // SAFETY: host buffer contract.
            let _ = unsafe { write_out(body.as_bytes(), out, out_cap, out_len) };
            STATUS_FAILED
        }
    }
}

pub(crate) unsafe extern "C" fn on_event(
    handle: *mut c_void,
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
        // SAFETY: the host delivers `in_len` readable bytes.
        unsafe { fr_host_link::read_host_slice(in_data, in_len) }
    };
    // SAFETY: the handle was produced by `setup` and is valid until teardown.
    let state = unsafe { &*handle.cast::<ShellState>() };
    let parsed: Value = match serde_json::from_slice(payload) {
        Ok(value) => value,
        Err(error) => {
            eprintln!("fr: session-environment: event payload must be JSON: {error}");
            Value::Null
        }
    };
    let session_id = parsed
        .get("sessionId")
        .and_then(Value::as_str)
        .map(str::to_owned);
    match event {
        EV_AGENT_CREATED => {
            if let Some(session) = session_id.as_deref() {
                state.cleanup(session);
                if let Err(error) = state.refresh(session, false) {
                    eprintln!(
                        "fr: session-environment: could not apply the environment of Session {}: {error}",
                        json!(session)
                    );
                }
            }
        }
        EV_PRE_STEP => {
            if let Some(session) = session_id.as_deref() {
                let turn_start = parsed.get("step").and_then(Value::as_u64) == Some(1);
                if let Err(error) = state.refresh(session, turn_start) {
                    eprintln!(
                        "fr: session-environment: could not apply the environment of Session {}: {error}",
                        json!(session)
                    );
                }
            }
        }
        EV_SESSION_DISPOSED => {
            if let Some(session) = session_id.as_deref() {
                state.cleanup(session);
            }
        }
        other => {
            let body =
                json!({ "error": format!("unknown {PLUGIN_NAME} event {other}") }).to_string();
            // SAFETY: host buffer contract.
            let _ = unsafe { write_out(body.as_bytes(), out, cap, out_len) };
            return STATUS_FAILED;
        }
    }
    // Serial/emit chains hand each listener's return to the next: echo the payload.
    // SAFETY: host buffer contract.
    if unsafe { write_out(payload, out, cap, out_len) } {
        STATUS_OK
    } else {
        STATUS_CAPACITY
    }
}

pub(crate) const unsafe extern "C" fn on_next(
    _handle: *mut c_void,
    _event: u32,
    _chain_status: i32,
    _data: *const u8,
    _len: usize,
    _out: *mut u8,
    _cap: usize,
    _out_len: *mut usize,
) -> i32 {
    STATUS_FAILED
}

pub(crate) unsafe extern "C" fn teardown(handle: *mut c_void) {
    if handle.is_null() {
        return;
    }
    // SAFETY: the handle was produced by `setup` and torn down exactly once.
    let state = unsafe { Box::from_raw(handle.cast::<ShellState>()) };
    state.dispose();
}
