// Rust guideline compliant 2026-12-31
//! The production service seams over one copied host vtable.
//!
//! Every core action crosses the fr dynamic channel: the storage domain's
//! marker/report/global writes, the agent liveness/status/resume/followup
//! faces, the session persistence read/flush faces, the turn-state log read,
//! and the session title read.

use fr_host_link::HostLink;
use fr_wire::services::{agent, session_persistence, session_title, storage_domain};
use serde_json::{Value, json};

use crate::domain::{
    CONFIG_PLUGIN_NAME, Config, DOMAIN_NAME, RUNNING_TABLE, RUNS_TABLE, RunReport, RunningMarker,
    TURN_STATE_EVENT_TYPES, TurnState, fold_turn_events,
};
use crate::driver::{ResolveError, Seams};

/// The wire-backed seams over one copied host vtable.
pub struct WireSeams {
    link: HostLink,
}

impl std::fmt::Debug for WireSeams {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("WireSeams").finish_non_exhaustive()
    }
}

impl WireSeams {
    /// Wraps one copied host link.
    pub const fn new(link: HostLink) -> Self {
        Self { link }
    }

    fn call_unwrapped(&self, service: &str, method: u32, payload: &Value) -> Result<Value, String> {
        let bytes = serde_json::to_vec(payload)
            .map_err(|error| format!("{service} request encode failed: {error}"))?;
        match self.link.require(service, method, &bytes) {
            Ok(reply) => {
                let parsed: Value = serde_json::from_slice(&reply)
                    .map_err(|error| format!("{service}#{method} reply decode failed: {error}"))?;
                if let Some(error) = parsed.get("error") {
                    return Err(error_message(error));
                }
                Ok(parsed)
            }
            Err(raw) => Err(error_text(&raw)),
        }
    }

    fn storage_ok(&self, method: u32, payload: &Value) -> Result<(), String> {
        let bytes = serde_json::to_vec(payload)
            .map_err(|error| format!("storage request encode failed: {error}"))?;
        match self
            .link
            .require(storage_domain::SERVICE_NAME, method, &bytes)
        {
            Ok(_) => Ok(()),
            Err(raw) => Err(error_text(&raw)),
        }
    }

    fn live(&self, session: &str) -> Result<bool, String> {
        let reply = self.call_unwrapped(
            agent::SERVICE_NAME,
            agent::METHOD_LIVE,
            &json!({ "sessionId": session }),
        )?;
        Ok(reply.get("live").and_then(Value::as_bool) == Some(true))
    }

    fn persisted_header(&self, session: &str) -> Result<Option<Value>, String> {
        let listing = self.call_unwrapped(
            session_persistence::SERVICE_NAME,
            session_persistence::METHOD_PERSISTED_LIST,
            &json!({}),
        )?;
        Ok(listing
            .get("sessions")
            .and_then(Value::as_array)
            .and_then(|rows| {
                rows.iter().find_map(|row| {
                    let header = row.get("header")?;
                    let id = header.get("id").and_then(Value::as_str)?;
                    (id == session).then(|| header.clone())
                })
            }))
    }

    fn live_header(&self, session: &str) -> Result<Option<Value>, String> {
        match self.link.require(
            session_persistence::SERVICE_NAME,
            session_persistence::METHOD_SESSION_READ,
            &serde_json::to_vec(&json!({
                "id": session,
                "includeEvents": false,
                "includeSurface": false,
            }))
            .map_err(|error| format!("session read encode failed: {error}"))?,
        ) {
            Ok(reply) => {
                let parsed: Value = serde_json::from_slice(&reply)
                    .map_err(|error| format!("session read reply decode failed: {error}"))?;
                Ok(parsed.get("header").cloned())
            }
            Err(raw) => {
                let message = error_text(&raw);
                if message.contains("is not live in this store") {
                    Ok(None)
                } else {
                    Err(message)
                }
            }
        }
    }
}

/// Extracts the stable diagnostic from a wire failure document.
fn error_text(raw: &str) -> String {
    let mut candidate = serde_json::from_str::<Value>(raw).ok();
    if let Some(document) = candidate.as_ref()
        && document.get("error").is_none()
        && let Some(message) = document.get("message").and_then(Value::as_str)
    {
        if let Some(position) = message.find("failed: ") {
            candidate = serde_json::from_str(message[position + "failed: ".len()..].trim()).ok();
        } else if message.trim_start().starts_with('{') {
            candidate = serde_json::from_str(message.trim()).ok();
        }
    }
    let Some(document) = candidate else {
        return raw.trim().to_owned();
    };
    if let Some(error) = document.get("error") {
        return error_message(error);
    }
    if let Some(message) = document.get("message").and_then(Value::as_str) {
        return document
            .get("code")
            .and_then(Value::as_str)
            .map_or_else(|| message.to_owned(), |code| format!("{code}: {message}"));
    }
    raw.trim().to_owned()
}

