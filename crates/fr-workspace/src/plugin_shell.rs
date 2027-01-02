// Rust guideline compliant 2026-11-26
//! The C-ABI dylib plugin shell for `fr-workspace` (appendix v3 §8.5/
//! §9.1): the workspace registry activation plus the two service
//! dispatch faces.
//!
//! Activation sequence (every refusal declines fail-closed): the
//! copied host vtable → the two-phase storage open (the prepared
//! snapshot validates against the record/state shapes, `COMMIT` or
//! `REFUSE`) → the registry start (pending-mutation recovery,
//! validation, the one-time bootstrap, the header index) → the
//! registry publishes in-process behind the dispatch faces.
//!
//! The `domain/changed` listener rebuilds nothing: the registry's own
//! write paths queue the follow frames directly (the frames are the
//! delivery channel); the bus event stays advisory for future
//! out-of-process observers. The follow poll face
//! (`METHOD_FOLLOW_POLL`) drains the queue for the adapter-poll tail.

use dougong_abi::{
    ABI_VERSION, HostExports, MODE_PARALLEL, MODE_WATERFALL, PluginExports, STATUS_CAPACITY,
    STATUS_FAILED, STATUS_OK, write_out,
};
use fr_host_link::HostLink;
use serde_json::{Value, json};
use std::io::Write as _;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{SyncSender, sync_channel};

use crate::domain::{
    COMPATIBLE_VERSIONS, DOMAIN_NAME, DOMAIN_TABLE, DOMAIN_VERSION, ENVIRONMENTS_TABLE,
    EnvironmentRecord, StoredWorkspaceRecord, WorkspaceDomainState,
};
use crate::registry::WorkspaceRegistry;
use crate::seams::{
    ArchiveAdmission, ChangePublisher, Clock, PathResolver, SessionHeaderRow, SessionHeaders,
    WorkspaceStorage,
};
use fr_wire::services::{workspace as workspace_wire, workspace_files as files_wire};

/// The dylib artifact's plugin name.
pub const PLUGIN_NAME: &str = "fr-workspace";

/// Every service this artifact provides.
pub const PROVIDED_SERVICES: &[&str] = &["workspace", "workspaceFiles"];

/// Every service this artifact injects (descriptor static edges).
///
/// The appendix §9.1 row's `fs` (the path canon and the file face) plus
/// `session-query` (the stored-header reads) and `storage-domain` (the
/// durable registry state; the dsh `WorkspaceRegistry.inject` carries
/// `storageDomain` verbatim).
pub const INJECTED_SERVICES: &[&str] = &[
    "fs",
    "session-query",
    "session-persistence",
    "storage-domain",
];

/// Method selector: face metadata echo.
pub const METHOD_DESCRIBE: u32 = workspace_wire::METHOD_DESCRIBE;

/// Opens the workspace storage domain over the two-phase protocol: the
/// prepared snapshot's rows decode against the record schema and the
/// global state against the state shape, and the validated open
/// commits (a refusal declines the activation fail-closed — the dsh
/// constructor throw, carried by the activation decline).
fn open_workspace_domain(link: &HostLink) -> Result<(), String> {
    let payload = serde_json::to_vec(&json!({
        "name": DOMAIN_NAME,
        "version": DOMAIN_VERSION,
        "compatibleVersions": COMPATIBLE_VERSIONS,
        "tables": [DOMAIN_TABLE, ENVIRONMENTS_TABLE],
        "hasGlobal": true,
    }))
    .map_err(|error| format!("open encode failed: {error}"))?;
    let reply = link.require(
        fr_wire::services::storage_domain::SERVICE_NAME,
        fr_wire::services::storage_domain::METHOD_OPEN,
        &payload,
    )?;
    let snapshot: Value = serde_json::from_slice(&reply)
        .map_err(|error| format!("open snapshot decode failed: {error}"))?;
    let mut valid = true;
    // The rows decode against the record schema; a malformed row
    // refuses.
    if let Some(rows) = snapshot
        .pointer("/records/workspaces")
        .and_then(Value::as_object)
    {
        for (key, row) in rows {
            if StoredWorkspaceRecord::from_value(row).is_err() {
                let _ = writeln!(
                    std::io::stderr(),
                    "workspace: stored workspace row \"{key}\" is not a valid record"
                );
                valid = false;
                break;
            }
        }
    } else {
        let _ = writeln!(
            std::io::stderr(),
            "workspace: the prepared snapshot carries no workspaces table"
        );
        valid = false;
    }
    if valid {
        if let Some(rows) = snapshot
            .pointer("/records/environments")
            .and_then(Value::as_object)
        {
            for (key, row) in rows {
                if EnvironmentRecord::from_value(row).is_err() {
                    let _ = writeln!(
                        std::io::stderr(),
                        "workspace: stored environment row \"{key}\" is not a valid record"
                    );
                    valid = false;
                    break;
                }
            }
        } else {
            let _ = writeln!(
                std::io::stderr(),
                "workspace: the prepared snapshot carries no environments table"
            );
            valid = false;
        }
    }
    // The global state decodes (a prepared open carries the stored
    // document; an empty medium answers the initial state).
    if valid {
        let global = snapshot.get("global").cloned().unwrap_or(Value::Null);
        if !global.is_null() && WorkspaceDomainState::from_value(&global).is_err() {
            let _ = writeln!(
                std::io::stderr(),
                "workspace: stored global state is malformed"
            );
            valid = false;
        }
    }
    let settle = serde_json::to_vec(&json!({ "name": DOMAIN_NAME }))
        .map_err(|error| format!("settle encode failed: {error}"))?;
    let method = if valid {
        fr_wire::services::storage_domain::METHOD_COMMIT
    } else {
        fr_wire::services::storage_domain::METHOD_REFUSE
    };
    link.require(
        fr_wire::services::storage_domain::SERVICE_NAME,
        method,
        &settle,
    )?;
    if valid {
        Ok(())
    } else {
        Err("workspace domain validation refused".to_owned())
    }
}

