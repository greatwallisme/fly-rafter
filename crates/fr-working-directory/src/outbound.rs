// Rust guideline compliant 2026-11-05
//! The plugin's outbound faces.
//!
//! The copied `HostExports` require seam (the fr-llm-retry `Outbound`
//! twin) plus the three domain seams implemented over the wire: the
//! session-log client (read/append), the agent-inject client, and the
//! directory leg over the `'fs'` service's resolve/stat/processPath
//! selectors.

use dougong_abi::{HostExports, MODE_WATERFALL, STATUS_CAPACITY, STATUS_OK};
use serde_json::Value;

use crate::core::{AbortProbe, AccessSeam, AgentInject, ColdLog, SessionLog};
use crate::wire::{
    CHANGE_EVENT, ExecutionHost, METHOD_CONTEXT_TEXT, METHOD_FOLD, ROOT_CHANGE_EVENT, SERVICE_NAME,
};
use fr_wire::outbound::error_message;
use fr_wire::services::{agent, session_persistence, session_projections, system_prompt, tools};

/// The copied vtable wrapper (per-activation lifetime: callable until
/// `teardown` returns; this plugin spawns no threads, so every call
/// happens on a host-invoked foreign entry's thread).
#[derive(Debug, Clone, Copy)]
pub struct Outbound(HostExports);

impl Outbound {
    /// Wraps the vtable copied at `setup`.
    #[must_use]
    pub const fn new(host: HostExports) -> Self {
        Self(host)
    }

    /// Performs one synchronous cross-plugin service call with the
    /// caller-owned growable buffer protocol (the host's documented
    /// 16 MiB ceiling; a `STATUS_CAPACITY` at that size is a protocol
    /// failure).
    ///
    /// # Errors
    ///
    /// The host status plus the JSON detail document the host delivered.
    pub fn require(
        &self,
        service: &str,
        method: u32,
        body: &[u8],
    ) -> Result<Vec<u8>, (i32, String)> {
        let mut buffer = vec![0_u8; fr_wire::outbound::INITIAL_REPLY_CAPACITY];
        loop {
            let mut written: usize = 0;
            // SAFETY: the copied vtable is live for the activation; the
            // call runs on a host-invoked foreign entry's thread with an
            // empty foreign stack (no reentrancy).
            let status = unsafe {
                (self.0.require)(
                    self.0.host_handle,
                    service.as_ptr(),
                    service.len(),
                    method,
                    body.as_ptr(),
                    body.len(),
                    buffer.as_mut_ptr(),
                    buffer.len(),
                    &raw mut written,
                )
            };
            match status {
                STATUS_OK => {
                    buffer.truncate(written);
                    return Ok(buffer);
                }
                STATUS_CAPACITY => {
                    if buffer.len() >= fr_wire::outbound::MAX_REPLY_CAPACITY {
                        return Err((
                            status,
                            "out-buffer exhausted at the documented ceiling".to_owned(),
                        ));
                    }
                    buffer.resize(buffer.len() * 2, 0);
                }
                failed => {
                    let detail =
                        String::from_utf8_lossy(&buffer[..written.min(buffer.len())]).to_string();
                    return Err((failed, detail));
                }
            }
        }
    }

    /// Dispatches one waterfall event with the growable buffer protocol.
    ///
    /// # Errors
    ///
    /// The host refusal status plus the JSON detail document.
    pub fn dispatch(&self, event: &str, body: &[u8]) -> Result<Vec<u8>, (i32, String)> {
        let mut buffer = vec![0_u8; fr_wire::outbound::INITIAL_REPLY_CAPACITY];
        loop {
            let mut written: usize = 0;
            // SAFETY: the copied vtable is live for the activation; the
            // call runs on a host-invoked foreign entry's thread.
            let status = unsafe {
                (self.0.dispatch)(
                    self.0.host_handle,
                    event.as_ptr(),
                    event.len(),
                    MODE_WATERFALL,
                    body.as_ptr(),
                    body.len(),
                    buffer.as_mut_ptr(),
                    buffer.len(),
                    &raw mut written,
                )
            };
            match status {
                STATUS_OK => {
                    buffer.truncate(written);
                    return Ok(buffer);
                }
                STATUS_CAPACITY => {
                    if buffer.len() >= fr_wire::outbound::MAX_REPLY_CAPACITY {
                        return Err((
                            status,
                            "out-buffer exhausted at the documented ceiling".to_owned(),
                        ));
                    }
                    buffer.resize(buffer.len() * 2, 0);
                }
                failed => {
                    let detail =
                        String::from_utf8_lossy(&buffer[..written.min(buffer.len())]).to_string();
                    return Err((failed, detail));
                }
            }
        }
    }