fn error_message(error: &Value) -> String {
    if let Some(message) = error.as_str() {
        return message.to_owned();
    }
    if let Some(message) = error.get("message").and_then(Value::as_str) {
        return error
            .get("code")
            .and_then(Value::as_str)
            .map_or_else(|| message.to_owned(), |code| format!("{code}: {message}"));
    }
    error.to_string()
}

/// Classifies one agent-resume failure: not-found, another writer holds the
/// session lease (dsh `SessionAlreadyOwnedError` → `session/writer-held`),
/// or an uncoded failure the caller reports without a code.
pub fn classify_resume_refusal(message: String) -> ResolveError {
    // Check the coded token before the loose not-found substring: an opaque
    // session id containing "not found" must not shadow a writer-held refusal.
    if let Some(detail) = fr_wire::outbound::coded_error_detail(&message, "session/writer-held") {
        return ResolveError::Coded {
            code: "session/writer-held".to_owned(),
            message: detail,
        };
    }
    if message.contains("not found") {
        return ResolveError::NotFound(message);
    }
    ResolveError::Uncoded(message)
}

impl Seams for WireSeams {
    fn put_marker(&self, session: &str, marker: &RunningMarker) -> Result<(), String> {
        self.storage_ok(
            storage_domain::METHOD_PUT_RECORD,
            &json!({
                "domain": DOMAIN_NAME,
                "table": RUNNING_TABLE,
                "key": session,
                "value": marker.to_value(),
            }),
        )
    }

    fn delete_marker(&self, session: &str) -> Result<(), String> {
        self.storage_ok(
            storage_domain::METHOD_DELETE_RECORD,
            &json!({
                "domain": DOMAIN_NAME,
                "table": RUNNING_TABLE,
                "key": session,
            }),
        )
    }

    fn set_settled(&self, settled: bool) -> Result<(), String> {
        self.storage_ok(
            storage_domain::METHOD_SET_GLOBAL,
            &json!({
                "domain": DOMAIN_NAME,
                "value": { "settled": settled },
            }),
        )
    }

    fn put_run(&self, run_id: &str, report: &RunReport) -> Result<(), String> {
        self.storage_ok(
            storage_domain::METHOD_PUT_RECORD,
            &json!({
                "domain": DOMAIN_NAME,
                "table": RUNS_TABLE,
                "key": run_id,
                "value": report.to_value(),
            }),
        )
    }

    fn delete_run(&self, run_id: &str) -> Result<(), String> {
        self.storage_ok(
            storage_domain::METHOD_DELETE_RECORD,
            &json!({
                "domain": DOMAIN_NAME,
                "table": RUNS_TABLE,
                "key": run_id,
            }),
        )
    }

    fn agent_status(&self, session: &str) -> Option<String> {
        if !self.live(session).unwrap_or(false) {
            return None;
        }
        let reply = self
            .call_unwrapped(
                agent::SERVICE_NAME,
                agent::METHOD_STATUS,
                &json!({ "sessionId": session }),
            )
            .ok()?;
        reply
            .get("status")
            .and_then(Value::as_str)
            .map(str::to_owned)
    }

    fn resolve_agent(&self, session: &str) -> Result<(), ResolveError> {
        if self.live(session).unwrap_or(false) {
            return Ok(());
        }
        let header = match self.persisted_header(session) {
            Ok(Some(header)) => header,
            Ok(None) => {
                return Err(ResolveError::NotFound(format!(
                    "session \"{session}\" not found"
                )));
            }
            Err(error) => return Err(ResolveError::Uncoded(error)),
        };
        if header.get("origin").and_then(Value::as_str) == Some("subagent") {
            return Err(ResolveError::Coded {
                code: "session/agent-busy".to_owned(),
                message: format!("session \"{session}\" is owned by subagent routing"),
            });
        }
        let mut resume = json!({ "sessionId": session });
        if let Ok(request_header) = self.call_unwrapped(
            session_persistence::SERVICE_NAME,
            session_persistence::METHOD_PERSISTED_REQUEST_HEADER,
            &json!({ "id": session }),
        ) {
            let config = request_header
                .pointer("/header/config")
                .unwrap_or(&Value::Null);
            if let Some(provider) = config.get("provider").and_then(Value::as_str) {
                resume["provider"] = json!(provider);
            }
            if let Some(model) = config.get("model").and_then(Value::as_str) {
                resume["model"] = json!(model);
            }
            if let Some(effort) = config.get("reasoningEffort").and_then(Value::as_str) {
                resume["reasoningEffort"] = json!(effort);
            }
        }
        match self.call_unwrapped(agent::SERVICE_NAME, agent::METHOD_RESUME, &resume) {
            Ok(_) => Ok(()),
            Err(message) => Err(classify_resume_refusal(message)),
        }
    }

