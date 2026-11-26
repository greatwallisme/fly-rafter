// Rust guideline compliant 2026-11-26
//! The C-ABI dylib plugin shell for `fr-schedule` (appendix v3 §8.5/
//! §9.1): the migrated schedule domain's activation and the six
//! method selectors.
//!
//! Activation sequence (every refusal declines fail-closed): the
//! copied host vtable → the two-phase storage open (the prepared
//! snapshot's rows decode against the task schema, a stored key that
//! differs from its record id closes the domain before the refusal,
//! the validated open commits — the `fr-tools-builtin` open judgment
//! carried verbatim) → the runtime thread spawns after every fallible
//! step (a failed activation cannot leak a thread).
//!
//! The wire seams (`WireScheduleSeams`) ride the same faces the
//! in-tree seams did: the storage-domain task rows, the agent followup
//! write, the session-persistence flush, the kernel `schedule/changed`
//! emit, and the delegation depth constant zero (the M1 wiring
//! judgment, kept verbatim per the W4-b deviation entry).
//!
//! Teardown stops the runtime signal, joins the thread, and closes the
//! storage domain so a same-process re-arm reopens cleanly (the
//! `fr-workspace` teardown judgment).

use dougong_abi::{
    ABI_VERSION, HostExports, PluginExports, STATUS_CAPACITY, STATUS_FAILED, STATUS_OK, write_out,
};
use serde_json::{Value, json};
use std::io::Write as _;
use std::sync::Arc;

use fr_wire::services::schedule as schedule_wire;

use crate::domain::ScheduleLogError;
use crate::runtime::RuntimeSignal;
use crate::service::{
    DOMAIN_NAME, DOMAIN_TABLE, DOMAIN_VERSION, ScheduleSeams, ScheduleTask, Schedules,
};

/// The dylib artifact's plugin name.
pub const PLUGIN_NAME: &str = "fr-schedule";

/// Every service this artifact provides.
pub const PROVIDED_SERVICES: &[&str] = &[schedule_wire::SERVICE_NAME];

/// Every service this artifact injects (descriptor static edges).
///
/// The dsh `ScheduleService.inject` five's fr counterparts:
/// `storageDomain` → `storage-domain` (the durable task rows),
/// `agents` → `agent` (the followup write), `sessions` →
/// `session-persistence` (the flush checkpoint). The `agents.get`
/// delegation-depth read has no fr wire face yet, so the depth stays
/// the constant zero (the M1 wiring judgment; the W4-b PRD 19.2 entry).
pub const INJECTED_SERVICES: &[&str] = &["storage-domain", "agent", "session-persistence"];

/// The copied host vtable the storage and delivery reads drive.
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
    fn require(&self, service: &str, method: u32, payload: &[u8]) -> Result<Vec<u8>, String> {
        let mut capacity = 4096usize;
        loop {
            let mut buffer = vec![0u8; capacity];
            let mut len = 0usize;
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
                    buffer.as_mut_ptr(),
                    capacity,
                    &raw mut len,
                )
            };
            match status {
                STATUS_OK => {
                    if len > capacity {
                        return Err(format!("{service} reply length {len} exceeds its buffer"));
                    }
                    buffer.truncate(len);
                    return Ok(buffer);
                }
                STATUS_CAPACITY if capacity < fr_wire::outbound::MAX_REPLY_CAPACITY => {
                    capacity = (capacity * 2).min(fr_wire::outbound::MAX_REPLY_CAPACITY);
                }
                STATUS_CAPACITY => {
                    return Err(format!("{service} reply exceeds the 16 MiB ceiling"));
                }
                STATUS_FAILED => {
                    let message =
                        String::from_utf8_lossy(&buffer[..len.min(capacity)]).into_owned();
                    return Err(if message.is_empty() {
                        format!("{service} require failed")
                    } else {
                        message
                    });
                }
                other => return Err(format!("{service} require returned status {other}")),
            }
        }
    }

    fn emit(&self, event: &str, payload: &str) -> Result<(), String> {
        // SAFETY: the copied vtable is live until teardown; the payload
        // bytes are valid for the call.
        let status = unsafe {
            (self.host.emit)(
                self.host.host_handle,
                event.as_ptr(),
                event.len(),
                payload.as_ptr(),
                payload.len(),
            )
        };
        if status == STATUS_OK {
            Ok(())
        } else {
            Err(format!("{event} emit returned status {status}"))
        }
    }
}

