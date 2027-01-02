// Rust guideline compliant 2026-12-29
//! The C-ABI dylib plugin shell for `fr-schedule`: the Host-wide
//! schedule domain's activation, the nine management method selectors,
//! and the `agent/status` listener that releases execution slots.

use dougong_abi::{
    ABI_VERSION, HostExports, PluginExports, STATUS_CAPACITY, STATUS_FAILED, STATUS_OK, write_out,
};
use fr_host_link::HostLink;
use serde_json::{Value, json};
use std::io::Write as _;
use std::sync::{Arc, Mutex};

use fr_wire::services::{
    agent, agent_default_model, agent_presets, schedule as schedule_wire, session_persistence,
    session_projections, session_title, workspace,
};

mod archive_events;

use crate::domain::ScheduleLogError;
use crate::runtime::RuntimeSignal;
use crate::service::{
    COMPATIBLE_DOMAIN_VERSIONS, DOMAIN_NAME, DOMAIN_TABLE, DOMAIN_VERSION, ScheduleSeams,
    ScheduleTask, Schedules, WorkspaceInfo,
};

/// The dylib artifact's plugin name.
pub const PLUGIN_NAME: &str = "fr-schedule";

/// Every service this artifact provides.
pub const PROVIDED_SERVICES: &[&str] = &[schedule_wire::SERVICE_NAME];

/// Every service this artifact injects (descriptor static edges).
///
/// The dsh `ScheduleService.inject` counterparts: `storageDomain`,
/// `agents`, `sessions`, and `sessionPersistence`; `builtin-tools` is
/// the D31 grant target for the four forwarded schedule tools. The
/// remaining faces (`agentPresets`, `agent-default-model`, `workspace`,
/// `session-title`) ride lazy requires: the schedule plugin must mount
/// where those faces exist without parking the web/tui boot on a
/// reverse static edge.
pub const INJECTED_SERVICES: &[&str] = &[
    "storage-domain",
    "agent",
    "session-persistence",
    "builtin-tools",
];

/// Local listen id for `agent/status`.
const EVENT_AGENT_STATUS: u32 = 1;
/// Local listen id for `workspace/session-activity`.
const EVENT_ARCHIVE_ACTIVITY: u32 = 2;
/// Local listen id for `workspace/session-stop`.
const EVENT_ARCHIVE_STOP: u32 = 3;

/// The schedule domain's wire seams.
struct WireScheduleSeams {
    link: HostLink,
}

impl std::fmt::Debug for WireScheduleSeams {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("WireScheduleSeams").finish_non_exhaustive()
    }
}

impl WireScheduleSeams {
    /// Encodes one request and discards the reply.
    fn require_ok(&self, service: &str, method: u32, payload: &Value) -> Result<(), String> {
        let bytes = serde_json::to_vec(payload)
            .map_err(|error| format!("{service} request encode failed: {error}"))?;
        self.link.require(service, method, &bytes).map(|_| ())
    }

    /// Encodes one request and decodes its JSON reply.
    fn call(&self, service: &str, method: u32, payload: &Value) -> Result<Value, String> {
        let bytes = serde_json::to_vec(payload)
            .map_err(|error| format!("{service} request encode failed: {error}"))?;
        let reply = self.link.require(service, method, &bytes)?;
        serde_json::from_slice(&reply)
            .map_err(|error| format!("{service} reply decode failed: {error}"))
    }

    /// Reads the workspace baseline (absent registry answers `None`).
    fn baseline(&self) -> Result<Option<Value>, String> {
        match self.call(
            workspace::SERVICE_NAME,
            workspace::METHOD_BASELINE,
            &json!({}),
        ) {
            Ok(value) => Ok(Some(value)),
            Err(error) => {
                // A composition without the workspace registry has no
                // archived sessions and no workspace targets.
                if error.contains("not registered") || error.contains("no service") {
                    Ok(None)
                } else {
                    Err(error)
                }
            }
        }
    }

    /// One workspace projection from the baseline.
    fn workspace_from_baseline(baseline: &Value, workspace_id: &str) -> Option<WorkspaceInfo> {
        baseline
            .get("items")
            .and_then(Value::as_array)?
            .iter()
            .find(|item| item.get("workspaceId").and_then(Value::as_str) == Some(workspace_id))
            .and_then(Self::workspace_info)
    }

    /// Converts one baseline item into a workspace projection.
    fn workspace_info(item: &Value) -> Option<WorkspaceInfo> {
        Some(WorkspaceInfo {
            workspace_id: item.get("workspaceId")?.as_str()?.to_owned(),
            path: item.get("path")?.as_str()?.to_owned(),
            session_ids: item
                .get("sessionIds")
                .and_then(Value::as_array)
                .map(|ids| {
                    ids.iter()
                        .filter_map(Value::as_str)
                        .map(str::to_owned)
                        .collect()
                })
                .unwrap_or_default(),
        })
    }

