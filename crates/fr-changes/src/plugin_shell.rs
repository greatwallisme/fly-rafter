// Rust guideline compliant 2026-11-26
//! The C-ABI dylib plugin shell for `fr-changes` (the dsh
//! `workspace-changes` apply, appendix v3 §8.5 deliverables row).
//!
//! The activation, the `workspaceChanges` service selectors, and the
//! session-event observation face.
//!
//! Activation sequence (every refusal declines fail-closed): the copied
//! host vtable → the config decode (the five bounds, one refusal text
//! per field) → the event-type declaration (`workspace/changes`, the
//! idempotent ensure arm) → the git resolution (an unavailable git is a
//! logged downgrade, not a refusal — the dsh `resolveGit` null arm) →
//! the D31 grants (`builtin-tools` reaches the `workspaceChanges`
//! capture/summary faces without a static edge — its target declares
//! this crate's inject and commits before setup; the 22h/18d grant-timing
//! judgment) → the bounded `webApi` probe (the web bundle may mount it
//! after this artifact and the TUI mounts none at all, so absence skips
//! the grant instead of declining the setup) → the recorder table.
//!
//! Observation face: the descriptor listens `session/event` (the
//! `turn/start`/`tool/result`/`turn/end` arms the record loop drives;
//! the header reads resolve the session's cwd and the subagent
//! exclusion) and `session/disposed` (the dsh `forget` — the recorder
//! is disposed and its scratch directory removed). The dsh
//! `agent/turn-stopping` observer has no kernel-bus mirror in the fr
//! loop (the serial in-process listener face), so the record fires on
//! `turn/end` alone (the PRD 19.2 entry).

use std::collections::BTreeMap;
use std::io::Write as _;
use std::sync::{Arc, Mutex};

use dougong_abi::{
    ABI_VERSION, HostExports, PluginExports, STATUS_CAPACITY, STATUS_FAILED, STATUS_OK, write_out,
};
use serde_json::{Value, json};

use fr_wire::services::session_persistence;
use fr_wire::services::web_api;
use fr_wire::services::workspace_changes as changes_wire;

use crate::recorder::{AppendChangesEvent, RecorderEnvironment, TurnRecorder};

/// The dylib artifact's plugin name (the dsh `name` export).
pub const PLUGIN_NAME: &str = "fr-changes";

/// The one service this artifact provides.
pub const PROVIDED_SERVICES: &[&str] = &[changes_wire::SERVICE_NAME];

/// Every service this artifact injects (descriptor static edges): the
/// session-persistence faces and the `builtin-tools` D31 grant target.
///
/// They serve the header reads, the live and cold appends, the event-type
/// declaration, and the capture/summary consumers' grant timing. The git
/// subprocess and the file reads drive the `fr-shell` and `std::fs`
/// carriers directly (the `fr-mcp-core` direct-rlib judgment). `webApi`
/// is deliberately absent: the TUI mounts no web API, and the web bundle
/// may commit it after this artifact, so the setup probes rather than
/// deserializes it.
pub const INJECTED_SERVICES: &[&str] = &[
    session_persistence::SERVICE_NAME,
    // The D31 grant target: the loader commits a statically injected
    // dependency before it runs this setup, so the startup grant below
    // resolves instead of racing a target that has not committed yet
    // (`grant_impl` resolves through `ctx.get::<Invoker>`, which answers
    // `inactive_dependency` for a not-yet-active fiber — the 2026-11-27
    // real-boot finding). The target declares no static edge back, so the
    // descriptor stays acyclic.
    "builtin-tools",
];

/// The `webApi` activation probe bounds: ten attempts 10 ms apart keep a
/// missing face from stalling setup (the TUI has no web API).
const WEB_API_PROBE_ATTEMPTS: usize = 10;
/// The pause between two `webApi` activation probes.
const WEB_API_PROBE_INTERVAL: std::time::Duration = std::time::Duration::from_millis(10);

/// The descriptor listener ids.
const EVENT_SESSION_EVENT: u32 = 1;
/// The `session/disposed` listener id (the dsh `forget`).
const EVENT_SESSION_DISPOSED: u32 = 2;

/// The log-only event type the record arm appends (the dsh
/// `SessionEventMap` extension).
pub const EVENT_WORKSPACE_CHANGES: &str = "workspace/changes";