/// The storage seam over the wire (the dsh open domain's global +
/// table faces).
struct StorageWire {
    link: HostLink,
}

impl WorkspaceStorage for StorageWire {
    fn table_entries(&self) -> Result<Vec<(String, Value)>, String> {
        let payload = serde_json::to_vec(&json!({
            "domain": DOMAIN_NAME,
            "table": DOMAIN_TABLE,
        }))
        .map_err(|error| format!("entries encode failed: {error}"))?;
        let reply = self.link.require(
            fr_wire::services::storage_domain::SERVICE_NAME,
            fr_wire::services::storage_domain::METHOD_TABLE_ENTRIES,
            &payload,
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
            rows.push((key, entry.get("value").cloned().unwrap_or(Value::Null)));
        }
        Ok(rows)
    }

    fn put_record(&self, id: &str, record: &Value) -> Result<(), String> {
        let payload = serde_json::to_vec(&json!({
            "domain": DOMAIN_NAME,
            "table": DOMAIN_TABLE,
            "key": id,
            "value": record,
        }))
        .map_err(|error| format!("put encode failed: {error}"))?;
        self.link
            .require(
                fr_wire::services::storage_domain::SERVICE_NAME,
                fr_wire::services::storage_domain::METHOD_PUT_RECORD,
                &payload,
            )
            .map(|_| ())
    }

    fn delete_record(&self, id: &str) -> Result<bool, String> {
        let payload = serde_json::to_vec(&json!({
            "domain": DOMAIN_NAME,
            "table": DOMAIN_TABLE,
            "key": id,
        }))
        .map_err(|error| format!("delete encode failed: {error}"))?;
        let reply = self.link.require(
            fr_wire::services::storage_domain::SERVICE_NAME,
            fr_wire::services::storage_domain::METHOD_DELETE_RECORD,
            &payload,
        )?;
        let parsed: Value = serde_json::from_slice(&reply)
            .map_err(|error| format!("delete decode failed: {error}"))?;
        Ok(parsed
            .get("deleted")
            .and_then(Value::as_bool)
            .unwrap_or(false))
    }

    fn environment_entries(&self) -> Result<Vec<(String, Value)>, String> {
        let payload = serde_json::to_vec(&json!({
            "domain": DOMAIN_NAME,
            "table": ENVIRONMENTS_TABLE,
        }))
        .map_err(|error| format!("environment entries encode failed: {error}"))?;
        let reply = self.link.require(
            fr_wire::services::storage_domain::SERVICE_NAME,
            fr_wire::services::storage_domain::METHOD_TABLE_ENTRIES,
            &payload,
        )?;
        let parsed: Value = serde_json::from_slice(&reply)
            .map_err(|error| format!("environment entries decode failed: {error}"))?;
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
                .ok_or_else(|| "environment entries reply carries a non-string key".to_owned())?
                .to_owned();
            rows.push((key, entry.get("value").cloned().unwrap_or(Value::Null)));
        }
        Ok(rows)
    }

    fn put_environment(&self, id: &str, record: &Value) -> Result<(), String> {
        let payload = serde_json::to_vec(&json!({
            "domain": DOMAIN_NAME,
            "table": ENVIRONMENTS_TABLE,
            "key": id,
            "value": record,
        }))
        .map_err(|error| format!("environment put encode failed: {error}"))?;
        self.link
            .require(
                fr_wire::services::storage_domain::SERVICE_NAME,
                fr_wire::services::storage_domain::METHOD_PUT_RECORD,
                &payload,
            )
            .map(|_| ())
    }

    fn delete_environment(&self, id: &str) -> Result<bool, String> {
        let payload = serde_json::to_vec(&json!({
            "domain": DOMAIN_NAME,
            "table": ENVIRONMENTS_TABLE,
            "key": id,
        }))
        .map_err(|error| format!("environment delete encode failed: {error}"))?;
        let reply = self.link.require(
            fr_wire::services::storage_domain::SERVICE_NAME,
            fr_wire::services::storage_domain::METHOD_DELETE_RECORD,
            &payload,
        )?;
        let parsed: Value = serde_json::from_slice(&reply)
            .map_err(|error| format!("environment delete decode failed: {error}"))?;
        Ok(parsed
            .get("deleted")
            .and_then(Value::as_bool)
            .unwrap_or(false))
    }

    fn global_get(&self) -> Result<Value, String> {
        let payload = serde_json::to_vec(&json!({ "domain": DOMAIN_NAME }))
            .map_err(|error| format!("global get encode failed: {error}"))?;
        let reply = self.link.require(
            fr_wire::services::storage_domain::SERVICE_NAME,
            fr_wire::services::storage_domain::METHOD_GLOBAL_GET,
            &payload,
        )?;
        let parsed: Value = serde_json::from_slice(&reply)
            .map_err(|error| format!("global get decode failed: {error}"))?;
        Ok(parsed.get("value").cloned().unwrap_or(Value::Null))
    }

    fn global_set(&self, state: &WorkspaceDomainState) -> Result<(), String> {
        let payload = serde_json::to_vec(&json!({
            "domain": DOMAIN_NAME,
            "value": state.to_value(),
        }))
        .map_err(|error| format!("global set encode failed: {error}"))?;
        self.link
            .require(
                fr_wire::services::storage_domain::SERVICE_NAME,
                fr_wire::services::storage_domain::METHOD_SET_GLOBAL,
                &payload,
            )
            .map(|_| ())
    }
}