    /// Grants `target`'s committed provider the right to require this
    /// plugin's `granted` service (D31; registration only, no call).
    ///
    /// # Errors
    ///
    /// The host refusal status.
    pub fn grant(&self, target: &str, granted: &str) -> Result<(), String> {
        // SAFETY: the copied vtable is live for the activation; both
        // names are read-only byte strings for the call's duration.
        let status = unsafe {
            (self.0.grant)(
                self.0.host_handle,
                target.as_ptr(),
                target.len(),
                granted.as_ptr(),
                granted.len(),
            )
        };
        if status == STATUS_OK {
            Ok(())
        } else {
            Err(format!(
                "grant {granted} to {target} failed with host status {status}"
            ))
        }
    }

    /// Registers one kernel teardown delivery: when this activation is
    /// disposed (including the failed-setup effect rollback), the kernel
    /// calls `method` on `service` with `{"owner": <this activation>}`.
    ///
    /// # Errors
    ///
    /// The host refusal status.
    pub fn watch(&self, service: &str, method: u32) -> Result<(), String> {
        // SAFETY: the copied vtable is live for the activation; the
        // name is a read-only byte string for the call's duration.
        let status =
            unsafe { (self.0.watch)(self.0.host_handle, service.as_ptr(), service.len(), method) };
        if status == STATUS_OK {
            Ok(())
        } else {
            Err(format!(
                "watch {service}#{method} failed with host status {status}"
            ))
        }
    }
}

// SAFETY: the ABI vtable contract allows require from any plugin
// thread, concurrently; the copy stays valid until this activation's
// `teardown` returns, and the wrapper carries no other state (the
// fr-approval `HostLink` twin judgment).
unsafe impl Send for Outbound {}

// SAFETY: same contract: sharing one copy only issues concurrent vtable
// calls, which the same contract explicitly allows.
unsafe impl Sync for Outbound {}

/// The durable change records over the `'session-persistence'` faces
/// (the dsh `agent.session.append`/read pair).
#[derive(Debug, Clone, Copy)]
pub struct WireSessionLog {
    outbound: Outbound,
}

impl WireSessionLog {
    /// One client over one outbound seam.
    #[must_use]
    pub const fn new(outbound: Outbound) -> Self {
        Self { outbound }
    }
}

impl SessionLog for WireSessionLog {
    fn read_from(&self, id: &str, from: u64) -> Result<ColdLog, String> {
        // Live-first, then the stored (cold) log: a selected-but-not-yet-
        // attached session is not live in the persistence store, so the
        // live read refuses with `is not live in this store`. Falling back
        // to the cold read keeps the header cwd available for the terminal
        // and other cold-session readers instead of dropping to the
        // default directory.
        let mut require = |method: u32, payload: &[u8]| {
            self.outbound
                .require(session_persistence::SERVICE_NAME, method, payload)
                .map_err(|(_, detail)| error_message(&detail))
        };
        // The retired `working-directory/change` still streams through the
        // filter so a stored log's window and total keep their meaning; the
        // fold ignores it.
        let types = [crate::wire::ROOT_CHANGE_EVENT, crate::wire::CHANGE_EVENT];
        let log = match fr_wire::session_read::read_live_log_from_filtered(
            id,
            from,
            &types,
            &mut require,
        )? {
            Some(log) => Some(log),
            None => {
                fr_wire::session_read::read_cold_log_from_filtered(id, from, &types, &mut require)?
            }
        };
        let Some(log) = log else {
            return Err(format!("session \"{id}\" is not available"));
        };
        Ok(ColdLog {
            header: log.header.unwrap_or(Value::Null),
            inherited_event_count: log.inherited_event_count,
            events: Value::Array(log.events),
            total: Some(log.total),
        })
    }