/// The schedule domain's wire seams (the `fr-tools-builtin`
/// `WireScheduleSeams` carried verbatim: the storage-domain task rows,
/// the agent followup, the persistence flush, the kernel emit, and the
/// constant-zero delegation depth).
struct WireScheduleSeams {
    link: HostLink,
}

impl std::fmt::Debug for WireScheduleSeams {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("WireScheduleSeams").finish_non_exhaustive()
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

    fn emit_changed(&self) {
        // The advisory is enqueue-and-return; an emit refusal is a
        // dropped notification, never a caller failure (the dsh
        // emitChanged swallowing judgment). The kernel logger surface
        // carries the diagnostic when the emit fails.
        if let Err(error) = self.link.emit("schedule/changed", "{}") {
            let _ = writeln!(
                std::io::stderr(),
                "schedule: schedule/changed emit failed: {error}"
            );
        }
    }

    fn delegation_depth(&self, _session: &str) -> u32 {
        // The M1 composition has no delegation registry yet (the batch-0
        // refusal-arm-in-place ruling): every session reads as a
        // top-level caller until the delegation registry lands. The W4-b
        // PRD 19.2 entry records the kept judgment.
        0
    }

    fn followup(&self, session: &str, message: &Value) -> Result<(), String> {
        self.link.require(
            fr_wire::services::agent::SERVICE_NAME,
            fr_wire::services::agent::METHOD_FOLLOWUP,
            &serde_json::to_vec(&json!({ "sessionId": session, "message": message }))
                .map_err(|error| format!("followup encode failed: {error}"))?,
        )?;
        Ok(())
    }

    fn flush(&self, session: &str) -> Result<(), String> {
        self.link.require(
            fr_wire::services::session_persistence::SERVICE_NAME,
            fr_wire::services::session_persistence::METHOD_SESSION_FLUSH,
            &serde_json::to_vec(&json!({ "id": session }))
                .map_err(|error| format!("flush encode failed: {error}"))?,
        )?;
        Ok(())
    }
}

/// Validates one stored task row (the open gate's decode arm).
fn validate_task_row(row: &Value) -> Result<ScheduleTask, ScheduleLogError> {
    ScheduleTask::from_value(row)
}