/// The path resolver over the `fs` face (the canonical display path is
/// the canon; `default_title` derives from the final segment).
struct PathsWire {
    link: HostLink,
}

impl PathsWire {
    fn resolve(&self, path: &str) -> Result<Value, String> {
        let payload = serde_json::to_vec(&json!({ "path": path }))
            .map_err(|error| format!("resolve encode failed: {error}"))?;
        let reply = self.link.require(
            fr_wire::services::fs::SERVICE_NAME,
            fr_wire::services::fs::METHOD_RESOLVE,
            &payload,
        )?;
        serde_json::from_slice(&reply).map_err(|error| format!("resolve decode failed: {error}"))
    }
}

impl PathResolver for PathsWire {
    fn canonicalize(&self, path: &str) -> Result<String, String> {
        let reply = self.resolve(path)?;
        reply
            .get("target")
            .and_then(|target| {
                target
                    .get("display_path")
                    .or_else(|| target.get("displayPath"))
            })
            .and_then(Value::as_str)
            .map(str::to_owned)
            .ok_or_else(|| "resolve reply carries no target display path".to_owned())
    }

    fn is_directory(&self, canonical: &str) -> Result<bool, String> {
        // The stat rides the fs resolve: the canonical spelling resolves
        // to itself, and the target document the face round-trips is the
        // resolved one (an opaque key the local backend recomputes).
        let reply = self.resolve(canonical)?;
        let Some(target) = reply.get("target").cloned() else {
            return Ok(false);
        };
        let payload = serde_json::to_vec(&json!({ "target": target }))
            .map_err(|error| format!("stat encode failed: {error}"))?;
        let reply = self.link.require(
            fr_wire::services::fs::SERVICE_NAME,
            fr_wire::services::fs::METHOD_STAT,
            &payload,
        )?;
        let parsed: Value = serde_json::from_slice(&reply)
            .map_err(|error| format!("stat decode failed: {error}"))?;
        Ok(parsed
            .get("info")
            .and_then(|info| info.get("kind"))
            .and_then(Value::as_str)
            .is_some_and(|kind| kind.eq_ignore_ascii_case("directory")))
    }

    fn default_title(&self, canonical: &str) -> String {
        canonical
            .rsplit('/')
            .find(|segment| !segment.is_empty())
            .unwrap_or(canonical)
            .to_owned()
    }
}

/// The header seam over the `session-query` observe face (the
/// persisted-list corpus read; each row's `header.cwd`/`createdAt`).
struct HeadersWire {
    link: HostLink,
}

impl SessionHeaders for HeadersWire {
    fn list(&self) -> Result<Vec<SessionHeaderRow>, String> {
        let payload = serde_json::to_vec(&json!({}))
            .map_err(|error| format!("list encode failed: {error}"))?;
        let reply = self.link.require(
            fr_wire::services::session_persistence::SERVICE_NAME,
            fr_wire::services::session_persistence::METHOD_PERSISTED_LIST,
            &payload,
        )?;
        let parsed: Value = serde_json::from_slice(&reply)
            .map_err(|error| format!("list decode failed: {error}"))?;
        let mut rows = Vec::new();
        for row in parsed
            .get("sessions")
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default()
        {
            let header = row.get("header").cloned().unwrap_or(Value::Null);
            let id = header
                .get("id")
                .and_then(Value::as_str)
                .ok_or_else(|| "persisted row carries no header id".to_owned())?
                .to_owned();
            let created_at = header
                .get("createdAt")
                .and_then(Value::as_i64)
                .unwrap_or_default();
            rows.push(SessionHeaderRow {
                id,
                cwd: header.get("cwd").and_then(Value::as_str).map(str::to_owned),
                created_at,
                origin: header
                    .get("origin")
                    .and_then(Value::as_str)
                    .map(str::to_owned),
            });
        }
        Ok(rows)
    }
}

/// The change publisher (the registry's frames are the delivery
/// channel; the bus emit stays advisory — dropped silently, the dsh
/// emit-and-continue shape).
struct ChangesDrop;

impl ChangePublisher for ChangesDrop {
    fn changed(&self, _change: &Value) {}
}

/// The wall clock.
struct WallClock;

impl Clock for WallClock {
    fn now_ms(&self) -> i64 {
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |elapsed| {
                i64::try_from(elapsed.as_millis()).unwrap_or(i64::MAX)
            })
    }
}

/// The archive admission/stop dispatches over the copied host vtable
/// (the dsh `workspace/session-activity` waterfall and the
/// `workspace/session-stop`/`session-archived`/`session-unarchiving`
/// parallel events).
struct WireArchiveAdmission {
    link: HostLink,
}

impl WireArchiveAdmission {
    /// Dispatches one event on a plugin-owned scoped thread: a service
    /// entry runs on a foreign entry thread, which dougong refuses for
    /// dispatch. The thread joins before the call returns.
    fn dispatch(&self, event: &str, mode: u32, payload: &Value) -> Result<Vec<u8>, String> {
        let bytes = serde_json::to_vec(payload)
            .map_err(|error| format!("{event} payload encode failed: {error}"))?;
        let link = self.link;
        std::thread::scope(|scope| {
            scope
                .spawn(move || link.dispatch(event, mode, &bytes))
                .join()
                .unwrap_or_else(|_| Err(format!("{event} dispatch thread panicked")))
        })
    }
}