    fn append(&self, id: &str, cwd: &str) -> Result<(), String> {
        let bytes = serde_json::to_vec(&serde_json::json!({
            "id": id,
            "type": ROOT_CHANGE_EVENT,
            "data": crate::wire::WorkspaceRootChange::local(cwd.to_owned()),
        }))
        .map_err(|error| format!("session append encode failed: {error}"))?;
        self.outbound
            .require(
                session_persistence::SERVICE_NAME,
                session_persistence::METHOD_SESSION_APPEND,
                &bytes,
            )
            .map(|_| ())
            .map_err(|(_, detail)| error_message(&detail))
    }

    fn append_host(&self, id: &str, cwd: &str, host: Option<&ExecutionHost>) -> Result<(), String> {
        let change = crate::wire::WorkspaceRootChange {
            cwd: cwd.to_owned(),
            host: host.cloned(),
        };
        let bytes = serde_json::to_vec(&serde_json::json!({
            "id": id,
            "type": ROOT_CHANGE_EVENT,
            "data": change,
        }))
        .map_err(|error| format!("session append encode failed: {error}"))?;
        self.outbound
            .require(
                session_persistence::SERVICE_NAME,
                session_persistence::METHOD_SESSION_APPEND,
                &bytes,
            )
            .map(|_| ())
            .map_err(|(_, detail)| error_message(&detail))
    }
}

/// The `working-directory/access` waterfall over the host dispatch face.
#[derive(Debug, Clone, Copy)]
pub struct WireAccess {
    outbound: Outbound,
}

impl WireAccess {
    /// One access seam over one outbound face.
    #[must_use]
    pub const fn new(outbound: Outbound) -> Self {
        Self { outbound }
    }
}

impl AccessSeam for WireAccess {
    fn check(&self, request: &Value) -> Result<(), String> {
        let bytes = serde_json::to_vec(request)
            .map_err(|error| format!("access request encode failed: {error}"))?;
        // The waterfall must originate on a plugin-owned thread: a service
        // entry (for example the prompt registry reading the working-directory
        // context) runs as a foreign entry whose thread dougong refuses for
        // dispatch. A scoped thread is owned by this activation and joins
        // before the call returns.
        let outbound = self.outbound;
        std::thread::scope(|scope| {
            scope
                .spawn(move || outbound.dispatch(crate::wire::ACCESS_EVENT, &bytes))
                .join()
                .unwrap_or_else(|_| {
                    Err((
                        dougong_abi::STATUS_FAILED,
                        "access waterfall dispatch thread panicked".to_owned(),
                    ))
                })
        })
        .map(|_| ())
        .map_err(|(_, detail)| error_message(&detail))
    }
}

/// The model notices over the `'agent'` inject face (the dsh
/// `agent.inject(notice)` pair).
#[derive(Debug, Clone, Copy)]
pub struct WireAgentInject {
    outbound: Outbound,
}

impl WireAgentInject {
    /// One client over one outbound seam.
    #[must_use]
    pub const fn new(outbound: Outbound) -> Self {
        Self { outbound }
    }
}

impl AgentInject for WireAgentInject {
    fn inject(&self, agent: &str, message: &Value) -> Result<(), String> {
        let bytes = serde_json::to_vec(&serde_json::json!({
            "sessionId": agent,
            "message": message,
        }))
        .map_err(|error| format!("notice encode failed: {error}"))?;
        self.outbound
            .require(agent::SERVICE_NAME, agent::METHOD_INJECT, &bytes)
            .map(|_| ())
            .map_err(|(_, detail)| error_message(&detail))
    }
}