    fn turn_state(&self, session: &str) -> Result<TurnState, String> {
        let mut require = |method: u32, payload: &[u8]| {
            self.link
                .require(session_persistence::SERVICE_NAME, method, payload)
        };
        let live = fr_wire::session_read::read_live_log_filtered(
            session,
            TURN_STATE_EVENT_TYPES,
            &mut require,
        )
        .map_err(|error| error_text(&error))?;
        let log = match live {
            Some(log) => log,
            None => fr_wire::session_read::read_cold_log_filtered(
                session,
                TURN_STATE_EVENT_TYPES,
                &mut require,
            )
            .map_err(|error| error_text(&error))?
            .ok_or_else(|| format!("session \"{session}\" has no readable log"))?,
        };
        Ok(fold_turn_events(TurnState::none(), &log.events))
    }

    fn session_title(&self, session: &str) -> Option<String> {
        let reply = self
            .call_unwrapped(
                session_title::SERVICE_NAME,
                session_title::METHOD_GET,
                &json!({ "id": session }),
            )
            .ok()?;
        reply
            .pointer("/snapshot/title")
            .and_then(Value::as_str)
            .map(str::to_owned)
    }

    fn is_subagent(&self, session: &str) -> Result<bool, String> {
        let header = match self.live_header(session)? {
            Some(header) => Some(header),
            None => self.persisted_header(session)?,
        };
        Ok(header
            .and_then(|header| {
                header
                    .get("origin")
                    .and_then(Value::as_str)
                    .map(str::to_owned)
            })
            .as_deref()
            == Some("subagent"))
    }

    fn followup(&self, session: &str, message: &Value) -> Result<(), String> {
        self.call_unwrapped(
            agent::SERVICE_NAME,
            agent::METHOD_FOLLOWUP,
            &json!({ "sessionId": session, "message": message }),
        )
        .map(|_| ())
    }

    fn flush(&self, session: &str) -> Result<bool, String> {
        let reply = self.call_unwrapped(
            session_persistence::SERVICE_NAME,
            session_persistence::METHOD_SESSION_FLUSH,
            &json!({ "id": session }),
        )?;
        Ok(reply.get("participated").and_then(Value::as_bool) == Some(true))
    }

    fn warn(&self, message: &str) {
        eprintln!("fr: {message}");
    }

    fn now_ms(&self) -> i64 {
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |duration| {
                i64::try_from(duration.as_millis()).unwrap_or(i64::MAX)
            })
    }
}

/// Reads the startup `session_auto_resume` domain snapshot and validates it
/// against the record schemas (the two-phase open's consumer leg).
///
/// # Errors
///
/// Returns the validation refusal text; the caller refuses the prepared open.
pub fn decode_domain_snapshot(snapshot: &Value) -> Result<crate::driver::LoadedState, String> {
    let records = snapshot
        .get("records")
        .and_then(Value::as_object)
        .ok_or_else(|| "session_auto_resume snapshot carries no records".to_owned())?;
    let running = records
        .get(RUNNING_TABLE)
        .and_then(Value::as_object)
        .ok_or_else(|| "session_auto_resume snapshot carries no running table".to_owned())?;
    let runs = records
        .get(RUNS_TABLE)
        .and_then(Value::as_object)
        .ok_or_else(|| "session_auto_resume snapshot carries no runs table".to_owned())?;
    let mut markers = Vec::with_capacity(running.len());
    for (key, value) in running {
        let marker = RunningMarker::from_value(value)
            .map_err(|error| format!("stored running marker \"{key}\" is invalid: {error}"))?;
        markers.push((key.clone(), marker));
    }
    let mut reports = Vec::with_capacity(runs.len());
    for (key, value) in runs {
        let report = RunReport::from_value(value)
            .map_err(|error| format!("stored run report \"{key}\" is invalid: {error}"))?;
        reports.push((key.clone(), report));
    }
    let settled = match snapshot.get("global") {
        None | Some(Value::Null) => true,
        Some(global) => {
            let object = global
                .as_object()
                .ok_or_else(|| "session_auto_resume global state is not an object".to_owned())?;
            if object.len() != 1 {
                return Err("session_auto_resume global state carries unknown keys".to_owned());
            }
            object
                .get("settled")
                .and_then(Value::as_bool)
                .ok_or_else(|| "session_auto_resume global settled must be boolean".to_owned())?
        }
    };
    Ok(crate::driver::LoadedState {
        settled,
        markers,
        runs: reports,
    })
}

/// Decodes the startup config bytes into the validated plugin config (the
/// activation-side re-validation runs on the same schema).
///
/// # Errors
///
/// Returns the schema or field validation refusal.
pub fn decode_config(bytes: &[u8]) -> Result<Config, String> {
    let value: Value = serde_json::from_slice(bytes)
        .map_err(|error| format!("fr-session-auto-resume config decode failed: {error}"))?;
    fr_schema::validate_plugin_config(CONFIG_PLUGIN_NAME, &value)?;
    Config::from_value(&value)
}