impl ArchiveAdmission for WireArchiveAdmission {
    fn activity(&self, session_id: &str) -> Result<Vec<Value>, String> {
        let reply = self.dispatch(
            "workspace/session-activity",
            MODE_WATERFALL,
            &json!({ "sessionId": session_id }),
        )?;
        let value: Value = serde_json::from_slice(&reply)
            .map_err(|error| format!("workspace/session-activity reply decode failed: {error}"))?;
        match value {
            Value::Array(activity) => Ok(activity),
            // An untouched waterfall chain echoes the request document.
            _ => Ok(Vec::new()),
        }
    }

    fn stop(&self, session_ids: &[String]) -> Result<(), String> {
        self.dispatch(
            "workspace/session-stop",
            MODE_PARALLEL,
            &json!({ "sessionIds": session_ids }),
        )
        .map(|_| ())
    }

    fn archived(&self, session_id: &str, archived_session_ids: &[String]) -> Result<(), String> {
        self.dispatch(
            "workspace/session-archived",
            MODE_PARALLEL,
            &json!({
                "sessionId": session_id,
                "archivedSessionIds": archived_session_ids,
            }),
        )
        .map(|_| ())
    }

    fn unarchiving(&self, session_id: &str) -> Result<(), String> {
        self.dispatch(
            "workspace/session-unarchiving",
            MODE_PARALLEL,
            &json!({ "sessionId": session_id }),
        )
        .map(|_| ())
    }
}

/// Assembles the registry singleton over the wire seams (called once
/// from `setup`; a second activation in the same process reuses the
/// same domain faces).
fn build_registry(link: HostLink) -> Option<Arc<WorkspaceRegistry>> {
    if let Err(error) = open_workspace_domain(&link) {
        let _ = writeln!(
            std::io::stderr(),
            "fr-workspace: the workspace domain open failed: {error}"
        );
        return None;
    }
    let registry = WorkspaceRegistry::new(
        Box::new(StorageWire {
            link: clone_link(&link),
        }),
        Box::new(PathsWire {
            link: clone_link(&link),
        }),
        Box::new(HeadersWire {
            link: clone_link(&link),
        }),
        Box::new(ChangesDrop),
        Box::new(WallClock),
        Box::new(WireArchiveAdmission {
            link: clone_link(&link),
        }),
    );
    if let Err(error) = registry.start() {
        let _ = writeln!(
            std::io::stderr(),
            "fr-workspace: the registry start failed: {error}"
        );
        return None;
    }
    Some(Arc::new(registry))
}

/// Copies the link (the vtable copy is `Copy`).
const fn clone_link(link: &HostLink) -> HostLink {
    *link
}

/// The shell state: the copied vtable plus the per-activation registry.
#[derive(Debug)]
pub struct ShellState {
    /// One copied host vtable (kept for the slice implementations).
    pub host: Option<HostExports>,
    /// The activation's registry (the dispatch faces read it).
    registry: Option<Arc<WorkspaceRegistry>>,
    /// The copied vtable the domain close drives at teardown.
    link: Option<HostLink>,
    /// The off-lane `session/created` auto-attach worker.
    lane: Option<SessionLane>,
    /// Whether the best-effort archive-admission grant to the subagent
    /// owner succeeded (retried on the first session event if boot order
    /// left the target uncommitted).
    subagent_granted: AtomicBool,
}

/// The bounded worker lane for `session/created` auto-attach. The listener
/// runs on the event pump; the attach reads the header index and storage,
/// so it parks off the plugin lane (the permission-presets pin-lane
/// judgment: a synchronous listener could close a cross-lane wait cycle).
#[derive(Debug)]
struct SessionLane {
    tx: SyncSender<String>,
    join: Option<std::thread::JoinHandle<()>>,
}

impl SessionLane {
    fn spawn(registry: Arc<WorkspaceRegistry>) -> Option<Self> {
        let (tx, rx) = sync_channel::<String>(64);
        let join = std::thread::Builder::new()
            .name("fr-workspace-attach".to_owned())
            .spawn(move || {
                while let Ok(session) = rx.recv() {
                    if let Err(error) = registry.attach_or_create_for_session(&session) {
                        let _ = writeln!(
                            std::io::stderr(),
                            "fr-workspace: session/created auto-attach failed for {session}: {error}"
                        );
                    }
                }
            })
            .ok()?;
        Some(Self {
            tx,
            join: Some(join),
        })
    }

    fn submit(&self, session: &str) -> Result<(), String> {
        self.tx
            .try_send(session.to_owned())
            .map_err(|error| format!("session/created auto-attach lane refused {session}: {error}"))
    }

    fn shutdown(mut self) {
        let (tx, join) = (self.tx, self.join.take());
        drop(tx);
        if let Some(join) = join {
            let _ = join.join();
        }
    }
}

/// The static descriptor the loader consumes.
fn descriptor_json() -> String {
    json!({
        "name": PLUGIN_NAME,
        "version": env!("CARGO_PKG_VERSION"),
        "provide": PROVIDED_SERVICES,
        "inject": INJECTED_SERVICES,
        "listen": {
            "domain/changed": 1,
            "session/created": 2,
        },
    })
    .to_string()
}