    /// The header of a live or stored session (`None` when absent).
    fn session_header(&self, session: &str) -> Result<Option<Value>, String> {
        let live = self.call(
            agent::SERVICE_NAME,
            agent::METHOD_LIVE,
            &json!({ "sessionId": session }),
        )?;
        if live.get("live").and_then(Value::as_bool) == Some(true) {
            let reply = self.call(
                session_persistence::SERVICE_NAME,
                session_persistence::METHOD_SESSION_READ,
                &json!({
                    "id": session,
                    "includeEvents": false,
                    "includeSurface": false,
                }),
            )?;
            let header = reply.get("header").cloned().unwrap_or(Value::Null);
            return Ok(Some(if header.is_object() {
                header
            } else {
                json!({ "delegationDepth": 0 })
            }));
        }
        let reply = self.call(
            session_persistence::SERVICE_NAME,
            session_persistence::METHOD_PERSISTED_COLD_READ,
            &json!({ "id": session, "includeEvents": false }),
        )?;
        let header = reply
            .get("log")
            .and_then(|log| log.get("header"))
            .cloned()
            .unwrap_or(Value::Null);
        Ok(header.is_object().then_some(header))
    }

    /// The default preset id from the roster, when one is declared.
    fn default_preset(&self) -> Option<String> {
        let reply = self
            .call(
                agent_presets::SERVICE_NAME,
                agent_presets::METHOD_ROSTER,
                &json!({}),
            )
            .ok()?;
        reply
            .get("presets")
            .and_then(Value::as_array)?
            .iter()
            .find(|row| row.get("isDefault").and_then(Value::as_bool) == Some(true))
            .and_then(|row| row.get("id"))
            .and_then(Value::as_str)
            .map(str::to_owned)
    }
}

impl ScheduleSeams for WireScheduleSeams {
    fn table_entries(&self) -> Result<Vec<(String, Value)>, String> {
        let reply = self.link.require(
            fr_wire::services::storage_domain::SERVICE_NAME,
            fr_wire::services::storage_domain::METHOD_TABLE_ENTRIES,
            &serde_json::to_vec(&json!({
                "domain": DOMAIN_NAME,
                "table": DOMAIN_TABLE,
            }))
            .map_err(|error| format!("entries encode failed: {error}"))?,
        )?;
        let parsed: Value = serde_json::from_slice(&reply)
            .map_err(|error| format!("entries decode failed: {error}"))?;
        let mut rows = Vec::new();
        for entry in parsed
            .get("entries")
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default()
        {
            let key = entry
                .get("key")
                .and_then(Value::as_str)
                .ok_or_else(|| "entries reply carries a non-string key".to_owned())?
                .to_owned();
            let value = entry.get("value").cloned().unwrap_or(Value::Null);
            rows.push((key, value));
        }
        Ok(rows)
    }

    fn put_task(&self, id: &str, task: &Value) -> Result<(), String> {
        self.link.require(
            fr_wire::services::storage_domain::SERVICE_NAME,
            fr_wire::services::storage_domain::METHOD_PUT_RECORD,
            &serde_json::to_vec(&json!({
                "domain": DOMAIN_NAME,
                "table": DOMAIN_TABLE,
                "key": id,
                "value": task,
            }))
            .map_err(|error| format!("put encode failed: {error}"))?,
        )?;
        Ok(())
    }

    fn delete_task(&self, id: &str) -> Result<(), String> {
        self.link.require(
            fr_wire::services::storage_domain::SERVICE_NAME,
            fr_wire::services::storage_domain::METHOD_DELETE_RECORD,
            &serde_json::to_vec(&json!({
                "domain": DOMAIN_NAME,
                "table": DOMAIN_TABLE,
                "key": id,
            }))
            .map_err(|error| format!("delete encode failed: {error}"))?,
        )?;
        Ok(())
    }

    fn delete_tasks(&self, ids: &[String]) -> Result<usize, String> {
        let reply = self.link.require(
            fr_wire::services::storage_domain::SERVICE_NAME,
            fr_wire::services::storage_domain::METHOD_DELETE_RECORDS,
            &serde_json::to_vec(&json!({
                "domain": DOMAIN_NAME,
                "table": DOMAIN_TABLE,
                "keys": ids,
            }))
            .map_err(|error| format!("delete encode failed: {error}"))?,
        )?;
        let parsed: Value = serde_json::from_slice(&reply)
            .map_err(|error| format!("delete reply decode failed: {error}"))?;
        let deleted = parsed
            .get("deleted")
            .and_then(Value::as_u64)
            .ok_or_else(|| "delete reply carries no deleted count".to_owned())?;
        usize::try_from(deleted)
            .map_err(|_error| "delete reply count exceeds the platform size".to_owned())
    }

    fn emit_changed(&self) {
        if let Err(error) = self.link.emit_checked("schedule/changed", b"{}") {
            let _ = writeln!(
                std::io::stderr(),
                "schedule: schedule/changed emit failed: {error}"
            );
        }
    }

    fn session_depth(&self, session: &str) -> Result<Option<u32>, String> {
        let Some(header) = self.session_header(session)? else {
            return Ok(None);
        };
        let depth = header
            .get("delegationDepth")
            .and_then(Value::as_u64)
            .unwrap_or(0);
        Ok(Some(u32::try_from(depth).unwrap_or(u32::MAX)))
    }