/// The caller-signal probe over the `'tools'` abort-state selector.
#[derive(Debug, Clone, Copy)]
pub struct WireAbortProbe {
    outbound: Outbound,
}

impl WireAbortProbe {
    /// One probe over one outbound seam.
    #[must_use]
    pub const fn new(outbound: Outbound) -> Self {
        Self { outbound }
    }
}

impl AbortProbe for WireAbortProbe {
    fn is_aborted(&self, token: u64) -> Result<bool, String> {
        let bytes = serde_json::to_vec(&serde_json::json!({ "token": token }))
            .map_err(|error| format!("abort-state encode failed: {error}"))?;
        let reply = self
            .outbound
            .require(tools::SERVICE_NAME, tools::METHOD_ABORT_STATE, &bytes)
            .map_err(|(status, detail)| {
                format!(
                    "tools abort-state failed with status {status}: {}",
                    error_message(&detail)
                )
            })?;
        let parsed: Value = serde_json::from_slice(&reply)
            .map_err(|error| format!("tools abort-state decode failed: {error}"))?;
        parsed
            .get("aborted")
            .and_then(Value::as_bool)
            .ok_or_else(|| format!("tools abort-state reply carries no aborted flag: {parsed}"))
    }
}

/// Declares the durable change vocabulary (a duplicate fails closed at
/// the session service; the Q34A ownership channel).
///
/// # Errors
///
/// The transport or persistence refusal.
pub fn declare_change_event(outbound: &Outbound) -> Result<(), String> {
    outbound
        .require(
            session_persistence::SERVICE_NAME,
            session_persistence::METHOD_DECLARE_EVENT_TYPES,
            &declared_event_types_bytes(),
        )
        .map(|_| ())
        .map_err(|(_, detail)| format!("declare: {}", error_message(&detail)))
}

/// Registers the `workingDirectory` projection (the relay's third-party
/// read face; the fold endpoint is the plugin's own service selector).
///
/// # Errors
///
/// The transport or relay refusal.
pub fn register_projection(outbound: &Outbound) -> Result<(), String> {
    outbound
        .require(
            session_projections::SERVICE_NAME,
            session_projections::METHOD_REGISTER,
            &projection_registration_bytes(),
        )
        .map(|_| ())
        .map_err(|(_, detail)| format!("projection register: {}", error_message(&detail)))
}

/// Registers the working-directory runtime context (order 100
/// `WORKING_DIRECTORY`, required, non-interpolated).
///
/// The dsh `ctx.systemPrompt.context` plus its assemble prepend
/// listener reduce to the single textProvider endpoint.
///
/// # Errors
///
/// The transport or registry refusal.
pub fn register_context(outbound: &Outbound, required: bool) -> Result<(), String> {
    // The owner-keyed release first: the kernel delivers
    // `RELEASE_BY_OWNER` through the failed-setup rollback too, so a
    // refused watch must abort before the context registers — the other
    // order would park `working-directory:current` in the prompt
    // registry with no teardown delivery, and every re-activation would
    // die on the duplicate name (the fr-tools-builtin watch judgment).
    outbound
        .watch(
            system_prompt::SERVICE_NAME,
            system_prompt::METHOD_RELEASE_BY_OWNER,
        )
        .map_err(|detail| format!("context release watch: {detail}"))?;
    outbound
        .require(
            system_prompt::SERVICE_NAME,
            system_prompt::METHOD_REGISTER_CONTEXT,
            &context_registration_bytes(required),
        )
        .map(|_| ())
        .map_err(|(_, detail)| format!("context register: {}", error_message(&detail)))
}

/// The declared event types document.
#[must_use]
pub fn declared_event_types_bytes() -> Vec<u8> {
    serde_json::to_vec(&serde_json::json!({ "types": [ROOT_CHANGE_EVENT, CHANGE_EVENT] }))
        .unwrap_or_default()
}

/// The projection registration document (`{key, stateVersion, fold}`).
#[must_use]
pub fn projection_registration_bytes() -> Vec<u8> {
    serde_json::to_vec(&projection_registration_spec()).unwrap_or_default()
}