/// Serves one `'workspace'` call.
///
/// # Errors
///
/// The dispatch refusal (unknown method, malformed payload, or the
/// registry's own error text).
#[expect(
    clippy::too_many_lines,
    reason = "the match table mirrors the wire face one arm per method; splitting it would hide the correspondence (the builtin-tools serve precedent)"
)]
pub fn serve_workspace(state: &ShellState, method: u32, payload: &[u8]) -> Result<Vec<u8>, String> {
    if !(workspace_wire::METHOD_DESCRIBE..=workspace_wire::METHOD_ARCHIVED_SESSION_IDS)
        .contains(&method)
    {
        return Err(format!("unknown workspace method {method}"));
    }
    let Some(registry) = state.registry.as_ref() else {
        return Err("workspace registry is not started yet (activation failed)".to_owned());
    };
    let request: Value = if payload.is_empty() {
        json!({})
    } else {
        serde_json::from_slice(payload).map_err(|error| format!("payload must be JSON: {error}"))?
    };
    let reply = match method {
        workspace_wire::METHOD_DESCRIBE => json!({
            "plugin": PLUGIN_NAME,
            "service": workspace_wire::SERVICE_NAME,
            "abiVersion": ABI_VERSION,
        }),
        workspace_wire::METHOD_CREATE => {
            let path = require_str(&request, "path")?;
            let (view, created) = registry.create(&path)?;
            json!({ "workspace": workspace_view_value(&view), "created": created })
        }
        workspace_wire::METHOD_INITIALIZE_DEFAULT => {
            let documents = request
                .get("documentsDirectory")
                .and_then(Value::as_str)
                .map(str::to_owned);
            let home = fr_config::process::var("HOME").unwrap_or_default();
            let view = registry.initialize_default(
                documents.as_deref(),
                &home,
                "fly-rafter",
                "default-workspace",
            )?;
            json!({ "workspace": view.map(|view| workspace_view_value(&view)) })
        }
        workspace_wire::METHOD_RENAME => {
            let id = require_str(&request, "workspaceId")?;
            let title = require_str(&request, "title")?;
            let view = registry.rename(&id, &title)?;
            json!({ "workspace": workspace_view_value(&view) })
        }
        workspace_wire::METHOD_DELETE => {
            let id = require_str(&request, "workspaceId")?;
            let deleted = registry.delete(&id)?;
            json!({ "deleted": deleted })
        }
        workspace_wire::METHOD_INSERT_BEFORE => {
            let id = require_str(&request, "workspaceId")?;
            let before = request
                .get("beforeWorkspaceId")
                .and_then(Value::as_str)
                .map(str::to_owned);
            let order = registry.insert_before(&id, before.as_deref())?;
            json!({ "workspaceIds": order })
        }
        workspace_wire::METHOD_INSERT_SESSION_BEFORE => {
            let id = require_str(&request, "workspaceId")?;
            let session = require_str(&request, "sessionId")?;
            let before = request
                .get("beforeSessionId")
                .and_then(Value::as_str)
                .map(str::to_owned);
            let view = registry.insert_session_before(&id, &session, before.as_deref())?;
            json!({ "workspace": workspace_view_value(&view) })
        }
        workspace_wire::METHOD_ARCHIVE_SESSION => {
            let session = require_str(&request, "sessionId")?;
            let stop_activity = request
                .get("stopActivity")
                .and_then(Value::as_bool)
                .unwrap_or(false);
            let archived = registry.archive_session(&session, stop_activity)?;
            json!({ "archivedSessionIds": archived })
        }
        workspace_wire::METHOD_UNARCHIVE_SESSION => {
            let session = require_str(&request, "sessionId")?;
            let archived = registry.unarchive_session(&session)?;
            json!({ "archivedSessionIds": archived })
        }
        workspace_wire::METHOD_ARCHIVE_ALL_SESSIONS => {
            let id = require_str(&request, "workspaceId")?;
            let archived = registry.archive_all_sessions(&id)?;
            match archived {
                Some(newly_archived) => json!({
                    "archivedSessionIds": registry.archived_session_ids()?,
                    "newlyArchivedSessionIds": newly_archived,
                }),
                None => json!({ "workspace": null }),
            }
        }
        workspace_wire::METHOD_PIN_SESSION => {
            let session = require_str(&request, "sessionId")?;
            let pinned = registry.pin_session(&session)?;
            json!({ "pinnedSessionIds": pinned })
        }
        workspace_wire::METHOD_UNPIN_SESSION => {
            let session = require_str(&request, "sessionId")?;
            let pinned = registry.unpin_session(&session)?;
            json!({ "pinnedSessionIds": pinned })
        }
        workspace_wire::METHOD_BASELINE => {
            let baseline = registry.baseline()?;
            json!({
                "items": baseline
                    .items
                    .iter()
                    .map(workspace_view_value)
                    .collect::<Vec<_>>(),
                "environments": baseline
                    .environments
                    .iter()
                    .map(crate::registry::EnvironmentView::to_value)
                    .collect::<Vec<_>>(),
                "archivedSessionIds": baseline.archived_session_ids,
                "pinnedSessionIds": baseline.pinned_session_ids,
            })
        }
        workspace_wire::METHOD_FOLLOW_POLL => {
            let cursor = request
                .get("cursor")
                .and_then(Value::as_u64)
                .ok_or_else(|| "follow poll payload requires cursor".to_owned())?;
            let (frames, next) = registry.follow_poll(cursor)?;
            json!({ "frames": frames, "cursor": next })
        }
        workspace_wire::METHOD_FOLLOW_WATERMARK => {
            let watermark = registry.follow_watermark()?;
            json!({ "watermark": watermark })
        }
        workspace_wire::METHOD_ATTACH_SESSION => {
            let id = require_str(&request, "workspaceId")?;
            let session = require_str(&request, "sessionId")?;
            let view = registry.attach_session(&id, &session)?;
            json!({ "workspace": workspace_view_value(&view) })
        }
        workspace_wire::METHOD_DETACH_SESSION => {
            let id = require_str(&request, "workspaceId")?;
            let session = require_str(&request, "sessionId")?;
            let view = registry.detach_session(&id, &session)?;
            json!({ "workspace": workspace_view_value(&view) })
        }
        workspace_wire::METHOD_RESOLVE_BY_SESSION => {
            let session = require_str(&request, "sessionId")?;
            let view = registry.resolve_by_session(&session)?;
            json!({ "workspace": view.map(|view| workspace_view_value(&view)) })
        }
        workspace_wire::METHOD_ENVIRONMENT_GET => {
            let id = require_str(&request, "environmentId")?;
            let view = registry.environment_get(&id)?;
            json!({ "environment": view.map(|view| environment_view_value(&view)) })
        }
        workspace_wire::METHOD_ENVIRONMENT_SET_RESOURCES => {
            let id = require_str(&request, "environmentId")?;
            let resources = request
                .get("resources")
                .and_then(Value::as_array)
                .ok_or_else(|| "resources must be an array".to_owned())?;
            let mut parsed = Vec::with_capacity(resources.len());
            for resource in resources {
                parsed.push(crate::domain::EnvironmentResource::from_value(resource)?);
            }
            let view = registry.environment_set_resources(&id, parsed)?;
            json!({ "environment": environment_view_value(&view) })
        }
        workspace_wire::METHOD_ARCHIVED_SESSION_IDS => {
            json!({ "archivedSessionIds": registry.archived_session_ids()? })
        }
        workspace_wire::METHOD_ENVIRONMENT_UNAVAILABLE => {
            let resources = request
                .get("resources")
                .and_then(Value::as_array)
                .ok_or_else(|| "resources must be an array".to_owned())?;
            let mut parsed = Vec::with_capacity(resources.len());
            for resource in resources {
                parsed.push(crate::domain::EnvironmentResource::from_value(resource)?);
            }
            let unavailable = registry.environment_unavailable(&parsed)?;
            json!({
                "unavailable": unavailable.iter().map(crate::domain::EnvironmentResource::to_value).collect::<Vec<_>>(),
            })
        }
        other => return Err(format!("unknown workspace method {other}")),
    };
    serde_json::to_vec(&reply).map_err(|error| format!("reply encode failed: {error}"))
}