    fn archived_session_ids(&self) -> Vec<String> {
        self.baseline()
            .ok()
            .flatten()
            .and_then(|baseline| baseline.get("archivedSessionIds").cloned())
            .and_then(|value| serde_json::from_value::<Vec<String>>(value).ok())
            .unwrap_or_default()
    }

    fn workspace(&self, workspace_id: &str) -> Option<WorkspaceInfo> {
        let baseline = self.baseline().ok().flatten()?;
        Self::workspace_from_baseline(&baseline, workspace_id)
    }

    fn workspace_by_main_directory(
        &self,
        directory: &str,
    ) -> Result<Option<WorkspaceInfo>, String> {
        let Some(baseline) = self.baseline()? else {
            return Ok(None);
        };
        let matches: Vec<WorkspaceInfo> = baseline
            .get("items")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .filter(|item| item.get("path").and_then(Value::as_str) == Some(directory))
            .filter_map(Self::workspace_info)
            .collect();
        Ok(if matches.len() == 1 {
            matches.into_iter().next()
        } else {
            None
        })
    }

    fn attach_session(&self, workspace_id: &str, session: &str) -> Result<(), String> {
        self.require_ok(
            workspace::SERVICE_NAME,
            workspace::METHOD_ATTACH_SESSION,
            &json!({ "workspaceId": workspace_id, "sessionId": session }),
        )
    }

    fn can_create_session(&self) -> bool {
        true
    }

    fn create_session(&self, session_id: &str, create: &Value) -> Result<(), String> {
        let workspace_id = create.get("workspaceId").and_then(Value::as_str);
        let cwd = if let Some(id) = workspace_id {
            self.workspace(id)
                .map(|workspace| workspace.path)
                .ok_or_else(|| format!("workspace \"{id}\" not found"))?
        } else {
            create.get("cwd").and_then(Value::as_str).map_or_else(
                || {
                    std::env::current_dir()
                        .ok()
                        .and_then(|path| path.to_str().map(str::to_owned))
                        .unwrap_or_else(|| "/".to_owned())
                },
                str::to_owned,
            )
        };
        let requested = create
            .get("agentPreset")
            .and_then(Value::as_str)
            .map(str::to_owned);
        let preset = if let Some(preset) = &requested {
            self.require_ok(
                agent_presets::SERVICE_NAME,
                agent_presets::METHOD_READ_DOCUMENT,
                &json!({ "agentPreset": preset }),
            )?;
            Some(preset.clone())
        } else {
            self.default_preset()
        };
        let mut request = json!({
            "sessionId": session_id,
            "cwd": cwd,
            "meta": { "cwd": cwd },
        });
        if let Some(preset) = &preset {
            request["meta"]["agentPreset"] = json!(preset);
        }
        if let Ok(selection) = self.call(
            agent_default_model::SERVICE_NAME,
            agent_default_model::METHOD_CURRENT_SELECTION,
            &json!({}),
        ) {
            for key in ["provider", "model", "reasoningEffort"] {
                if let Some(value) = selection.get(key) {
                    request[key] = value.clone();
                }
            }
        }
        self.require_ok(agent::SERVICE_NAME, agent::METHOD_CREATE, &request)?;
        if let Some(preset) = &preset {
            self.require_ok(
                agent_presets::SERVICE_NAME,
                agent_presets::METHOD_SELECT,
                &json!({ "agentId": session_id, "agentPreset": preset }),
            )?;
        }
        if let Some(id) = workspace_id {
            self.require_ok(
                workspace::SERVICE_NAME,
                workspace::METHOD_ATTACH_SESSION,
                &json!({ "workspaceId": id, "sessionId": session_id }),
            )?;
        }
        Ok(())
    }

    fn resolve_agent(&self, session: &str) -> Result<(), String> {
        let live = self.call(
            agent::SERVICE_NAME,
            agent::METHOD_LIVE,
            &json!({ "sessionId": session }),
        )?;
        if live.get("live").and_then(Value::as_bool) == Some(true) {
            return Ok(());
        }
        self.require_ok(
            agent::SERVICE_NAME,
            agent::METHOD_RESUME,
            &json!({ "sessionId": session }),
        )
    }