/// The copied host vtable the persistence reads and the grants drive.
#[derive(Debug, Clone, Copy)]
struct HostLink {
    host: HostExports,
}

// SAFETY: the ABI vtable contract allows require/emit/grant from any
// plugin thread, concurrently; the copy stays valid until this
// activation's `teardown` returns.
unsafe impl Send for HostLink {}

// SAFETY: sharing one copy only issues concurrent vtable calls, which
// the same contract explicitly allows.
unsafe impl Sync for HostLink {}

impl HostLink {
    /// One growable-buffer require (the shared outbound loop).
    fn require(&self, service: &str, method: u32, payload: &[u8]) -> Result<Vec<u8>, String> {
        fr_wire::outbound::call_growable(|out| {
            let mut len = 0_usize;
            // SAFETY: the copied vtable is live until teardown; the
            // buffer and length slots are valid for the call.
            let status = unsafe {
                (self.host.require)(
                    self.host.host_handle,
                    service.as_ptr(),
                    service.len(),
                    method,
                    payload.as_ptr(),
                    payload.len(),
                    out.as_mut_ptr(),
                    out.len(),
                    &raw mut len,
                )
            };
            (status, len.min(out.len()))
        })
        .map_err(|(status, body)| {
            let message = String::from_utf8_lossy(&body).into_owned();
            if message.is_empty() {
                format!("{service} require returned status {status}")
            } else {
                message
            }
        })
    }

    /// One D31 grant (no call, no buffer).
    fn grant(&self, target_service: &str, granted_service: &str) -> Result<(), String> {
        // SAFETY: the copied vtable is live until this activation's
        // `teardown` returns; both names are read-only byte strings for
        // the call.
        let status = unsafe {
            (self.host.grant)(
                self.host.host_handle,
                target_service.as_ptr(),
                target_service.len(),
                granted_service.as_ptr(),
                granted_service.len(),
            )
        };
        if status == STATUS_OK {
            Ok(())
        } else {
            Err(format!(
                "grant {granted_service} to {target_service} failed with host status {status}"
            ))
        }
    }
}

/// The wire seam the record arms append through (the dsh
/// `session.append('workspace/changes', {turn})` call site).
///
/// The live append serves a live session; the cold append serves a
/// stored one. The single-writer lease classifies the arms — the live
/// append answers a live store session, and an unknown id refuses, so
/// the arm choice is one probe append; the cold arm's `AlreadyOwned`
/// refusal never reaches this seam because the probe would have
/// answered first (the 2026-11-26 ruling ③'s live/cold split).
#[derive(Debug, Clone, Copy)]
struct WireAppend {
    link: HostLink,
}

impl AppendChangesEvent for WireAppend {
    fn append(&self, session_id: &str, turn: u64) -> Result<u64, String> {
        let payload = serde_json::to_vec(&json!({
            "id": session_id,
            "type": EVENT_WORKSPACE_CHANGES,
            "data": { "turn": turn },
        }))
        .map_err(|error| format!("append encode failed: {error}"))?;
        let reply =
            self.link
                .require(
                    session_persistence::SERVICE_NAME,
                    session_persistence::METHOD_SESSION_APPEND,
                    &payload,
                )
                .or_else(|live_error| {
                    // The cold arm: the session is not live in this store.
                    // The cold append goes through the same single-writer
                    // lease; a live owner elsewhere refuses with the
                    // `AlreadyOwned` word (the dsh withSession write-open
                    // race twin).
                    self.link.require(
                    session_persistence::SERVICE_NAME,
                    session_persistence::METHOD_PERSISTED_COLD_APPEND,
                    &payload,
                )
                .map_err(|cold_error| {
                    format!("live append failed ({live_error}); cold append failed ({cold_error})")
                })
                })?;
        let document: Value = serde_json::from_slice(&reply)
            .map_err(|error| format!("append decode failed: {error}"))?;
        let live_seq = document.pointer("/event/seq").and_then(Value::as_u64);
        let cold_seq = document.get("seq").and_then(Value::as_u64);
        live_seq
            .or(cold_seq)
            .ok_or_else(|| "append reply carries no sequence".to_owned())
    }
}