/// Serves one `'workspaceFiles'` call.
///
/// # Errors
///
/// The dispatch refusal (unknown method, malformed payload, or the fs
/// transport text).
pub fn serve_workspace_files(
    state: &ShellState,
    method: u32,
    _payload: &[u8],
) -> Result<Vec<u8>, String> {
    let _ = state.registry;
    let reply = match method {
        files_wire::METHOD_DESCRIBE => json!({
            "plugin": PLUGIN_NAME,
            "service": files_wire::SERVICE_NAME,
            "abiVersion": ABI_VERSION,
        }),
        other => return Err(format!("unknown workspaceFiles method {other}")),
    };
    serde_json::to_vec(&reply).map_err(|error| format!("reply encode failed: {error}"))
}

/// One workspace view's wire document (the dsh `WorkspaceView` keys).
fn workspace_view_value(view: &crate::registry::WorkspaceView) -> Value {
    json!({
        "workspaceId": view.workspace_id,
        "path": view.path,
        "defaultEnvironmentId": view.default_environment_id,
        "title": view.title,
        "sessionIds": view.session_ids,
        "createdAt": view.created_at,
        "updatedAt": view.updated_at,
    })
}

/// One environment view's wire document (the dsh `EnvironmentView` keys).
fn environment_view_value(view: &crate::registry::EnvironmentView) -> Value {
    json!({
        "environmentId": view.environment_id,
        "resources": view.resources.iter().map(crate::domain::EnvironmentResource::to_value).collect::<Vec<_>>(),
        "createdAt": view.created_at,
        "updatedAt": view.updated_at,
    })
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

/// Dispatches one inbound method call across the two provided bands.
///
/// # Errors
///
/// Returns the failure text the host surfaces as `STATUS_FAILED`.
pub fn dispatch(state: &ShellState, method: u32, payload: &[u8]) -> Result<Vec<u8>, String> {
    // The service selector rides the method band (the workspace methods
    // 0-12, the workspaceFiles band 3000+; the per-service dispatch is
    // by method number, the fr-shell three-band judgment).
    if (3000..=3004).contains(&method) {
        serve_workspace_files(state, method, payload)
    } else {
        serve_workspace(state, method, payload)
    }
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
    _config: *const u8,
    _config_len: usize,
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
    let link = HostLink::new(host_value);
    let Some(registry) = build_registry(link) else {
        let _ = writeln!(
            std::io::stderr(),
            "{PLUGIN_NAME}: activation declined (domain open or start failed)"
        );
        return std::ptr::null_mut();
    };
    // The optional archive-admission face for the subagent pre-step gate
    // (dsh `ctx.get('workspaceRegistry')`): the subagent plugin mounts in
    // every entry, so it cannot declare `workspace` as a static inject.
    // The grant is best-effort: a composition without the subagent owner
    // simply has no consumer for the archived set.
    let granted = match link.grant(
        fr_wire::services::subagents::SERVICE_NAME,
        fr_wire::services::workspace::SERVICE_NAME,
    ) {
        Ok(()) => true,
        Err(error) => {
            let _ = writeln!(
                std::io::stderr(),
                "{PLUGIN_NAME}: archive admission grant to subagents deferred: {error}"
            );
            false
        }
    };
    let lane = SessionLane::spawn(Arc::clone(&registry));
    let state = Box::new(ShellState {
        host: copied,
        registry: Some(registry),
        link: Some(link),
        lane,
        subagent_granted: AtomicBool::new(granted),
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
    // The host contract delivers `in_data` valid for `in_len` readable
    // bytes; an empty payload arrives as null/0.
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
    _next_available: u32,
    _out: *mut u8,
    _cap: usize,
    _out_len: *mut usize,
) -> i32 {
    if handle.is_null() {
        return STATUS_FAILED;
    }
    match event {
        // The domain/changed advisory: the registry's frames are the
        // delivery channel, so the event carries no work here.
        1 => STATUS_OK,
        // A new session (any entry: web/TUI/headless) joins the workspace
        // whose path matches its canonical cwd, or gets a new row. The
        // attach parks off the event pump on the bounded lane.
        2 => {
            let payload: &[u8] = if in_len == 0 || in_data.is_null() {
                &[]
            } else {
                // SAFETY: `in_len` is nonzero and `in_data` non-null here,
                // valid for `in_len` readable bytes per the host contract.
                unsafe { fr_host_link::read_host_slice(in_data, in_len) }
            };
            let Ok(value) = serde_json::from_slice::<Value>(payload) else {
                return STATUS_FAILED;
            };
            let Some(session) = value.get("sessionId").and_then(Value::as_str) else {
                return STATUS_FAILED;
            };
            // SAFETY: the handle was produced by `setup` and is valid until
            // the matching `teardown`.
            let state = unsafe { &*(handle.cast::<ShellState>()) };
            if !state.subagent_granted.load(Ordering::Acquire)
                && let Some(link) = state.link.as_ref()
                && link
                    .grant(
                        fr_wire::services::subagents::SERVICE_NAME,
                        fr_wire::services::workspace::SERVICE_NAME,
                    )
                    .is_ok()
            {
                state.subagent_granted.store(true, Ordering::Release);
            }
            match state.lane.as_ref().map(|lane| lane.submit(session)) {
                Some(Ok(())) | None => STATUS_OK,
                Some(Err(error)) => {
                    let _ = writeln!(std::io::stderr(), "fr-workspace: {error}");
                    STATUS_FAILED
                }
            }
        }
        _ => STATUS_FAILED,
    }
}

const unsafe extern "C" fn on_next(
    _handle: *mut std::os::raw::c_void,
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

unsafe extern "C" fn teardown(handle: *mut std::os::raw::c_void) {
    if handle.is_null() {
        return;
    }
    // SAFETY: the handle was produced by `setup` and torn down exactly once.
    let mut state = unsafe { Box::from_raw(handle.cast::<ShellState>()) };
    // Stop the auto-attach worker before closing the domain so an in-flight
    // attach cannot race the close.
    if let Some(lane) = state.lane.take() {
        lane.shutdown();
    }
    // Close the storage domain so a same-process re-arm reopens cleanly
    // (the fr-tools-builtin schedule teardown judgment; a refused close
    // is a warning — the domain owner retires it with the tree anyway).
    if let (Some(link), Some(_)) = (&state.link, &state.registry) {
        let payload = serde_json::to_vec(&json!({ "domain": DOMAIN_NAME })).ok();
        if let Some(payload) = payload {
            let _ = link.require(
                fr_wire::services::storage_domain::SERVICE_NAME,
                fr_wire::services::storage_domain::METHOD_CLOSE,
                &payload,
            );
        }
    }
    drop(state);
}

/// Export table for the `fr-workspace` dylib artifact.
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
    use std::sync::atomic::AtomicBool;

    use super::{INJECTED_SERVICES, PLUGIN_NAME, PROVIDED_SERVICES, descriptor_json, dispatch};

    fn bare_state() -> super::ShellState {
        super::ShellState {
            host: None,
            registry: None,
            link: None,
            lane: None,
            subagent_granted: AtomicBool::new(false),
        }
    }

    #[test]
    fn descriptor_declares_the_appendix_row_shape() {
        let value: serde_json::Value =
            serde_json::from_str(&descriptor_json()).expect("descriptor is JSON");
        assert_eq!(value["name"], PLUGIN_NAME);
        assert_eq!(value["provide"], serde_json::json!(PROVIDED_SERVICES));
        assert_eq!(value["inject"], serde_json::json!(INJECTED_SERVICES));
        assert_eq!(value["listen"]["domain/changed"], 1);
        assert_eq!(value["listen"]["session/created"], 2);
    }

    #[test]
    fn unknown_methods_fail_loud_before_the_registry_exists() {
        let error = dispatch(&bare_state(), 99, b"").expect_err("unknown method fails");
        assert!(error.contains("unknown"), "{error}");
    }

    #[test]
    fn describe_before_activation_fails_closed() {
        let error = dispatch(&bare_state(), 0, b"").expect_err("no registry");
        assert!(error.contains("not started"), "{error}");
    }

    #[test]
    fn the_workspace_files_band_answers_describe() {
        // The band check runs before the registry lookup only for the
        // describe echo, which carries no registry reads; a failed
        // activation still answers it (the W0 skeleton's describe
        // behavior, kept for the assembly probes).
        let reply = dispatch(&bare_state(), 3000, b"").expect("describe");
        let value: serde_json::Value = serde_json::from_slice(&reply).expect("JSON");
        assert_eq!(value["service"], "workspaceFiles");
    }

    #[test]
    fn follow_watermark_answers_the_queue_cursor() {
        let t = crate::support::harness();
        t.paths.directory("/tmp/ws-a");
        t.registry.create("/tmp/ws-a").expect("workspace");
        t.registry.start().expect("starts");
        let state = registry_state(t.registry);
        let reply = dispatch(
            &state,
            super::workspace_wire::METHOD_FOLLOW_WATERMARK,
            b"{}",
        )
        .expect("watermark");
        let value: serde_json::Value = serde_json::from_slice(&reply).expect("JSON");
        assert!(value["watermark"].as_u64().is_some(), "{value}");
    }

    #[test]
    fn attach_session_joins_the_workspace_ids() {
        let t = crate::support::harness();
        t.paths.directory("/tmp/ws-a");
        t.registry.create("/tmp/ws-a").expect("workspace");
        t.headers.push("s1", Some("/tmp/ws-a"), 100);
        t.registry.start().expect("starts");
        let workspace_id = t.registry.baseline().expect("baseline").items[0]
            .workspace_id
            .clone();
        let state = registry_state(t.registry);
        let payload = serde_json::json!({ "workspaceId": workspace_id, "sessionId": "s1" });
        let reply = dispatch(
            &state,
            super::workspace_wire::METHOD_ATTACH_SESSION,
            payload.to_string().as_bytes(),
        )
        .expect("attach");
        let value: serde_json::Value = serde_json::from_slice(&reply).expect("JSON");
        assert_eq!(value["workspace"]["sessionIds"], serde_json::json!(["s1"]));
    }

    #[test]
    fn attach_session_is_idempotent() {
        let t = crate::support::harness();
        t.paths.directory("/tmp/ws-a");
        t.registry.create("/tmp/ws-a").expect("workspace");
        t.headers.push("s1", Some("/tmp/ws-a"), 100);
        t.registry.start().expect("starts");
        let workspace_id = t.registry.baseline().expect("baseline").items[0]
            .workspace_id
            .clone();
        let state = registry_state(t.registry);
        let payload = serde_json::json!({ "workspaceId": workspace_id, "sessionId": "s1" });
        let method = super::workspace_wire::METHOD_ATTACH_SESSION;
        dispatch(&state, method, payload.to_string().as_bytes()).expect("first attach");
        let reply =
            dispatch(&state, method, payload.to_string().as_bytes()).expect("second attach");
        let value: serde_json::Value = serde_json::from_slice(&reply).expect("JSON");
        assert_eq!(value["workspace"]["sessionIds"], serde_json::json!(["s1"]));
    }

    #[test]
    fn detach_session_removes_and_is_idempotent() {
        let t = crate::support::harness();
        t.paths.directory("/tmp/ws-a");
        t.registry.create("/tmp/ws-a").expect("workspace");
        t.headers.push("s1", Some("/tmp/ws-a"), 100);
        t.registry.start().expect("starts");
        let workspace_id = t.registry.baseline().expect("baseline").items[0]
            .workspace_id
            .clone();
        let state = registry_state(t.registry);
        let payload = serde_json::json!({ "workspaceId": workspace_id, "sessionId": "s1" });
        dispatch(
            &state,
            super::workspace_wire::METHOD_ATTACH_SESSION,
            payload.to_string().as_bytes(),
        )
        .expect("attach");
        let reply = dispatch(
            &state,
            super::workspace_wire::METHOD_DETACH_SESSION,
            payload.to_string().as_bytes(),
        )
        .expect("detach");
        let value: serde_json::Value = serde_json::from_slice(&reply).expect("JSON");
        assert_eq!(value["workspace"]["sessionIds"], serde_json::json!([]));
        let again = dispatch(
            &state,
            super::workspace_wire::METHOD_DETACH_SESSION,
            payload.to_string().as_bytes(),
        )
        .expect("idempotent detach");
        let value: serde_json::Value = serde_json::from_slice(&again).expect("JSON");
        assert_eq!(value["workspace"]["sessionIds"], serde_json::json!([]));
    }

    #[test]
    fn attach_session_rejects_an_unknown_workspace() {
        let t = crate::support::harness();
        t.registry.start().expect("starts");
        let state = registry_state(t.registry);
        let payload = serde_json::json!({ "workspaceId": "nope", "sessionId": "s1" });
        let error = dispatch(
            &state,
            super::workspace_wire::METHOD_ATTACH_SESSION,
            payload.to_string().as_bytes(),
        )
        .expect_err("unknown workspace refuses");
        assert!(error.contains("nope"), "{error}");
    }

    #[test]
    fn archived_session_ids_method_reads_only_the_archived_set() {
        let t = crate::support::harness();
        t.paths.directory("/tmp/ws-a");
        let _ = t.registry.create("/tmp/ws-a").expect("ws");
        t.headers.push("s1", Some("/tmp/ws-a"), 100);
        t.registry.start().expect("starts");
        t.registry.archive_session("s1", false).expect("archives");
        let state = registry_state(t.registry);
        let reply = dispatch(
            &state,
            super::workspace_wire::METHOD_ARCHIVED_SESSION_IDS,
            b"{}",
        )
        .expect("archived ids");
        let value: serde_json::Value = serde_json::from_slice(&reply).expect("JSON");
        assert_eq!(value, serde_json::json!({ "archivedSessionIds": ["s1"] }));
    }

    fn registry_state(registry: crate::registry::WorkspaceRegistry) -> super::ShellState {
        super::ShellState {
            host: None,
            registry: Some(std::sync::Arc::new(registry)),
            link: None,
            lane: None,
            subagent_granted: AtomicBool::new(false),
        }
    }
}