    fn agent_status(&self, session: &str) -> Option<String> {
        let live = self
            .call(
                agent::SERVICE_NAME,
                agent::METHOD_LIVE,
                &json!({ "sessionId": session }),
            )
            .ok()?;
        if live.get("live").and_then(Value::as_bool) != Some(true) {
            return None;
        }
        let reply = self
            .call(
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

    fn inbox_messages(&self, session: &str) -> Result<Vec<Value>, String> {
        let reply = self.call(
            session_projections::SERVICE_NAME,
            session_projections::METHOD_STATE_OF,
            &json!({ "id": session, "key": "inbox" }),
        )?;
        let state = reply.get("state").cloned().unwrap_or(Value::Null);
        let mut messages = Vec::new();
        for field in ["next-turn", "next-step"] {
            if let Some(items) = state.get(field).and_then(Value::as_array) {
                messages.extend(items.iter().cloned());
            }
        }
        Ok(messages)
    }

    fn remove_inbox_message(&self, session: &str, message_id: &str) -> Result<(), String> {
        self.require_ok(
            agent::SERVICE_NAME,
            agent::METHOD_INBOX_MUTATE,
            &json!({
                "sessionId": session,
                "itemId": message_id,
                "action": { "kind": "remove" },
            }),
        )
    }

    fn followup(&self, session: &str, message: &Value) -> Result<(), String> {
        self.require_ok(
            agent::SERVICE_NAME,
            agent::METHOD_FOLLOWUP,
            &json!({ "sessionId": session, "message": message }),
        )
    }

    fn inject(&self, session: &str, message: &Value) -> Result<(), String> {
        self.require_ok(
            agent::SERVICE_NAME,
            agent::METHOD_INJECT,
            &json!({ "sessionId": session, "message": message }),
        )
    }

    fn flush(&self, session: &str) -> Result<(), String> {
        self.require_ok(
            session_persistence::SERVICE_NAME,
            session_persistence::METHOD_SESSION_FLUSH,
            &json!({ "id": session }),
        )
    }

    fn session_has_title(&self, session: &str) -> Result<bool, String> {
        let reply = self.call(
            session_title::SERVICE_NAME,
            session_title::METHOD_GET,
            &json!({ "id": session }),
        )?;
        Ok(reply
            .get("snapshot")
            .is_some_and(|snapshot| !snapshot.is_null()))
    }

    fn session_title_rename(&self, session: &str, title: &str) -> Result<(), String> {
        self.require_ok(
            session_title::SERVICE_NAME,
            session_title::METHOD_RENAME,
            &json!({ "id": session, "title": title }),
        )
    }
}

/// Validates one stored task row (the open gate's decode arm).
fn validate_task_row(row: &Value) -> Result<ScheduleTask, ScheduleLogError> {
    ScheduleTask::from_value(row)
}

/// Opens the schedule storage domain over the two-phase protocol.
fn open_schedule_domain(link: &HostLink) -> Option<()> {
    let payload = serde_json::to_vec(&json!({
        "name": DOMAIN_NAME,
        "version": DOMAIN_VERSION,
        "compatibleVersions": COMPATIBLE_DOMAIN_VERSIONS,
        "tables": [DOMAIN_TABLE],
        "hasGlobal": false,
    }))
    .ok()?;
    let reply = link
        .require(
            fr_wire::services::storage_domain::SERVICE_NAME,
            fr_wire::services::storage_domain::METHOD_OPEN,
            &payload,
        )
        .ok()?;
    let snapshot: Value = serde_json::from_slice(&reply).ok()?;
    let rows = snapshot.pointer("/records/tasks")?.as_object()?.clone();
    let mut valid = true;
    for (key, row) in &rows {
        let task = validate_task_row(row).is_ok();
        let binding = row
            .get("record")
            .and_then(|record| record.get("id"))
            .and_then(Value::as_str)
            .is_some_and(|id| id == key);
        if !task || !binding {
            let _ = writeln!(
                std::io::stderr(),
                "schedule: stored task key \"{key}\" is not a valid row bound to its record id"
            );
            valid = false;
            break;
        }
    }
    let method = if valid {
        fr_wire::services::storage_domain::METHOD_COMMIT
    } else {
        fr_wire::services::storage_domain::METHOD_REFUSE
    };
    let settle = serde_json::to_vec(&json!({ "name": DOMAIN_NAME })).ok()?;
    if link
        .require(
            fr_wire::services::storage_domain::SERVICE_NAME,
            method,
            &settle,
        )
        .is_err()
    {
        return None;
    }
    valid.then_some(())
}

/// The deployment limits parsed from the activation config.
#[derive(Debug, Clone, Copy)]
struct ScheduleConfig {
    retention: (i64, i64),
    new_session_interval_seconds: i64,
}

impl Default for ScheduleConfig {
    fn default() -> Self {
        Self {
            retention: (
                crate::service::DEFAULT_DELIVERY_HISTORY_DAYS,
                crate::service::DEFAULT_DELIVERY_HISTORY_RECORDS,
            ),
            new_session_interval_seconds: crate::service::DEFAULT_NEW_SESSION_INTERVAL_SECONDS,
        }
    }
}

/// Reads one bounded integer config key.
fn bounded_integer(
    object: &serde_json::Map<String, Value>,
    key: &str,
    min: i64,
    max: i64,
    default: i64,
) -> Result<i64, String> {
    match object.get(key) {
        None | Some(Value::Null) => Ok(default),
        Some(value) => value
            .as_i64()
            .filter(|number| (min..=max).contains(number))
            .ok_or_else(|| format!("schedule config {key} must be an integer from {min} to {max}")),
    }
}

/// Parses the activation config document.
fn config_from(config_bytes: &[u8]) -> Result<ScheduleConfig, String> {
    let value: Value = if config_bytes.is_empty() {
        json!({})
    } else {
        serde_json::from_slice(config_bytes)
            .map_err(|error| format!("schedule config must be JSON: {error}"))?
    };
    let value = if value.is_null() { json!({}) } else { value };
    let object = value
        .as_object()
        .ok_or_else(|| "schedule config must be an object".to_owned())?;
    let days = bounded_integer(object, "delivery-history-days", 1, 3_650, 30)?;
    let records = bounded_integer(object, "delivery-history-records", 1, 10_000, 200)?;
    let interval = bounded_integer(
        object,
        "new-session-interval-seconds",
        crate::service::DEFAULT_NEW_SESSION_INTERVAL_SECONDS,
        crate::service::MAX_NEW_SESSION_INTERVAL_SECONDS,
        crate::service::DEFAULT_NEW_SESSION_INTERVAL_SECONDS,
    )?;
    Ok(ScheduleConfig {
        retention: (days, records),
        new_session_interval_seconds: interval,
    })
}

/// The shell state: the copied vtable plus the per-activation service.
#[derive(Debug)]
pub struct ShellState {
    /// One copied host vtable (kept for the slice implementations).
    pub host: Option<HostExports>,
    /// The activation's management service (the dispatch faces read it).
    schedules: Option<Arc<Schedules>>,
    /// The delivery runtime's recompute signal (teardown stops it).
    signal: Option<Arc<RuntimeSignal>>,
    /// The runtime thread handle (teardown joins it).
    worker: Option<std::thread::JoinHandle<()>>,
    /// The copied vtable the domain close drives at teardown.
    link: Option<HostLink>,
    /// The schedule family's activity computed for the in-flight
    /// `workspace/session-activity` waterfall continuation.
    archive_pending: Mutex<Option<Vec<Value>>>,
}

/// The static descriptor the loader consumes.
fn descriptor_json() -> String {
    json!({
        "name": PLUGIN_NAME,
        "version": env!("CARGO_PKG_VERSION"),
        "provide": PROVIDED_SERVICES,
        "inject": INJECTED_SERVICES,
        "listen": {
            "agent/status": EVENT_AGENT_STATUS,
            "workspace/session-activity": EVENT_ARCHIVE_ACTIVITY,
            "workspace/session-stop": EVENT_ARCHIVE_STOP,
        },
    })
    .to_string()
}

/// Builds the service over the wire seams and opens the domain.
fn build_schedules(
    link: HostLink,
    config: ScheduleConfig,
) -> Option<(Arc<Schedules>, Arc<RuntimeSignal>)> {
    open_schedule_domain(&link)?;
    let schedules = Arc::new(Schedules::with_clock_and_limits(
        Box::new(WireScheduleSeams { link }),
        config.retention,
        config.new_session_interval_seconds,
        Box::new(|| {
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map_or(0, |duration| {
                    i64::try_from(duration.as_millis()).unwrap_or(i64::MAX)
                })
        }),
    ));
    let signal = Arc::new(RuntimeSignal::default());
    schedules.bind_signal(Arc::clone(&signal));
    Some((schedules, signal))
}

/// Serves one `'schedule'` call.
///
/// # Errors
///
/// The dispatch refusal (unknown method, malformed payload, or the
/// service's own error text).
pub fn serve_schedule(state: &ShellState, method: u32, payload: &[u8]) -> Result<Vec<u8>, String> {
    let Some(schedules) = state.schedules.as_ref() else {
        return Err("schedule service is not started yet (activation failed)".to_owned());
    };
    let request: Value = if payload.is_empty() {
        json!({})
    } else {
        serde_json::from_slice(payload).map_err(|error| format!("payload must be JSON: {error}"))?
    };
    let actor = request
        .get("actorSessionId")
        .and_then(Value::as_str)
        .map(str::to_owned);
    let reply = match method {
        schedule_wire::METHOD_DESCRIBE => json!({
            "plugin": PLUGIN_NAME,
            "service": schedule_wire::SERVICE_NAME,
            "abiVersion": ABI_VERSION,
        }),
        schedule_wire::METHOD_CREATE => {
            let body = request.get("request").cloned().unwrap_or(Value::Null);
            match schedules.create(&body, actor.as_deref()) {
                Ok(entry) => entry,
                Err(error) => error.to_error_value(),
            }
        }
        schedule_wire::METHOD_LIST => {
            let body = request.get("request").cloned().unwrap_or(json!({}));
            match schedules.list(&body) {
                Ok(page) => page,
                Err(error) => error.to_error_value(),
            }
        }
        schedule_wire::METHOD_CATALOG => match schedules.catalog() {
            Ok(entries) => json!({ "entries": entries }),
            Err(error) => json!({ "code": "internal_error", "message": error.0 }),
        },
        schedule_wire::METHOD_VIEW => {
            let id = require_str(&request, "id")?;
            match schedules.view(&id) {
                Ok(entry) => entry,
                Err(error) => json!({ "code": "internal_error", "message": error.0 }),
            }
        }
        schedule_wire::METHOD_HISTORY => match schedules.history(&request) {
            Ok(page) => page,
            Err(error) => error.to_error_value(),
        },
        schedule_wire::METHOD_EDIT => {
            let body = request.get("request").cloned().unwrap_or(Value::Null);
            match schedules.edit(&body, actor.as_deref()) {
                Ok(result) => result,
                Err(error) => error.to_error_value(),
            }
        }
        schedule_wire::METHOD_DELETE_INACTIVE => match schedules.delete_inactive() {
            Ok(result) => result,
            Err(error) => error.to_error_value(),
        },
        schedule_wire::METHOD_RUN => {
            let id = require_str(&request, "id")?;
            match crate::runtime::run_now(schedules, &id) {
                Ok(Some((task, true))) => schedules.entry(&task),
                Ok(Some((_, false))) => {
                    json!({ "id": id, "code": "schedule_execution_pending" })
                }
                Ok(None) => json!({ "id": id, "code": "schedule_not_found" }),
                Err(error) => error.to_error_value(),
            }
        }
        schedule_wire::METHOD_DELIVERY_LIMITS => schedules.delivery_limits(),
        other => return Err(format!("unknown {PLUGIN_NAME} method {other}")),
    };
    serde_json::to_vec(&reply).map_err(|error| format!("reply encode failed: {error}"))
}

/// Reads one non-empty string field.
fn require_str(request: &Value, name: &str) -> Result<String, String> {
    request
        .get(name)
        .and_then(Value::as_str)
        .filter(|value| !value.is_empty())
        .map(str::to_owned)
        .ok_or_else(|| format!("{name} must be a non-empty string"))
}

/// Dispatches one inbound method call.
///
/// # Errors
///
/// Returns the failure the host surfaces as `STATUS_FAILED`.
pub fn dispatch(state: &ShellState, method: u32, payload: &[u8]) -> Result<Vec<u8>, String> {
    serve_schedule(state, method, payload)
}

unsafe extern "C" fn plugin_name(out: *mut u8, cap: usize, len: *mut usize) -> i32 {
    // SAFETY: the host guarantees a `cap`-sized out-buffer and a writable
    // `len` slot (export-table contract).
    if unsafe { write_out(PLUGIN_NAME.as_bytes(), out, cap, len) } {
        STATUS_OK
    } else {
        STATUS_CAPACITY
    }
}

unsafe extern "C" fn descriptor(out: *mut u8, cap: usize, len: *mut usize) -> i32 {
    let text = descriptor_json();
    // SAFETY: same host buffer contract as `plugin_name`.
    if unsafe { write_out(text.as_bytes(), out, cap, len) } {
        STATUS_OK
    } else {
        STATUS_CAPACITY
    }
}

unsafe extern "C" fn setup(
    host: *const HostExports,
    config: *const u8,
    config_len: usize,
) -> *mut std::os::raw::c_void {
    let copied = if host.is_null() {
        None
    } else {
        // SAFETY: the vtable contract guarantees validity for this call;
        // copying by value is the sanctioned pattern (dylib-plugin.md).
        Some(unsafe { *host })
    };
    let Some(host_value) = copied else {
        let _ = writeln!(
            std::io::stderr(),
            "{PLUGIN_NAME}: activation declined (null host vtable)"
        );
        return std::ptr::null_mut();
    };
    let config_bytes: &[u8] = if config_len == 0 || config.is_null() {
        &[]
    } else {
        // SAFETY: the host contract delivers `config_len` readable bytes.
        unsafe { fr_host_link::read_host_slice(config, config_len) }
    };
    let config = match config_from(config_bytes) {
        Ok(config) => config,
        Err(error) => {
            let _ = writeln!(
                std::io::stderr(),
                "{PLUGIN_NAME}: activation declined (invalid config: {error})"
            );
            return std::ptr::null_mut();
        }
    };
    let link = HostLink::new(host_value);
    let Some((schedules, signal)) = build_schedules(link, config) else {
        let _ = writeln!(
            std::io::stderr(),
            "{PLUGIN_NAME}: activation declined (domain open failed)"
        );
        return std::ptr::null_mut();
    };
    if let Err(error) = link.grant(
        fr_wire::services::builtin::SERVICE_NAME,
        schedule_wire::SERVICE_NAME,
    ) {
        let _ = writeln!(
            std::io::stderr(),
            "{PLUGIN_NAME}: activation declined (builtin-tools grant failed: {error})"
        );
        close_schedule_domain(&link);
        return std::ptr::null_mut();
    }
    // Push the effective new-target spacing so the `schedule_create`
    // `target` description names the configured interval (dsh reads
    // `ctx.schedule.deliveryLimits()` at tool registration).
    match serde_json::to_vec(&schedules.delivery_limits()) {
        Ok(payload) => {
            if let Err(error) = link.require(
                fr_wire::services::builtin::SERVICE_NAME,
                fr_wire::services::builtin::METHOD_SCHEDULE_LIMITS,
                &payload,
            ) {
                let _ = writeln!(
                    std::io::stderr(),
                    "{PLUGIN_NAME}: schedule_create description refresh failed: {error}"
                );
            }
        }
        Err(error) => {
            let _ = writeln!(
                std::io::stderr(),
                "{PLUGIN_NAME}: schedule_create description refresh encode failed: {error}"
            );
        }
    }
    let worker = crate::runtime::spawn(Arc::clone(&schedules), Arc::clone(&signal));
    let state = Box::new(ShellState {
        host: copied,
        schedules: Some(schedules),
        signal: Some(signal),
        worker: Some(worker),
        link: Some(link),
        archive_pending: Mutex::new(None),
    });
    Box::into_raw(state).cast::<std::ffi::c_void>()
}

unsafe extern "C" fn call(
    handle: *mut std::os::raw::c_void,
    method: u32,
    in_data: *const u8,
    in_len: usize,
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
        // SAFETY: `in_len` is nonzero and `in_data` non-null here, valid
        // for `in_len` readable bytes per the host contract.
        unsafe { fr_host_link::read_host_slice(in_data, in_len) }
    };
    // SAFETY: the handle was produced by `setup` and is valid until the
    // matching `teardown`; the host serializes calls per the
    // export-table contract.
    let state = unsafe { &*(handle.cast::<ShellState>()) };
    let reply = match dispatch(state, method, payload) {
        Ok(reply) => reply,
        Err(text) => {
            let body = json!({ "error": text }).to_string();
            // SAFETY: host buffer contract.
            let _ = unsafe { write_out(body.as_bytes(), out, cap, out_len) };
            return STATUS_FAILED;
        }
    };
    // SAFETY: host buffer contract.
    if unsafe { write_out(&reply, out, cap, out_len) } {
        STATUS_OK
    } else {
        STATUS_CAPACITY
    }
}

unsafe extern "C" fn on_event(
    handle: *mut std::os::raw::c_void,
    event: u32,
    _mode: u32,
    in_data: *const u8,
    in_len: usize,
    next_available: u32,
    out: *mut u8,
    cap: usize,
    out_len: *mut usize,
) -> i32 {
    if handle.is_null() {
        return STATUS_FAILED;
    }
    // SAFETY: the handle was produced by `setup` and stays valid until
    // the matching `teardown`; the host serializes calls.
    let state = unsafe { &*(handle.cast::<ShellState>()) };
    let bytes: &[u8] = if in_len == 0 || in_data.is_null() {
        &[]
    } else {
        // SAFETY: the host delivers `in_data` valid for `in_len` bytes.
        unsafe { fr_host_link::read_host_slice(in_data, in_len) }
    };
    match event {
        EVENT_AGENT_STATUS => {
            if let Some(schedules) = state.schedules.as_ref()
                && let Ok(payload) = serde_json::from_slice::<Value>(bytes)
            {
                let session = payload
                    .get("sessionId")
                    .and_then(Value::as_str)
                    .unwrap_or("");
                let status = payload.get("status").and_then(Value::as_str).unwrap_or("");
                if status == "idle" && !session.is_empty() {
                    schedules.release_idle_session(session);
                }
            }
            // SAFETY: host buffer contract.
            let _ = unsafe { write_out(br#"{"observed":true}"#, out, cap, out_len) };
            STATUS_OK
        }
        EVENT_ARCHIVE_ACTIVITY => {
            // SAFETY: host buffer contract for `out`/`cap`/`out_len`.
            unsafe {
                archive_events::on_activity_event(state, bytes, next_available, out, cap, out_len)
            }
        }
        EVENT_ARCHIVE_STOP => {
            // SAFETY: host buffer contract for `out`/`cap`/`out_len`.
            unsafe { archive_events::on_stop_event(state, bytes, out, cap, out_len) }
        }
        _ => STATUS_FAILED,
    }
}

unsafe extern "C" fn on_next(
    handle: *mut std::os::raw::c_void,
    event: u32,
    chain_status: i32,
    data: *const u8,
    len: usize,
    out: *mut u8,
    cap: usize,
    out_len: *mut usize,
) -> i32 {
    if handle.is_null() || event != EVENT_ARCHIVE_ACTIVITY {
        return STATUS_FAILED;
    }
    // SAFETY: the handle was produced by `setup` and stays valid until
    // the matching `teardown`; the host serializes calls.
    let state = unsafe { &*(handle.cast::<ShellState>()) };
    // SAFETY: host buffer contract for `out`/`cap`/`out_len`.
    unsafe { archive_events::on_activity_next(state, chain_status, data, len, out, cap, out_len) }
}

unsafe extern "C" fn teardown(handle: *mut std::os::raw::c_void) {
    if handle.is_null() {
        return;
    }
    // SAFETY: the handle was produced by `setup` and torn down exactly once.
    let mut state = unsafe { Box::from_raw(handle.cast::<ShellState>()) };
    if let Some(signal) = &state.signal {
        signal.shutdown();
    }
    if let Some(worker) = state.worker.take() {
        let _ = worker.join();
    }
    if let (Some(link), Some(_)) = (&state.link, &state.schedules) {
        close_schedule_domain(link);
    }
    drop(state);
}

/// Closes the schedule storage domain (teardown and failed-grant rollback).
fn close_schedule_domain(link: &HostLink) {
    let Ok(payload) = serde_json::to_vec(&json!({ "domain": DOMAIN_NAME })) else {
        return;
    };
    let _ = link.require(
        fr_wire::services::storage_domain::SERVICE_NAME,
        fr_wire::services::storage_domain::METHOD_CLOSE,
        &payload,
    );
}

/// Export table for the `fr-schedule` dylib artifact.
#[unsafe(no_mangle)]
pub static DOUGONG_PLUGIN_EXPORTS: PluginExports = PluginExports {
    abi_version: ABI_VERSION,
    name: plugin_name,
    descriptor,
    setup,
    call,
    on_event,
    on_next,
    teardown,
};

#[cfg(test)]
mod tests {
    use super::{INJECTED_SERVICES, PLUGIN_NAME, PROVIDED_SERVICES, config_from, descriptor_json};
    use crate::service::ScheduleSeams as _;

    #[test]
    fn the_descriptor_names_the_schedule_face_and_the_edges() {
        let value: serde_json::Value =
            serde_json::from_str(&descriptor_json()).expect("descriptor json");
        assert_eq!(value["name"], serde_json::json!(PLUGIN_NAME));
        assert_eq!(value["provide"], serde_json::json!(PROVIDED_SERVICES));
        assert_eq!(value["inject"], serde_json::json!(INJECTED_SERVICES));
        assert_eq!(
            value["listen"],
            serde_json::json!({
                "agent/status": 1,
                "workspace/session-activity": 2,
                "workspace/session-stop": 3
            })
        );
        assert_eq!(PROVIDED_SERVICES, &["schedule"]);
        assert_eq!(
            INJECTED_SERVICES,
            &[
                "storage-domain",
                "agent",
                "session-persistence",
                "builtin-tools"
            ]
        );
    }

    #[test]
    fn config_reads_the_kebab_limits_and_refuses_out_of_range() {
        let config = config_from(
            br#"{"delivery-history-days": 7, "delivery-history-records": 50, "new-session-interval-seconds": 120}"#,
        )
        .expect("valid config");
        assert_eq!(config.retention, (7, 50));
        assert_eq!(config.new_session_interval_seconds, 120);
        let defaults = config_from(b"").expect("empty config");
        assert_eq!(defaults.retention, (30, 200));
        assert_eq!(defaults.new_session_interval_seconds, 60);
        config_from(br#"{"new-session-interval-seconds": 59}"#).unwrap_err();
        config_from(br#"{"delivery-history-days": 0}"#).unwrap_err();
    }

    #[test]
    fn wire_delete_tasks_uses_the_storage_domain_batch_delete() {
        use std::sync::Mutex;
        static RECORDED: Mutex<Vec<(String, u32, serde_json::Value)>> = Mutex::new(Vec::new());
        extern "C" fn require(
            _host: *mut std::os::raw::c_void,
            service: *const u8,
            service_len: usize,
            method: u32,
            in_data: *const u8,
            in_len: usize,
            out_buf: *mut u8,
            cap: usize,
            out_len: *mut usize,
        ) -> i32 {
            // SAFETY: the host passes valid buffers for their lengths.
            let service = unsafe {
                std::str::from_utf8_unchecked(fr_host_link::read_host_slice(service, service_len))
            }
            .to_owned();
            let payload: serde_json::Value = if in_len == 0 || in_data.is_null() {
                serde_json::Value::Null
            } else {
                // SAFETY: nonzero length with a valid pointer.
                serde_json::from_slice(unsafe { fr_host_link::read_host_slice(in_data, in_len) })
                    .unwrap_or(serde_json::Value::Null)
            };
            RECORDED
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .push((service, method, payload));
            let reply = serde_json::json!({ "deleted": 2 }).to_string();
            if reply.len() > cap {
                return 1;
            }
            // SAFETY: capacity was checked; the lengths are the host contract.
            unsafe {
                std::ptr::copy_nonoverlapping(reply.as_ptr(), out_buf, reply.len());
                *out_len = reply.len();
            }
            0
        }
        RECORDED
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clear();
        let host = dougong_abi::HostExports {
            host_handle: std::ptr::null_mut(),
            require,
            ..fr_wire::vtable::inert_host_exports()
        };
        let seams = super::WireScheduleSeams {
            link: fr_host_link::HostLink::new(host),
        };
        let removed = seams
            .delete_tasks(&["a".to_owned(), "b".to_owned()])
            .expect("batch delete");
        assert_eq!(removed, 2);
        let recorded = RECORDED
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone();
        assert_eq!(recorded.len(), 1, "{recorded:?}");
        assert_eq!(recorded[0].0, "storage-domain");
        assert_eq!(
            recorded[0].1,
            fr_wire::services::storage_domain::METHOD_DELETE_RECORDS
        );
        assert_eq!(recorded[0].2["keys"], serde_json::json!(["a", "b"]));
    }

    #[test]
    fn wire_delete_tasks_rejects_a_malformed_batch_reply() {
        extern "C" fn require(
            _host: *mut std::os::raw::c_void,
            _service: *const u8,
            _service_len: usize,
            _method: u32,
            _in_data: *const u8,
            _in_len: usize,
            out_buf: *mut u8,
            cap: usize,
            out_len: *mut usize,
        ) -> i32 {
            let reply = serde_json::json!({ "ok": true }).to_string();
            if reply.len() > cap {
                return 1;
            }
            // SAFETY: capacity was checked; the lengths are the host contract.
            unsafe {
                std::ptr::copy_nonoverlapping(reply.as_ptr(), out_buf, reply.len());
                *out_len = reply.len();
            }
            0
        }
        let host = dougong_abi::HostExports {
            host_handle: std::ptr::null_mut(),
            require,
            ..fr_wire::vtable::inert_host_exports()
        };
        let seams = super::WireScheduleSeams {
            link: fr_host_link::HostLink::new(host),
        };
        let error = seams
            .delete_tasks(&["a".to_owned()])
            .expect_err("malformed reply refuses");
        assert!(error.contains("deleted count"), "{error}");
    }
}