/// The context registration document (the dsh `working-directory:current`
/// shape over the fr textProvider carrier).
#[must_use]
pub fn context_registration_bytes(required: bool) -> Vec<u8> {
    serde_json::to_vec(&context_registration_spec(required)).unwrap_or_default()
}

/// The projection registration payload (the pinned shape).
#[must_use]
pub fn projection_registration_spec() -> Value {
    serde_json::json!({
        "key": crate::core::PROJECTION_KEY,
        "stateVersion": crate::core::STATE_VERSION,
        "fold": {
            "service": SERVICE_NAME,
            "method": METHOD_FOLD,
        },
        "view": {
            "service": SERVICE_NAME,
            "method": crate::core::METHOD_VIEW,
        },
        "eventTypes": [ROOT_CHANGE_EVENT, CHANGE_EVENT],
    })
}

/// The context registration payload (the pinned shape).
#[must_use]
pub fn context_registration_spec(required: bool) -> Value {
    serde_json::json!({
        "name": "working-directory:current",
        "order": 100.0,
        "text": {
            "textProvider": {
                "service": SERVICE_NAME,
                "method": METHOD_CONTEXT_TEXT,
            },
        },
        "interpolate": false,
        "required": required,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use dougong_abi::STATUS_FAILED;
    use std::sync::Mutex;

    /// The recorded outbound faces of one scripted host.
    #[derive(Debug, Default)]
    struct Recorded {
        requires: Mutex<Vec<(String, u32)>>,
        /// The `(method, request bytes)` of every require (the append
        /// encoding assertions).
        payloads: Mutex<Vec<(u32, Vec<u8>)>>,
        watches: Mutex<Vec<(String, u32)>>,
        /// Set before the vtable is shared (the fixture never flips it
        /// afterwards); atomic so the read from the foreign callback
        /// thread is race-free by construction, not by convention.
        refuse_watch: std::sync::atomic::AtomicBool,
    }

    // SAFETY: the vec fields are only touched behind their mutexes from
    // the vtable callbacks, which the ABI contract may invoke from any
    // plugin thread; `refuse_watch` is an atomic written once before
    // the vtable is shared.
    unsafe impl Send for Recorded {}
    // SAFETY: same field-level contract as `Send`.
    unsafe impl Sync for Recorded {}

    unsafe extern "C" fn recording_require(
        host: *mut std::os::raw::c_void,
        service: *const u8,
        service_len: usize,
        method: u32,
        in_data: *const u8,
        in_len: usize,
        out: *mut u8,
        cap: usize,
        out_len: *mut usize,
    ) -> i32 {
        // SAFETY: the fake vtable's own contract — the handle is the
        // `Recorded` reference, and the name buffer is valid for
        // `service_len` per the vtable contract.
        let recorded = unsafe { &*(host.cast::<Recorded>()) };
        // SAFETY: the name buffer is valid for `service_len` per the
        // same vtable contract.
        let service = unsafe {
            String::from_utf8_lossy(fr_host_link::read_host_slice(service, service_len))
                .into_owned()
        };
        recorded
            .requires
            .lock()
            .expect("lock")
            .push((service, method));
        // SAFETY: the request buffer is valid for `in_len` per the same
        // vtable contract.
        let request = unsafe { fr_host_link::read_host_slice(in_data, in_len).to_vec() };
        recorded
            .payloads
            .lock()
            .expect("payload lock")
            .push((method, request));
        let reply = br"{}";
        // SAFETY: caller-owned out-buffer contract.
        if unsafe { dougong_abi::write_out(reply, out, cap, out_len) } {
            STATUS_OK
        } else {
            dougong_abi::STATUS_CAPACITY
        }
    }

    unsafe extern "C" fn recording_watch(
        host: *mut std::os::raw::c_void,
        service: *const u8,
        service_len: usize,
        method: u32,
    ) -> i32 {
        // SAFETY: see `recording_require`.
        let recorded = unsafe { &*(host.cast::<Recorded>()) };
        // SAFETY: the name buffer is valid for `service_len` per the
        // same vtable contract.
        let service = unsafe {
            String::from_utf8_lossy(fr_host_link::read_host_slice(service, service_len))
                .into_owned()
        };
        recorded
            .watches
            .lock()
            .expect("lock")
            .push((service, method));
        if recorded
            .refuse_watch
            .load(std::sync::atomic::Ordering::SeqCst)
        {
            STATUS_FAILED
        } else {
            super::STATUS_OK
        }
    }

    fn recorded_exports(recorded: &'static Recorded) -> HostExports {
        HostExports {
            host_handle: std::ptr::from_ref(recorded)
                .cast::<std::os::raw::c_void>()
                .cast_mut(),
            require: recording_require,
            emit: unused_emit,
            grant: unused_grant,
            watch: recording_watch,
            realm_spawn: fr_wire::vtable::realm_stubs::spawn,
            realm_retire: fr_wire::vtable::realm_stubs::retire,
            realm_require: fr_wire::vtable::realm_stubs::require,
            ..fr_wire::vtable::inert_host_exports()
        }
    }

    const extern "C" fn unused_emit(
        _host: *mut std::os::raw::c_void,
        _event: *const u8,
        _event_len: usize,
        _payload: *const u8,
        _payload_len: usize,
    ) -> i32 {
        STATUS_FAILED
    }

    const extern "C" fn unused_grant(
        _host: *mut std::os::raw::c_void,
        _target: *const u8,
        _target_len: usize,
        _granted: *const u8,
        _granted_len: usize,
    ) -> i32 {
        STATUS_FAILED
    }

    /// The context registration is watch-covered: `register_context`
    /// requires `REGISTER_CONTEXT` and then registers the owner-keyed
    /// release (the teardown counterpart that keeps a disposed
    /// activation's context from blocking the re-activation).
    #[test]
    fn register_context_pairs_the_require_with_the_release_watch() {
        let recorded: &'static Recorded = Box::leak(Box::default());
        let outbound = Outbound::new(recorded_exports(recorded));
        register_context(&outbound, true).expect("context registration");
        assert_eq!(
            recorded.requires.lock().expect("lock").as_slice(),
            &[(
                system_prompt::SERVICE_NAME.to_owned(),
                system_prompt::METHOD_REGISTER_CONTEXT
            )],
        );
        assert_eq!(
            recorded.watches.lock().expect("lock").as_slice(),
            &[(
                system_prompt::SERVICE_NAME.to_owned(),
                system_prompt::METHOD_RELEASE_BY_OWNER
            )],
            "the context registration must be covered by the owner-keyed release watch"
        );
    }

    /// dsh `2026-11-13-workspace-root-change`: `set` records the Host move
    /// as `workspace-root/change {cwd}`, and a new reader folds the Session
    /// directory from that event while ignoring the retired
    /// `working-directory/change` (a directory the model chose with `cd`
    /// never becomes the boundary).
    #[test]
    fn set_records_workspace_root_change_and_the_fold_ignores_working_directory_change() {
        let recorded: &'static Recorded = Box::leak(Box::default());
        let outbound = Outbound::new(recorded_exports(recorded));
        WireSessionLog::new(outbound)
            .append("s1", "/next")
            .expect("append");
        let payloads = recorded.payloads.lock().expect("payload lock");
        assert_eq!(payloads.len(), 1);
        assert_eq!(payloads[0].0, session_persistence::METHOD_SESSION_APPEND);
        let request: serde_json::Value =
            serde_json::from_slice(&payloads[0].1).expect("request JSON");
        assert_eq!(
            request,
            serde_json::json!({
                "id": "s1",
                "type": "workspace-root/change",
                "data": { "cwd": "/next" }
            })
        );
        drop(payloads);
        let log = ColdLog {
            header: serde_json::json!({ "cwd": "/repo" }),
            inherited_event_count: 0,
            events: serde_json::json!([
                { "type": "working-directory/change", "data": { "cwd": "/model-cd" } },
                { "type": "workspace-root/change", "data": { "cwd": "/next" } }
            ]),
            total: Some(2),
        };
        assert_eq!(
            crate::core::fold(&log),
            crate::core::ProjectionState::At("/next".to_owned())
        );
        let retired_only = ColdLog {
            events: serde_json::json!([
                { "type": "working-directory/change", "data": { "cwd": "/model-cd" } }
            ]),
            total: Some(1),
            ..log
        };
        assert_eq!(
            crate::core::fold(&retired_only),
            crate::core::ProjectionState::At("/repo".to_owned()),
            "a retired change never moves the Session directory"
        );
    }

    /// A cold (stored, not-live) session still yields its header cwd: the
    /// live read refuses `is not live in this store`, and the session-log
    /// seam falls through to the persisted cold read instead of dropping
    /// the directory to the default.
    #[test]
    fn read_from_falls_back_to_the_cold_log_when_the_session_is_not_live() {
        #[derive(Debug, Default)]
        struct ColdFallback {
            calls: Mutex<Vec<u32>>,
        }

        unsafe extern "C" fn cold_require(
            host: *mut std::os::raw::c_void,
            _service: *const u8,
            _service_len: usize,
            method: u32,
            _in_data: *const u8,
            _in_len: usize,
            out: *mut u8,
            cap: usize,
            out_len: *mut usize,
        ) -> i32 {
            // SAFETY: the fake vtable's own contract — the handle is the
            // `ColdFallback` reference.
            let state = unsafe { &*(host.cast::<ColdFallback>()) };
            state.calls.lock().expect("lock").push(method);
            let (status, reply): (i32, &[u8]) = match method {
                session_persistence::METHOD_SESSION_READ => (
                    STATUS_FAILED,
                    br#"{"error":"session \"s1\" is not live in this store"}"#,
                ),
                session_persistence::METHOD_PERSISTED_COLD_READ => (
                    dougong_abi::STATUS_OK,
                    br#"{"log":{"header":{"id":"s1","cwd":"/repo"},"inheritedEventCount":0,"events":[],"total":0}}"#,
                ),
                _ => (STATUS_FAILED, br#"{"error":"unexpected method"}"#),
            };
            // SAFETY: caller-owned out-buffer contract.
            if unsafe { dougong_abi::write_out(reply, out, cap, out_len) } {
                status
            } else {
                dougong_abi::STATUS_CAPACITY
            }
        }

        let state: &'static ColdFallback = Box::leak(Box::new(ColdFallback::default()));
        let exports = HostExports {
            host_handle: std::ptr::from_ref(state)
                .cast::<std::os::raw::c_void>()
                .cast_mut(),
            require: cold_require,
            ..fr_wire::vtable::inert_host_exports()
        };
        let log = WireSessionLog::new(Outbound::new(exports))
            .read_from("s1", 0)
            .expect("cold fallback");
        assert_eq!(log.header["cwd"], serde_json::json!("/repo"));
        assert_eq!(
            state.calls.lock().expect("lock").as_slice(),
            &[
                session_persistence::METHOD_SESSION_READ,
                session_persistence::METHOD_PERSISTED_COLD_READ
            ],
            "the live read is tried first, then the persisted cold read"
        );
    }

    /// A refused watch declines the registration (fail-closed, same as
    /// the require refusal).
    #[test]
    fn a_refused_release_watch_declines_the_context_registration() {
        let recorded: &'static Recorded = Box::leak(Box::new(Recorded {
            refuse_watch: std::sync::atomic::AtomicBool::new(true),
            ..Recorded::default()
        }));
        let outbound = Outbound::new(recorded_exports(recorded));
        let error = register_context(&outbound, true).expect_err("refused watch");
        assert!(
            error.contains("watch"),
            "the watch refusal surfaces: {error}"
        );
        // The watch runs before the registration: the refused activation
        // leaves nothing in the prompt registry, so the failed-setup
        // rollback re-opens cleanly instead of parking the context name
        // until process restart.
        assert!(
            recorded.requires.lock().expect("lock").is_empty(),
            "a refused watch must abort before the context registers"
        );
    }
}