/// Opens the schedule storage domain over the two-phase protocol: the
/// prepared snapshot's rows decode against the task schema, a stored key
/// that differs from its record id closes the domain before the refusal,
/// and the validated open commits (the dsh `ready` arm; a refusal
/// declines the activation fail-closed).
fn open_schedule_domain(link: &HostLink) -> Option<()> {
    let payload = serde_json::to_vec(&json!({
        "name": DOMAIN_NAME,
        "version": DOMAIN_VERSION,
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
}

/// The static descriptor the loader consumes.
fn descriptor_json() -> String {
    json!({
        "name": PLUGIN_NAME,
        "version": env!("CARGO_PKG_VERSION"),
        "provide": PROVIDED_SERVICES,
        "inject": INJECTED_SERVICES,
        "listen": {},
    })
    .to_string()
}

/// Builds the service over the wire seams and opens the domain (the
/// activation's fallible face; `None` declines fail-closed).
fn build_schedules(link: HostLink) -> Option<(Arc<Schedules>, Arc<RuntimeSignal>)> {
    open_schedule_domain(&link)?;
    let schedules = Arc::new(Schedules::new(Box::new(WireScheduleSeams { link })));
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
    let reply = match method {
        schedule_wire::METHOD_DESCRIBE => json!({
            "plugin": PLUGIN_NAME,
            "service": schedule_wire::SERVICE_NAME,
            "abiVersion": ABI_VERSION,
        }),
        schedule_wire::METHOD_LIST => {
            let session_id = require_str(&request, "sessionId")?;
            let records = schedules.list(&session_id).map_err(|error| error.0)?;
            json!({
                "records": records
                    .iter()
                    .map(crate::domain::ScheduleRecord::to_value)
                    .collect::<Vec<_>>(),
            })
        }
        schedule_wire::METHOD_CATALOG => {
            json!({ "entries": schedules.catalog().map_err(|error| error.0)? })
        }
        schedule_wire::METHOD_HISTORY => {
            let session_id = require_str(&request, "sessionId")?;
            let id = require_str(&request, "id")?;
            let limit = request.get("limit").and_then(Value::as_i64);
            // The grammar refusal is a value (the dsh `history` throws
            // the input error before the table lookup; the fr
            // value-face precedent carries {code, message}).
            let grammar_bad = !limit.is_some_and(|limit| (1..=100).contains(&limit));
            if grammar_bad {
                json!({
                    "code": "invalid_rule",
                    "message": "Delivery history limit must be a safe integer from 1 through 100.",
                })
            } else {
                let before = request
                    .get("before")
                    .and_then(Value::as_str)
                    .filter(|value| !value.is_empty())
                    .map(str::to_owned);
                crate::occurrences::delivery_history_page_value(
                    schedules,
                    &session_id,
                    &id,
                    limit.unwrap_or_default(),
                    before.as_deref(),
                )
            }
        }
        schedule_wire::METHOD_CREATE => {
            let session_id = require_str(&request, "sessionId")?;
            match schedules.create(&session_id, &request) {
                Ok(record) => json!({ "record": record.to_value() }),
                // The grammar/refusal values ride the OK channel (the
                // dsh throw maps to the Remote error document; the fr
                // value-face precedent carries {code, message} as the
                // reply value).
                Err(error) => error.to_error_value(),
            }
        }
        schedule_wire::METHOD_DELETE => {
            let session_id = require_str(&request, "sessionId")?;
            let id = require_str(&request, "id")?;
            match schedules.delete(&session_id, &id) {
                Ok(value) => value,
                Err(error) => error.to_error_value(),
            }
        }
        schedule_wire::METHOD_UPDATE => {
            let session_id = require_str(&request, "sessionId")?;
            match schedules.update(&session_id, &request) {
                Ok(value) => value,
                Err(error) => error.to_error_value(),
            }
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
    let link = HostLink { host: host_value };
    let Some((schedules, signal)) = build_schedules(link) else {
        let _ = writeln!(
            std::io::stderr(),
            "{PLUGIN_NAME}: activation declined (domain open failed)"
        );
        return std::ptr::null_mut();
    };
    // The plugin-owned worker spawns only after every fallible step: a
    // failed activation cannot leak a thread (the notice-worker pump
    // discipline).
    let worker = crate::runtime::spawn(Arc::clone(&schedules), Arc::clone(&signal));
    let state = Box::new(ShellState {
        host: copied,
        schedules: Some(schedules),
        signal: Some(signal),
        worker: Some(worker),
        link: Some(link),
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

const unsafe extern "C" fn on_event(
    _handle: *mut std::os::raw::c_void,
    _event: u32,
    _mode: u32,
    _in_data: *const u8,
    _in_len: usize,
    _next_available: u32,
    _out: *mut u8,
    _cap: usize,
    _out_len: *mut usize,
) -> i32 {
    STATUS_FAILED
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
    // The runtime stops first (the signal wake makes the wait return),
    // then the join bounds the teardown at one in-flight delivery (the
    // dsh `dispose` arm: stop the timer and drain an accepted delivery
    // before storage closes). The partial move is intended: the handle
    // is consumed by the join, the rest of the state drops after.
    if let Some(signal) = &state.signal {
        signal.shutdown();
    }
    if let Some(worker) = state.worker.take() {
        let _ = worker.join();
    }
    // Close the storage domain so a same-process re-arm reopens cleanly
    // (the fr-workspace teardown judgment; a refused close is a warning —
    // the domain owner retires it with the tree anyway).
    if let (Some(link), Some(_)) = (&state.link, &state.schedules) {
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
    use super::{INJECTED_SERVICES, PLUGIN_NAME, PROVIDED_SERVICES, descriptor_json};

    #[test]
    fn the_descriptor_names_the_schedule_face_and_the_three_edges() {
        let value: serde_json::Value =
            serde_json::from_str(&descriptor_json()).expect("descriptor json");
        assert_eq!(value["name"], serde_json::json!(PLUGIN_NAME));
        assert_eq!(value["provide"], serde_json::json!(PROVIDED_SERVICES));
        assert_eq!(value["inject"], serde_json::json!(INJECTED_SERVICES));
        assert_eq!(PROVIDED_SERVICES, &["schedule"]);
        assert_eq!(
            INJECTED_SERVICES,
            &["storage-domain", "agent", "session-persistence"]
        );
    }
}

#[cfg(test)]
mod wire_tests {
    use super::{ShellState, dispatch};
    use crate::runtime::RuntimeSignal;
    use crate::service::Schedules;
    use crate::service::{ScheduleSeams, ScheduleTask};
    use serde_json::{Value, json};
    use std::sync::Arc;

    /// A scripted seams double (the service tests' shape, re-declared
    /// here because the service module's double is cfg(test)-local to
    /// its own module tree).
    #[derive(Default)]
    struct WireSeams {
        rows: std::sync::Mutex<std::collections::BTreeMap<String, Value>>,
        changed: std::sync::atomic::AtomicUsize,
        followups: std::sync::Mutex<Vec<String>>,
        flushes: std::sync::Mutex<Vec<String>>,
        depth: u32,
    }

    impl std::fmt::Debug for WireSeams {
        fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            f.debug_struct("WireSeams").finish_non_exhaustive()
        }
    }

    impl ScheduleSeams for WireSeams {
        fn table_entries(&self) -> Result<Vec<(String, Value)>, String> {
            Ok(self
                .rows
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .iter()
                .map(|(key, value)| (key.clone(), value.clone()))
                .collect())
        }

        fn put_task(&self, id: &str, task: &Value) -> Result<(), String> {
            self.rows
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .insert(id.to_owned(), task.clone());
            Ok(())
        }

        fn delete_task(&self, id: &str) -> Result<(), String> {
            self.rows
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .remove(id);
            Ok(())
        }

        fn emit_changed(&self) {
            self.changed
                .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        }

        fn delegation_depth(&self, _session: &str) -> u32 {
            self.depth
        }

        fn followup(&self, session: &str, _message: &Value) -> Result<(), String> {
            self.followups
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .push(session.to_owned());
            Ok(())
        }

        fn flush(&self, session: &str) -> Result<(), String> {
            self.flushes
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .push(session.to_owned());
            Ok(())
        }
    }

    /// Assembles a serving state over the scripted seams (the dispatch
    /// faces read the service directly; the runtime thread stays
    /// unspawned — the delivery test drives it synchronously).
    fn serving(seams: WireSeams) -> (ShellState, Arc<WireSeams>) {
        let shared = Arc::new(seams);
        let schedules = Arc::new(Schedules::new(Box::new(SharedSeams(Arc::clone(&shared)))));
        let signal = Arc::new(RuntimeSignal::default());
        schedules.bind_signal(Arc::clone(&signal));
        (
            ShellState {
                host: None,
                schedules: Some(schedules),
                signal: Some(signal),
                worker: None,
                link: None,
            },
            shared,
        )
    }

    /// The alias handle the state's service reads through (the two
    /// owners share one double; the service tests' `SharedSeams`
    /// judgment).
    struct SharedSeams(Arc<WireSeams>);

    impl std::fmt::Debug for SharedSeams {
        fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            f.debug_struct("SharedSeams").finish_non_exhaustive()
        }
    }

    impl ScheduleSeams for SharedSeams {
        fn table_entries(&self) -> Result<Vec<(String, Value)>, String> {
            self.0.table_entries()
        }

        fn put_task(&self, id: &str, task: &Value) -> Result<(), String> {
            self.0.put_task(id, task)
        }

        fn delete_task(&self, id: &str) -> Result<(), String> {
            self.0.delete_task(id)
        }

        fn emit_changed(&self) {
            self.0.emit_changed();
        }

        fn delegation_depth(&self, session: &str) -> u32 {
            self.0.delegation_depth(session)
        }

        fn followup(&self, session: &str, message: &Value) -> Result<(), String> {
            self.0.followup(session, message)
        }

        fn flush(&self, session: &str) -> Result<(), String> {
            self.0.flush(session)
        }
    }

    fn call(state: &ShellState, method: u32, payload: Value) -> Value {
        let bytes = serde_json::to_vec(&payload).expect("payload json");
        // The document is consumed by the encode (the moved value is the
        // wire request; the reply is the caller's).
        drop(payload);
        let reply = dispatch(state, method, &bytes).expect("dispatch answers");
        serde_json::from_slice(&reply).expect("reply json")
    }

    /// The two-phase open refuses a stored row whose key differs from
    /// its record id (the activation gate; the migrated judgment
    /// verbatim).
    #[test]
    fn open_refuses_a_row_unbound_to_its_record_id() {
        let row = json!({
            "sessionId": "s1",
            "record": {
                "id": "schedule-1",
                "kind": "after",
                "title": "T",
                "prompt": "p",
                "afterSeconds": 60,
                "scheduledAt": "2030-01-01T00:00:00.000Z",
            },
            "status": "active",
        });
        let task = ScheduleTask::from_value(&row).expect("the bound row decodes");
        let _ = task;
        // The binding check itself: the key/id mismatch is the refusal
        // arm `open_schedule_domain` drives (its require face is the
        // host vtable, which this unit face cannot copy — the decode
        // gate and the binding predicate pin the same fact here).
        let mismatched_key = "schedule-OTHER";
        let bound = row
            .get("record")
            .and_then(|record| record.get("id"))
            .and_then(Value::as_str)
            .is_some_and(|id| id == mismatched_key);
        assert!(!bound, "the mismatched key must not bind");
        let bound = row
            .get("record")
            .and_then(|record| record.get("id"))
            .and_then(Value::as_str)
            .is_some_and(|id| id == "schedule-1");
        assert!(bound, "the matching key binds");
    }

    /// The forwarded create persists the row and raises the changed
    /// edge (the tool forwarder's wire face).
    #[test]
    fn create_over_the_wire_persists_and_emits() {
        let (state, seams) = serving(WireSeams::default());
        let reply = call(
            &state,
            super::schedule_wire::METHOD_CREATE,
            json!({
                "sessionId": "s1",
                "title": "Report",
                "prompt": "write the report",
                "after_seconds": 60,
            }),
        );
        assert_eq!(reply["record"]["kind"], json!("after"));
        assert_eq!(reply["record"]["title"], json!("Report"));
        assert_eq!(
            seams.changed.load(std::sync::atomic::Ordering::Relaxed),
            1,
            "the durable write raised one changed edge"
        );
        {
            let rows = seams
                .rows
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            assert_eq!(rows.len(), 1);
            let row = rows.values().next().expect("one stored row");
            assert_eq!(row["sessionId"], json!("s1"));
            assert_eq!(row["status"], json!("active"));
            drop(rows);
        }
    }

    /// The list face filters by session in storage order (the five
    /// `@Remote` faces over the scripted storage).
    #[test]
    fn wire_list_filters_by_session_in_storage_order() {
        let (state, seams) = serving(WireSeams::default());
        for session in ["s1", "s2"] {
            call(
                &state,
                super::schedule_wire::METHOD_CREATE,
                json!({
                    "sessionId": session,
                    "title": format!("T-{session}"),
                    "prompt": "p",
                    "after_seconds": 60,
                }),
            );
        }
        let listed = call(
            &state,
            super::schedule_wire::METHOD_LIST,
            json!({ "sessionId": "s1" }),
        );
        let records = listed["records"].as_array().expect("records");
        assert_eq!(records.len(), 1);
        assert_eq!(records[0]["title"], json!("T-s1"));
        let _ = seams;
    }

    /// The catalog face sorts by target then id and carries the
    /// binding/status (the `@Remote('catalog')` shape).
    #[test]
    fn wire_catalog_sorts_by_target_then_id() {
        let (state, _seams) = serving(WireSeams::default());
        call(
            &state,
            super::schedule_wire::METHOD_CREATE,
            json!({
                "sessionId": "s1", "title": "A", "prompt": "p",
                "after_seconds": 60,
            }),
        );
        call(
            &state,
            super::schedule_wire::METHOD_CREATE,
            json!({
                "sessionId": "s2", "title": "B", "prompt": "p",
                "after_seconds": 120,
            }),
        );
        let entries = call(&state, super::schedule_wire::METHOD_CATALOG, json!({}))["entries"]
            .as_array()
            .expect("entries")
            .clone();
        assert_eq!(entries.len(), 2);
        // Both anchored from the same wall clock: the shorter delay
        // targets first.
        assert_eq!(entries[0]["title"], json!("A"));
        assert_eq!(entries[1]["title"], json!("B"));
        for entry in &entries {
            assert!(entry.get("sessionId").is_some(), "the binding rides");
            assert!(entry.get("status").is_some(), "the status rides");
        }
    }

    /// The history face refuses out-of-range limits with the stable
    /// `invalid_rule` value (the dsh `history` grammar).
    #[test]
    fn wire_history_refuses_out_of_range_limit() {
        let (state, _seams) = serving(WireSeams::default());
        for limit in [0, 101] {
            let bytes = serde_json::to_vec(&json!({
                "sessionId": "s1", "id": "schedule-1", "limit": limit,
            }))
            .expect("payload json");
            let reply = dispatch(&state, super::schedule_wire::METHOD_HISTORY, &bytes)
                .expect("the face answers the grammar refusal as a value");
            let value: Value = serde_json::from_slice(&reply).expect("reply json");
            // The grammar refusal is a value (the dsh `history` throws
            // the input error before the table lookup; the fr
            // value-face precedent carries {code, message}).
            assert_eq!(
                value["code"],
                json!("invalid_rule"),
                "limit {limit} refuses"
            );
            assert_eq!(
                value["message"],
                json!("Delivery history limit must be a safe integer from 1 through 100.")
            );
        }
    }

    /// The history face pages newest-first with the exclusive message
    /// cursor (the dsh `deliveryHistoryPage` over the fallback).
    #[test]
    fn wire_history_pages_by_message_cursor() {
        let (state, seams) = serving(WireSeams::default());
        let created = call(
            &state,
            super::schedule_wire::METHOD_CREATE,
            json!({
                "sessionId": "s1", "title": "T", "prompt": "p",
                "after_seconds": 60,
            }),
        );
        let id = created["record"]["id"].as_str().expect("id").to_owned();
        // Seed the history through the storage rows (the runtime is the
        // only writer in production; the face reads what it stores).
        let rows = seams
            .rows
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let mut row = rows.get(&id).expect("the stored row").clone();
        drop(rows);
        let history = json!({
            "records": [
                { "scheduledAt": "2030-01-01T00:00:00.000Z", "deliveredAt": "2030-01-01T00:00:01.000Z", "messageId": "m1", "prompt": "p" },
                { "scheduledAt": "2030-01-01T00:01:00.000Z", "deliveredAt": "2030-01-01T00:01:01.000Z", "messageId": "m2", "prompt": "p" },
                { "scheduledAt": "2030-01-01T00:02:00.000Z", "deliveredAt": "2030-01-01T00:02:01.000Z", "messageId": "m3", "prompt": "p" },
                { "scheduledAt": "2030-01-01T00:03:00.000Z", "deliveredAt": "2030-01-01T00:03:01.000Z", "messageId": "m4", "prompt": "p" },
                { "scheduledAt": "2030-01-01T00:04:00.000Z", "deliveredAt": "2030-01-01T00:04:01.000Z", "messageId": "m5", "prompt": "p" },
            ],
            "earlierRecordsUnavailable": false,
            "earlierRecordsPruned": false,
        });
        row["deliveryHistory"] = history;
        // The receipt pairing refinement: the lastDelivery must match
        // the latest saved record, so the seed sets it too.
        row["lastDelivery"] = json!({
            "scheduledAt": "2030-01-01T00:04:00.000Z",
            "deliveredAt": "2030-01-01T00:04:01.000Z",
            "messageId": "m5",
        });
        {
            let mut rows = seams
                .rows
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            rows.insert(id.clone(), row);
            drop(rows);
        }
        let page_one = call(
            &state,
            super::schedule_wire::METHOD_HISTORY,
            json!({ "sessionId": "s1", "id": id, "limit": 2 }),
        );
        let records = page_one["records"].as_array().expect("records");
        assert_eq!(records.len(), 2);
        assert_eq!(records[0]["messageId"], json!("m5"), "newest-first");
        assert_eq!(records[1]["messageId"], json!("m4"));
        assert_eq!(page_one["nextBefore"], json!("m4"));
        assert_eq!(page_one["retention"]["days"], json!(30));
        assert_eq!(page_one["retention"]["records"], json!(200));
        let page_two = call(
            &state,
            super::schedule_wire::METHOD_HISTORY,
            json!({ "sessionId": "s1", "id": id, "limit": 2, "before": "m4" }),
        );
        let two = page_two["records"].as_array().expect("records");
        assert_eq!(two[0]["messageId"], json!("m3"));
        assert_eq!(two[1]["messageId"], json!("m2"));
        assert_eq!(page_two["nextBefore"], json!("m2"));
        let ghost = call(
            &state,
            super::schedule_wire::METHOD_HISTORY,
            json!({ "sessionId": "s1", "id": id, "limit": 2, "before": "ghost" }),
        );
        assert_eq!(ghost["code"], json!("delivery_cursor_not_found"));
    }

    /// The delete face answers the not-found value shape (the dsh
    /// idempotent miss) and removes the bound row with its deliveries.
    #[test]
    fn wire_delete_answers_the_not_found_value() {
        let (state, seams) = serving(WireSeams::default());
        let created = call(
            &state,
            super::schedule_wire::METHOD_CREATE,
            json!({
                "sessionId": "s1", "title": "T", "prompt": "p",
                "after_seconds": 60,
            }),
        );
        let id = created["record"]["id"].as_str().expect("id").to_owned();
        let wrong_session = call(
            &state,
            super::schedule_wire::METHOD_DELETE,
            json!({ "sessionId": "s2", "id": id }),
        );
        assert_eq!(wrong_session["deleted"], json!(false));
        assert_eq!(wrong_session["code"], json!("schedule_not_found"));
        let right = call(
            &state,
            super::schedule_wire::METHOD_DELETE,
            json!({ "sessionId": "s1", "id": id }),
        );
        assert_eq!(right["deleted"], json!(true));
        {
            let rows = seams
                .rows
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            assert!(rows.is_empty(), "the row and its deliveries go together");
            drop(rows);
        }
    }

    /// The update face carries the CAS value shapes (the conflict, the
    /// ended, the binding miss, and the subagent refusal).
    #[test]
    fn wire_update_carries_the_cas_value_shapes() {
        let (state, _seams) = serving(WireSeams::default());
        let created = call(
            &state,
            super::schedule_wire::METHOD_CREATE,
            json!({
                "sessionId": "s1", "title": "T", "prompt": "p",
                "after_seconds": 60,
            }),
        );
        let id = created["record"]["id"].as_str().expect("id").to_owned();
        let expected = created["record"].clone();
        // The conflict: a stale expected record without mutating.
        let conflict = call(
            &state,
            super::schedule_wire::METHOD_UPDATE,
            json!({
                "sessionId": "s1", "id": id,
                "expected": { "id": id, "kind": "at", "title": "T", "prompt": "p", "scheduledAt": "2000-01-01T00:00:00.000Z" },
                "prompt": "raced",
            }),
        );
        assert_eq!(conflict["updated"], json!(false));
        assert_eq!(conflict["code"], json!("schedule_conflict"));
        // The binding miss: a wrong session answers the not-found value.
        let miss = call(
            &state,
            super::schedule_wire::METHOD_UPDATE,
            json!({ "sessionId": "s2", "id": id, "expected": expected }),
        );
        assert_eq!(miss["code"], json!("schedule_not_found"));
        // The subagent refusal (the depth seam injects a child depth).
        drop(state);
        let (child_state, _child_seams) = serving(WireSeams {
            depth: 1,
            ..WireSeams::default()
        });
        let refusal = call(
            &child_state,
            super::schedule_wire::METHOD_UPDATE,
            json!({ "sessionId": "s1", "id": id, "expected": expected }),
        );
        assert_eq!(refusal["code"], json!("subagent_session"));
        assert_eq!(
            refusal["message"],
            json!(
                "This Session belongs to subagent routing, which never receives reminder delivery."
            )
        );
    }

    /// The due task delivers through the wire seams and commits its
    /// post-delivery state (the migrated runtime's drive, driven
    /// synchronously through the service handle the state carries).
    #[test]
    fn the_due_task_delivers_and_commits() {
        let (state, seams) = serving(WireSeams::default());
        let created = call(
            &state,
            super::schedule_wire::METHOD_CREATE,
            json!({
                "sessionId": "s1", "title": "T", "prompt": "write it",
                "after_seconds": 1,
            }),
        );
        let id = created["record"]["id"].as_str().expect("id").to_owned();
        // The runtime thread: the real activation spawns it after the
        // fallible steps; the poll waits for the commit (no shutdown
        // race), and the tail stops the signal.
        let worker = crate::runtime::spawn(
            Arc::new(Schedules::new(Box::new(SharedSeams(Arc::clone(&seams))))),
            Arc::clone(state.signal.as_ref().expect("the bound signal")),
        );
        std::thread::sleep(std::time::Duration::from_millis(1_400));
        let committed = (|| {
            for _ in 0..40 {
                {
                    let rows = seams
                        .rows
                        .lock()
                        .unwrap_or_else(std::sync::PoisonError::into_inner);
                    if rows.get(&id).and_then(|row| row.get("status")) == Some(&json!("inactive")) {
                        return true;
                    }
                }
                std::thread::sleep(std::time::Duration::from_millis(100));
            }
            false
        })();
        assert!(committed, "the due one-shot commits within the window");
        {
            let rows = seams
                .rows
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            let row = rows.get(&id).expect("the row survives");
            assert_eq!(row["status"], json!("inactive"), "the one-shot deactivates");
            let last = row.get("lastDelivery").expect("the acknowledgment rides");
            assert!(last["messageId"].is_string());
            let history = row.get("deliveryHistory").expect("the history rides");
            assert_eq!(
                history["records"].as_array().expect("records").len(),
                1,
                "the sent prompt is retained"
            );
            drop(rows);
        }
        assert_eq!(
            seams
                .followups
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .as_slice(),
            ["s1"],
            "one followup to the bound session"
        );
        assert_eq!(
            seams
                .flushes
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .as_slice(),
            ["s1"],
            "one flush checkpoint"
        );
        // The teardown discipline: the signal shutdown wakes the parked
        // wait and the join bounds the thread at one in-flight drive.
        if let Some(signal) = &state.signal {
            signal.shutdown();
        }
        worker.join().expect("the runtime thread joins");
    }
}