/// The activation state: the copied vtable plus the per-session
/// recorders.
struct ShellState {
    /// The copied vtable (the reads and the teardown-side grants).
    link: Option<HostLink>,
    /// The validated bounds.
    config: crate::ChangesConfig,
    /// The resolved runner, or `None` when git is unavailable (the
    /// logged downgrade).
    git: Option<crate::git::GitRunner>,
    /// The per-session recorders (the dsh `recorders` Map).
    recorders: Mutex<BTreeMap<String, Arc<TurnRecorder>>>,
    /// The directory that receives each session's temporary directory
    /// (the dsh `tmpdir()`).
    temp_root: String,
}

impl std::fmt::Debug for ShellState {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ShellState")
            .field("git", &self.git.is_some())
            .finish_non_exhaustive()
    }
}

impl ShellState {
    /// The recorder for one session (the dsh `recorderFor`): spawned on
    /// first use with the shared environment.
    fn recorder_for(&self, session_id: &str, cwd: &str) -> Option<Arc<TurnRecorder>> {
        let mut recorders = self
            .recorders
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if let Some(existing) = recorders.get(session_id) {
            return Some(Arc::clone(existing));
        }
        let env = RecorderEnvironment {
            git: self.git_runner(),
            temp_root: self.temp_root.clone(),
            max_files: self.config.max_files,
            max_file_bytes: self.config.max_file_bytes,
        };
        let link = self.link?;
        let append: Arc<dyn AppendChangesEvent> = Arc::new(WireAppend { link });
        let recorder = TurnRecorder::spawn(session_id, cwd, env, append);
        recorders.insert(session_id.to_owned(), Arc::clone(&recorder));
        drop(recorders);
        Some(recorder)
    }

    /// The runner clone (the dsh `gitRunner()` memo; the resolution ran
    /// at activation).
    fn git_runner(&self) -> Option<crate::git::GitRunner> {
        self.git.clone()
    }

    /// Forgets one session's recorder (the dsh `forget`).
    fn forget(&self, session_id: &str) {
        let recorder = self
            .recorders
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .remove(session_id);
        if let Some(recorder) = recorder {
            recorder.dispose();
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
            session_persistence_events::EVENT_SESSION: EVENT_SESSION_EVENT,
            session_persistence_events::EVENT_SESSION_DISPOSED: EVENT_SESSION_DISPOSED,
        },
    })
    .to_string()
}

/// The event names the descriptor listens for (the
/// `fr_wire::services::events` constants; held in a module so the
/// descriptor reads them before the wire module is frozen).
mod session_persistence_events {
    /// The session event edge.
    pub const EVENT_SESSION: &str = fr_wire::services::events::EVENT_SESSION_TURN;
    /// The disposal edge.
    pub const EVENT_SESSION_DISPOSED: &str = "session/disposed";
}

/// Decodes and validates one setup config document (the dsh `Config`
/// face; a refusal declines the activation).
fn config_from(config_bytes: &[u8]) -> Result<crate::ChangesConfig, String> {
    let value: Value = if config_bytes.is_empty() {
        json!({})
    } else {
        serde_json::from_slice(config_bytes)
            .map_err(|error| format!("fr-changes config: {error}"))?
    };
    crate::ChangesConfig::from_value(&value).map_err(|error| format!("fr-changes config: {error}"))
}

/// Declares the `workspace/changes` event type (the idempotent ensure
/// arm; the dsh `SessionEventMap` merge carries the type name).
fn declare_events(link: &HostLink) -> Result<(), String> {
    let payload = serde_json::to_vec(&json!({ "types": [EVENT_WORKSPACE_CHANGES] }))
        .map_err(|error| format!("event declaration encode failed: {error}"))?;
    link.require(
        session_persistence::SERVICE_NAME,
        session_persistence::METHOD_DECLARE_EVENT_TYPES_ENSURE,
        &payload,
    )
    .map(|_| ())
}

/// Probes for an active `webApi` provider within the bounded window.
///
/// The web bundle may mount `webApi` after this artifact, and the TUI
/// mounts none at all. A successful describe answers `true`; a window
/// that never sees the face answers `false` so the caller skips the
/// grant instead of declining the setup.
fn web_api_is_active(link: &HostLink) -> bool {
    for attempt in 0..WEB_API_PROBE_ATTEMPTS {
        if link
            .require(web_api::SERVICE_NAME, web_api::METHOD_DESCRIBE, b"{}")
            .is_ok()
        {
            return true;
        }
        // No pause after the final refusal: the window is bounded by the
        // attempt count, not one extra interval past it.
        if attempt + 1 < WEB_API_PROBE_ATTEMPTS {
            std::thread::sleep(WEB_API_PROBE_INTERVAL);
        }
    }
    false
}

/// Serves one `'workspaceChanges'` call.
///
/// # Errors
///
/// The dispatch refusal (unknown method, malformed payload, or the
/// service's own error text).
fn serve_workspace_changes(
    state: &ShellState,
    method: u32,
    payload: &[u8],
) -> Result<Vec<u8>, String> {
    let request: Value = if payload.is_empty() {
        json!({})
    } else {
        serde_json::from_slice(payload).map_err(|error| format!("payload must be JSON: {error}"))?
    };
    let reply = match method {
        changes_wire::METHOD_DESCRIBE => json!({
            "plugin": PLUGIN_NAME,
            "service": changes_wire::SERVICE_NAME,
            "abiVersion": ABI_VERSION,
        }),
        changes_wire::METHOD_SUMMARY => {
            let session_id = require_str(&request, "sessionId")?;
            let seq = require_seq(&request, "seq")?;
            let recorder = state
                .recorders
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .get(&session_id)
                .cloned();
            // The absent recorder (disposed or never recorded) answers
            // the empty document — the route maps it to the 404 (the
            // dsh `undefined` arm).
            recorder
                .and_then(|recorder| recorder.summary(seq))
                .map_or_else(|| json!({}), |summary| json!({ "summary": summary }))
        }
        changes_wire::METHOD_DIFF => {
            let session_id = require_str(&request, "sessionId")?;
            let seq = require_seq(&request, "seq")?;
            let index = request
                .get("index")
                .and_then(Value::as_u64)
                .ok_or_else(|| "index must be a non-negative integer".to_owned())?;
            let recorder = state
                .recorders
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .get(&session_id)
                .cloned();
            let diff = match recorder {
                Some(recorder) => recorder.diff(
                    seq,
                    usize::try_from(index).map_err(|error| error.to_string())?,
                )?,
                None => None,
            };
            diff.map_or_else(|| json!({}), |diff| json!({ "diff": diff }))
        }
        changes_wire::METHOD_CAPTURE_BEFORE => {
            let session_id = require_str(&request, "sessionId")?;
            let target_key = require_str(&request, "targetKey")?;
            let recorder = state
                .recorders
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .get(&session_id)
                .cloned();
            // No recorder yet (the session's first mutation arrives
            // before its first turn event): spawn one from the session
            // header's cwd so the capture lands (the dsh waterfall
            // capture precedes any turn event of the same turn).
            let recorder = match recorder {
                Some(recorder) => Some(recorder),
                None => recorder_for_header_cwd(state, &session_id)?,
            };
            let captured = recorder.is_some_and(|recorder| recorder.capture(&target_key));
            json!({ "captured": captured })
        }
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

/// Reads one non-negative integer field (the dsh safe-integer gate).
fn require_seq(request: &Value, name: &str) -> Result<u64, String> {
    request
        .get(name)
        .and_then(Value::as_u64)
        .ok_or_else(|| format!("{name} must be a non-negative integer"))
}

/// Resolves one session's working directory from the stored header and
/// spawns its recorder when the directory is eligible (the dsh
/// `eligible` gate: subagent sessions record nothing).
fn recorder_for_header_cwd(
    state: &ShellState,
    session_id: &str,
) -> Result<Option<Arc<TurnRecorder>>, String> {
    let Some(link) = state.link else {
        return Ok(None);
    };
    // Live sessions answer the header from the meta-only read; cold stored
    // sessions fall back to the balanced cold log. Pulling the whole durable
    // log for one cwd field made the first capture of a long session an
    // O(session length) JSON parse.
    let live_payload = serde_json::to_vec(&json!({
        "id": session_id,
        "includeEvents": false,
        "includeSurface": false,
    }))
    .map_err(|error| format!("header read encode failed: {error}"))?;
    let live_reply = link.require(
        session_persistence::SERVICE_NAME,
        session_persistence::METHOD_SESSION_READ,
        &live_payload,
    );
    let header = if let Ok(reply) = live_reply {
        let document: Value = serde_json::from_slice(&reply)
            .map_err(|error| format!("header read decode failed: {error}"))?;
        document.get("header").cloned().unwrap_or(Value::Null)
    } else {
        let payload = serde_json::to_vec(&json!({
            "id": session_id,
            "includeEvents": false,
        }))
        .map_err(|error| format!("header read encode failed: {error}"))?;
        let reply = link
            .require(
                session_persistence::SERVICE_NAME,
                session_persistence::METHOD_PERSISTED_COLD_READ,
                &payload,
            )
            .map_err(|error| format!("header read failed: {error}"))?;
        let document: Value = serde_json::from_slice(&reply)
            .map_err(|error| format!("header read decode failed: {error}"))?;
        document
            .pointer("/log/header")
            .cloned()
            .unwrap_or(Value::Null)
    };
    let cwd = header.get("cwd").and_then(Value::as_str).map(str::to_owned);
    let origin = header.get("origin").and_then(Value::as_str);
    let depth = header
        .get("delegationDepth")
        .and_then(Value::as_u64)
        .unwrap_or(0);
    // The dsh `eligible` gate: subagent sessions record nothing.
    if origin == Some("subagent") || depth > 0 {
        return Ok(None);
    }
    let Some(cwd) = cwd else {
        return Ok(None);
    };
    Ok(state.recorder_for(session_id, &cwd))
}

/// One `session/event` envelope reduced to the turn edges this listener
/// consumes. Unknown event data is skipped by serde without building a
/// `Value` tree (large assistant/tool events are the common case).
#[derive(serde::Deserialize)]
#[serde(rename_all = "camelCase")]
struct ChangesEventEnvelope {
    session_id: String,
    event: ChangesEventBody,
}

/// The event fields the recorder needs (only `turn/start`/`turn/end`).
#[derive(serde::Deserialize)]
struct ChangesEventBody {
    #[serde(rename = "type", default)]
    kind: Option<String>,
    #[serde(default)]
    data: Option<ChangesTurnData>,
}

/// The turn number carried by a turn edge.
#[derive(serde::Deserialize)]
struct ChangesTurnData {
    #[serde(default)]
    turn: Option<u64>,
}

/// One `session/disposed` envelope (session id only).
#[derive(serde::Deserialize)]
#[serde(rename_all = "camelCase")]
struct ChangesDisposedEnvelope {
    session_id: String,
}

/// Serves one session event (the `session/event` listener): the
/// `turn/start`/`turn/end` arms drive the record loop; a malformed
/// payload is a warning-only diagnostic (one bad event must not end
/// the activation).
fn serve_session_event(state: &ShellState, envelope: &ChangesEventEnvelope) {
    let event_type = envelope.event.kind.as_deref().unwrap_or_default();
    match event_type {
        // `turn/start`: resolve the recorder (the header's cwd read
        // happens here — the recorder exists from the turn's start, so
        // the waterfall captures of the turn land on it) and open the
        // turn.
        "turn/start" => {
            let turn = envelope
                .event
                .data
                .as_ref()
                .and_then(|data| data.turn)
                .unwrap_or(0);
            let recorder = state
                .recorders
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .get(&envelope.session_id)
                .cloned();
            let recorder = recorder.map_or_else(
                || {
                    recorder_for_header_cwd(state, &envelope.session_id)
                        .ok()
                        .flatten()
                },
                Some,
            );
            if let Some(recorder) = recorder {
                recorder.start(turn);
            }
        }
        // `turn/end`: record the turn's changes.
        "turn/end" => {
            let turn = envelope
                .event
                .data
                .as_ref()
                .and_then(|data| data.turn)
                .unwrap_or(0);
            let recorder = state
                .recorders
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .get(&envelope.session_id)
                .cloned();
            if let Some(recorder) = recorder {
                recorder.end(turn);
            }
        }
        _ => {}
    }
}

/// Dispatches one inbound method call.
///
/// # Errors
///
/// Returns the failure the host surfaces as `STATUS_FAILED`.
fn dispatch(state: &ShellState, method: u32, payload: &[u8]) -> Result<Vec<u8>, String> {
    serve_workspace_changes(state, method, payload)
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
        writeln_err("{PLUGIN_NAME}: activation declined (null host vtable)");
        return std::ptr::null_mut();
    };
    let link = HostLink { host: host_value };
    let config_bytes: &[u8] = if config.is_null() || config_len == 0 {
        &[]
    } else {
        // SAFETY: the host contract delivers `config` valid for
        // `config_len` readable bytes for the duration of the call.
        unsafe { std::slice::from_raw_parts(config, config_len) }
    };
    let Ok(config) = config_from(config_bytes) else {
        writeln_err("{PLUGIN_NAME}: activation declined (config decode)");
        return std::ptr::null_mut();
    };
    if declare_events(&link).is_err() {
        writeln_err("{PLUGIN_NAME}: activation declined (event declaration)");
        return std::ptr::null_mut();
    }
    // The git resolution: an unavailable git is a logged downgrade (the
    // dsh `resolveGit` null arm — only file-tool edits are summarized).
    let git = crate::git::GitRunner::locate().ok();
    if git.is_none() {
        writeln_err("workspace-changes: git is unavailable; only file-tool edits are summarized");
    }
    // The D31 grants: the capture and summary consumers reach this
    // artifact's faces without static edges. `builtin-tools` commits
    // before this setup (it declares this crate's inject), so its grant
    // is unconditional and a refusal declines the activation loudly —
    // the plugin without its consumers is dead weight (the 22h/18d
    // judgment).
    if link
        .grant("builtin-tools", changes_wire::SERVICE_NAME)
        .is_err()
    {
        writeln_err("{PLUGIN_NAME}: activation declined (builtin-tools grant)");
        return std::ptr::null_mut();
    }
    // `webApi` is optional: the web bundle may mount it after this
    // artifact and the TUI never mounts it. Probe the bounded window
    // first; absence skips the grant, while a face that answered the
    // probe must accept the grant or the setup declines fail-closed.
    if web_api_is_active(&link)
        && let Err(reason) = link.grant(web_api::SERVICE_NAME, changes_wire::SERVICE_NAME)
    {
        writeln_err(&format!(
            "{PLUGIN_NAME}: activation declined (webApi grant refused: {reason})"
        ));
        return std::ptr::null_mut();
    }
    let state = Box::new(ShellState {
        link: Some(link),
        config,
        git,
        recorders: Mutex::new(BTreeMap::new()),
        temp_root: std::env::temp_dir().to_string_lossy().into_owned(),
    });
    Box::into_raw(state).cast::<std::os::raw::c_void>()
}

/// One stderr line (the activation diagnostics surface; the ABI has no
/// refusal-text channel, so every declined setup names its reason).
fn writeln_err(text: &str) {
    let rendered = text.replace("{PLUGIN_NAME}", PLUGIN_NAME);
    let mut sink = std::io::stderr();
    let _ = writeln!(sink, "{rendered}");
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
        unsafe { std::slice::from_raw_parts(in_data, in_len) }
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
    out: *mut u8,
    cap: usize,
    out_len: *mut usize,
) -> i32 {
    if handle.is_null() {
        return STATUS_FAILED;
    }
    // SAFETY: the handle was produced by `setup` and stays valid until
    // `teardown`; the host serializes calls per the export-table
    // contract.
    let state = unsafe { &*(handle.cast::<ShellState>()) };
    let bytes: &[u8] = if in_len == 0 || in_data.is_null() {
        &[]
    } else {
        // SAFETY: the host delivers `in_data` valid for `in_len` bytes.
        unsafe { std::slice::from_raw_parts(in_data, in_len) }
    };
    match event {
        EVENT_SESSION_EVENT => {
            if let Ok(envelope) = serde_json::from_slice::<ChangesEventEnvelope>(bytes) {
                serve_session_event(state, &envelope);
            }
        }
        EVENT_SESSION_DISPOSED => {
            if let Ok(envelope) = serde_json::from_slice::<ChangesDisposedEnvelope>(bytes) {
                state.forget(&envelope.session_id);
            }
        }
        _ => return STATUS_FAILED,
    }
    // SAFETY: host buffer contract.
    let _ = unsafe { write_out(br#"{"observed":true}"#, out, cap, out_len) };
    STATUS_OK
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
    let state = unsafe { Box::from_raw(handle.cast::<ShellState>()) };
    // Every recorder disposes: the shell threads join and the scratch
    // directories go (the dsh effect teardown arm).
    let taken = std::mem::take(
        &mut *state
            .recorders
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner),
    );
    let recorders: Vec<Arc<TurnRecorder>> = taken.into_values().collect();
    for recorder in recorders {
        recorder.dispose();
    }
    drop(state);
}

/// Export table for the `fr-changes` dylib artifact.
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
    use super::{INJECTED_SERVICES, setup, teardown};
    use dougong_abi::{HostExports, STATUS_CAPACITY, STATUS_FAILED, STATUS_OK, write_out};
    use fr_wire::services::{session_persistence, web_api, workspace_changes};
    use serde_json::{Value, json};
    use std::ffi::c_void;
    use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
    use std::sync::{Arc, Mutex};

    /// The setup config: all five bounds at their dsh defaults.
    const CONFIG: &[u8] = br#"{
        "timeout-ms": 30000,
        "output-max-bytes": 8388608,
        "max-files": 500,
        "max-file-bytes": 2097152,
        "diff-timeout-ms": 100
    }"#;

    /// The fake host: answers the activation-time event declaration,
    /// scripts when `webApi` starts answering the probe, and records
    /// every grant. The probe count and the grant refusal are atomic so
    /// the host matches the vtable's concurrent-call contract.
    struct TestHost {
        /// The probe count at which `webApi` starts answering;
        /// `usize::MAX` keeps it absent for the whole window.
        web_api_active_after: usize,
        /// Every `webApi` describe probe, in order.
        probes: AtomicUsize,
        /// Refuses the `webApi` grant even after a successful probe.
        refuse_web_api_grant: AtomicBool,
        /// Every grant the shell issued, in call order.
        grants: Mutex<Vec<(String, String)>>,
    }

    impl TestHost {
        fn new(web_api_active_after: usize) -> Arc<Self> {
            Arc::new(Self {
                web_api_active_after,
                probes: AtomicUsize::new(0),
                refuse_web_api_grant: AtomicBool::new(false),
                grants: Mutex::new(Vec::new()),
            })
        }

        fn probe_count(&self) -> usize {
            self.probes.load(Ordering::Acquire)
        }

        fn grants(&self) -> Vec<(String, String)> {
            self.grants
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .clone()
        }

        fn granted(&self, target: &str) -> bool {
            self.grants().iter().any(|(granted_target, service)| {
                granted_target == target && service == workspace_changes::SERVICE_NAME
            })
        }
    }

    /// Writes one JSON reply through the vtable buffer protocol.
    unsafe fn reply(value: &Value, out: *mut u8, cap: usize, len: *mut usize) -> i32 {
        let bytes = serde_json::to_vec(value).unwrap_or_default();
        // SAFETY: the host buffer contract provides `cap` writable bytes
        // at `out` and a writable `len` slot.
        if unsafe { write_out(&bytes, out, cap, len) } {
            STATUS_OK
        } else {
            STATUS_CAPACITY
        }
    }

    /// The `require` vtable entry: the event declaration succeeds, the
    /// `webApi` describe probe follows the script, everything else
    /// fails closed.
    unsafe extern "C" fn host_require(
        host: *mut c_void,
        service: *const u8,
        service_len: usize,
        method: u32,
        _in_data: *const u8,
        _in_len: usize,
        out_buf: *mut u8,
        cap: usize,
        out_len: *mut usize,
    ) -> i32 {
        // SAFETY: the harness installs a live `TestHost` at `host`.
        let state = unsafe { &*host.cast::<TestHost>() };
        // SAFETY: the vtable contract keeps the service name readable for
        // its declared length.
        let service =
            unsafe { String::from_utf8_lossy(std::slice::from_raw_parts(service, service_len)) };
        match (service.as_ref(), method) {
            (
                session_persistence::SERVICE_NAME,
                session_persistence::METHOD_DECLARE_EVENT_TYPES_ENSURE,
            ) => {
                // SAFETY: buffer protocol.
                unsafe { reply(&json!({ "declared": 1 }), out_buf, cap, out_len) }
            }
            (web_api::SERVICE_NAME, web_api::METHOD_DESCRIBE) => {
                let probe = state.probes.fetch_add(1, Ordering::AcqRel) + 1;
                if probe >= state.web_api_active_after {
                    // SAFETY: buffer protocol.
                    unsafe {
                        reply(
                            &json!({ "plugin": "fr-web-api", "service": "webApi" }),
                            out_buf,
                            cap,
                            out_len,
                        )
                    }
                } else {
                    // SAFETY: buffer protocol.
                    let _ = unsafe {
                        write_out(
                            br#"{"error":"webApi is not active yet"}"#,
                            out_buf,
                            cap,
                            out_len,
                        )
                    };
                    STATUS_FAILED
                }
            }
            _ => STATUS_FAILED,
        }
    }

    /// The `grant` vtable entry: records every grant and scripts the
    /// post-probe `webApi` refusal.
    unsafe extern "C" fn host_grant(
        host: *mut c_void,
        target: *const u8,
        target_len: usize,
        granted: *const u8,
        granted_len: usize,
    ) -> i32 {
        // SAFETY: the harness installs a live `TestHost` at `host`.
        let state = unsafe { &*host.cast::<TestHost>() };
        // SAFETY: the name buffers are readable for their declared lengths.
        let target =
            unsafe { String::from_utf8_lossy(std::slice::from_raw_parts(target, target_len)) };
        // SAFETY: same contract as `target`.
        let granted =
            unsafe { String::from_utf8_lossy(std::slice::from_raw_parts(granted, granted_len)) };
        state
            .grants
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .push((target.clone().into_owned(), granted.into_owned()));
        if target == web_api::SERVICE_NAME && state.refuse_web_api_grant.load(Ordering::Acquire) {
            return STATUS_FAILED;
        }
        STATUS_OK
    }

    /// Runs the real `setup` entry against the fake host.
    fn run_setup(host: &Arc<TestHost>) -> *mut c_void {
        let exports = HostExports {
            host_handle: Arc::as_ptr(host).cast_mut().cast::<c_void>(),
            require: host_require,
            grant: host_grant,
            ..fr_wire::vtable::inert_host_exports()
        };
        // SAFETY: the vtable and config outlive the synchronous setup call.
        unsafe { setup(&raw const exports, CONFIG.as_ptr(), CONFIG.len()) }
    }

    /// Tears down one setup product.
    fn run_teardown(handle: *mut c_void) {
        // SAFETY: `handle` is the matching `run_setup` product, consumed
        // exactly once here.
        unsafe { teardown(handle) };
    }

    #[test]
    fn changes_setup_grants_an_active_web_api() {
        let host = TestHost::new(3);
        let handle = run_setup(&host);
        assert!(
            !handle.is_null(),
            "an active webApi keeps the activation alive"
        );
        run_teardown(handle);
        assert!(
            host.probe_count() >= 3,
            "the probe retries until webApi answers: {}",
            host.probe_count()
        );
        assert!(
            host.granted("builtin-tools"),
            "the builtin-tools grant is unconditional: {:?}",
            host.grants()
        );
        assert!(
            host.granted(web_api::SERVICE_NAME),
            "an active webApi receives the D31 grant: {:?}",
            host.grants()
        );
    }

    #[test]
    fn changes_setup_tolerates_an_absent_web_api() {
        let host = TestHost::new(usize::MAX);
        let handle = run_setup(&host);
        assert!(
            !handle.is_null(),
            "an absent webApi is a skip, not an activation refusal"
        );
        run_teardown(handle);
        assert_eq!(
            host.probe_count(),
            10,
            "the absent probe stops at the bounded attempt count"
        );
        assert!(
            host.granted("builtin-tools"),
            "the builtin-tools grant still lands: {:?}",
            host.grants()
        );
        assert!(
            !host.granted(web_api::SERVICE_NAME),
            "an absent webApi is never granted: {:?}",
            host.grants()
        );
        assert!(
            !INJECTED_SERVICES.contains(&web_api::SERVICE_NAME),
            "webApi must not be a static inject edge (the TUI mounts none)"
        );
    }

    #[test]
    fn changes_setup_declines_when_the_active_web_api_refuses_the_grant() {
        let host = TestHost::new(1);
        host.refuse_web_api_grant.store(true, Ordering::Release);
        let handle = run_setup(&host);
        assert!(
            handle.is_null(),
            "a refused grant after a successful probe declines the setup"
        );
    }
}
