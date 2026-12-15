//! The C-ABI dylib plugin shell (PRD 4.3): fr-session-projections'
//! artifact surface over the dougong dynamic channel (decision 51).
//!
//! The activation provides `session-projections` (selectors 1000-1008;
//! the wire constants are unchanged from the shared-artifact era) and
//! consumes `session-persistence` for its cold-read leg: `STATE_OF` relay
//! misses and CHECKPOINT materialization route through the persistence
//! read face (`PERSISTED_COLD_READ`) instead of touching the disk
//! directly — the root-config single source and no second vocabulary
//! aggregate (the Q1A ruling). The outbound fold call rides the runtime
//! grant each registrant issued at its setup (D31); the inject list names
//! only the persistence face, because a static inject cannot name future
//! registrants. A null host declines the activation fail-closed (the
//! approval-shell judgment: the fold-call leg needs the copied vtable).

use std::sync::Arc;

use dougong_abi::{
    ABI_VERSION, HostExports, PluginExports, STATUS_CAPACITY, STATUS_FAILED, STATUS_OK, write_out,
};
use fr_wire::services::session_persistence;
use serde::Deserialize;
use serde_json::{Value, json};

use crate::projections::{
    ColdLog, ColdLogRead, FoldCaller, FoldEndpoint, Projections, ViewCaller, ViewEndpoint,
};

/// The dylib artifact's plugin name.
const PLUGIN_NAME: &str = "fr-session-projections";

/// The descriptor the loader consumes: the projections service over the
/// dynamic channel, plus the persistence read face for the cold-read leg.
const DESCRIPTOR: &[u8] = concat!(
    "{\"name\":\"fr-session-projections\",\"version\":\"",
    env!("CARGO_PKG_VERSION"),
    "\",\"provide\":[\"session-projections\"],\"inject\":[\"session-persistence\"],",
    "\"listen\":{}}"
)
.as_bytes();

/// One copied host vtable with the outbound arm this shell uses:
/// `require` (the persistence cold-read leg and the fold-call leg).
#[derive(Debug, Clone, Copy)]
pub struct HostLink {
    host: HostExports,
}

// SAFETY: the ABI vtable contract allows require from any plugin thread,
// concurrently; the copy stays valid until this activation's `teardown`
// returns, and this shell never outlives its activation.
unsafe impl Send for HostLink {}

// SAFETY: sharing one copy only issues concurrent vtable calls, which the
// same contract explicitly allows.
unsafe impl Sync for HostLink {}

impl HostLink {
    /// Wraps a vtable copied at `setup`.
    const fn new(host: HostExports) -> Self {
        Self { host }
    }

    /// Performs one synchronous cross-plugin call (growable buffer
    /// protocol).
    fn require(&self, service: &str, method: u32, payload: &[u8]) -> Result<Vec<u8>, String> {
        let mut cap = fr_wire::outbound::INITIAL_REPLY_CAPACITY;
        loop {
            let mut buf = vec![0_u8; cap];
            let mut len = 0_usize;
            // SAFETY: the copied vtable is live until this activation's
            // `teardown` returns; buffers are caller-owned per the
            // export-table contract.
            let status = unsafe {
                (self.host.require)(
                    self.host.host_handle,
                    service.as_ptr(),
                    service.len(),
                    method,
                    payload.as_ptr(),
                    payload.len(),
                    buf.as_mut_ptr(),
                    buf.len(),
                    &raw mut len,
                )
            };
            if status == STATUS_CAPACITY {
                if cap >= fr_wire::outbound::MAX_REPLY_CAPACITY {
                    return Err(format!(
                        "reply still exceeds {} bytes",
                        fr_wire::outbound::MAX_REPLY_CAPACITY
                    ));
                }
                cap = cap.saturating_mul(2);
                continue;
            }
            buf.truncate(len);
            if status == STATUS_OK {
                return Ok(buf);
            }
            return Err(format!(
                "require {service}.{method} failed with host status {status}: {}",
                String::from_utf8_lossy(&buf)
            ));
        }
    }

    /// The inbound call's caller activation id, when one exists.
    fn caller_activation(&self) -> Option<u64> {
        let mut buf = [0_u8; 64];
        let mut len = 0_usize;
        // SAFETY: the copied vtable is live; the out buffer is
        // caller-owned.
        let status = unsafe {
            (self.host.caller_activation)(
                self.host.host_handle,
                buf.as_mut_ptr(),
                buf.len(),
                &raw mut len,
            )
        };
        if status != STATUS_OK {
            return None;
        }
        let doc: Value = serde_json::from_slice(&buf[..len]).ok()?;
        doc.get("activation").and_then(Value::as_u64)
    }

    /// Whether one activation id is live (the pruning probe).
    fn activation_alive(&self, id: u64) -> bool {
        // SAFETY: the copied vtable is live; the probe is read-only.
        unsafe { (self.host.activation_alive)(self.host.host_handle, id) == STATUS_OK }
    }

    /// Publishes one bus event (enqueue-and-return; a non-OK status is the
    /// kernel's refusal — a malformed payload or an over-budget emission —
    /// never a delivery outcome).
    fn emit(&self, event: &str, payload: &[u8]) -> i32 {
        // SAFETY: the copied vtable is live until this activation's `teardown`
        // returns; both byte ranges are caller-owned and readable for their
        // stated lengths per the export-table contract.
        unsafe {
            (self.host.emit)(
                self.host.host_handle,
                event.as_ptr(),
                event.len(),
                payload.as_ptr(),
                payload.len(),
            )
        }
    }
}

impl crate::projections::ChangeSink for HostLink {
    fn publish(&self, change: &crate::projections::ProjectionChange) {
        let Ok(payload) = serde_json::to_vec(change) else {
            // The change document is plain JSON; an encode failure is
            // impossible for it, and even if it happened a lost notification
            // must never fail the publish. The cell stays authoritative.
            return;
        };
        // A refused emit (budget/malformed) is likewise a lost notification:
        // the published cell is still the source of truth, so nothing rewinds.
        let _ = self.emit(
            fr_wire::services::session_projections::EVENT_CHANGED,
            &payload,
        );
    }
}

impl crate::projections::OwnerProbe for HostLink {
    fn caller_activation(&self) -> Option<u64> {
        self.caller_activation()
    }

    fn activation_alive(&self, id: u64) -> bool {
        self.activation_alive(id)
    }
}

/// The cold-read seam over one copied vtable: the persistence read face
/// (`PERSISTED_COLD_READ`, method 1003) — the Q1A single-root-source
/// routing.
struct SpColdRead {
    link: HostLink,
}

/// Typed live session read reply (the exact wire members the relay uses).
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct LiveReadReply {
    #[serde(default)]
    header: Option<Value>,
    #[serde(default)]
    inherited_event_count: Option<u64>,
    #[serde(default)]
    events: Option<Vec<Value>>,
}

/// Typed detached persisted-log reply.
#[derive(Deserialize)]
struct PersistedColdReadReply {
    #[serde(default)]
    log: Option<PersistedLog>,
}

/// One detached persisted log.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct PersistedLog {
    #[serde(default)]
    header: Option<Value>,
    #[serde(default)]
    inherited_event_count: Option<u64>,
    #[serde(default)]
    events: Option<Vec<Value>>,
}

impl SpColdRead {
    /// Reads the live log (or the detached persisted log when the session is
    /// not live), optionally only the tail starting at `from_seq`.
    fn read(&self, id: &str, from_seq: Option<i64>) -> Result<Option<ColdLog>, String> {
        // Live-first (the dsh fold reads the live in-memory Session): an
        // attached session's log is read through `SESSION_READ`, whose reply
        // carries the requested event slice. A stored (detached) session
        // refuses that face with `not live`, which falls through to the
        // durable `PERSISTED_COLD_READ`. Reading disk first would fold a log
        // the persistence write buffer has not yet flushed, so a checkpoint
        // taken right after a commit could cite a seq the tail has already
        // moved past (the stale-title shape this drive exists to prevent).
        let payload = match from_seq.filter(|from| *from > 0) {
            Some(from) => serde_json::to_vec(&json!({
                "id": id,
                "from": from,
                "includeSurface": false,
            }))
            .map_err(|error| format!("projection cold read encode failed: {error}"))?,
            None => serde_json::to_vec(&json!({ "id": id, "includeSurface": false }))
                .map_err(|error| format!("projection cold read encode failed: {error}"))?,
        };
        // Only the liveness refusal reads as "detached -> fall through"; every
        // other failure (a transient busy, an unreachable service, a decode
        // refusal) is a genuine error and MUST propagate. Swallowing it would
        // fold the not-yet-flushed on-disk tail (a stale watermark/state) — the
        // exact stale-seq shape the live-first read exists to prevent (the
        // sibling cache plugin's `classify_liveness` splits the same two ways).
        match self.link.require(
            session_persistence::SERVICE_NAME,
            session_persistence::METHOD_SESSION_READ,
            &payload,
        ) {
            Ok(reply) => {
                let parsed: LiveReadReply = serde_json::from_slice(&reply)
                    .map_err(|error| format!("projection live read decode failed: {error}"))?;
                return Ok(Some(ColdLog {
                    header: parsed.header.unwrap_or(Value::Null),
                    inherited_event_count: parsed.inherited_event_count.unwrap_or(0),
                    events: parsed.events.unwrap_or_default(),
                }));
            }
            Err(reason) if reason.contains("is not live in this store") => {}
            Err(reason) => return Err(format!("projection live read failed: {reason}")),
        }
        let cold_payload = serde_json::to_vec(&json!({ "id": id }))
            .map_err(|error| format!("projection cold read encode failed: {error}"))?;
        let reply = self.link.require(
            session_persistence::SERVICE_NAME,
            session_persistence::METHOD_PERSISTED_COLD_READ,
            &cold_payload,
        )?;
        let parsed: PersistedColdReadReply = serde_json::from_slice(&reply)
            .map_err(|error| format!("projection cold read decode failed: {error}"))?;
        let Some(log) = parsed.log else {
            return Ok(None);
        };
        Ok(Some(ColdLog {
            header: log.header.unwrap_or(Value::Null),
            inherited_event_count: log.inherited_event_count.unwrap_or(0),
            events: log.events.unwrap_or_default(),
        }))
    }
}

impl ColdLogRead for SpColdRead {
    fn cold_read(&self, id: &str) -> Result<Option<ColdLog>, String> {
        self.read(id, None)
    }

    fn cold_read_from(&self, id: &str, from_seq: i64) -> Result<Option<ColdLog>, String> {
        self.read(id, Some(from_seq))
    }
}

/// The fold-call seam over one copied vtable (migrated verbatim from the
/// shared-artifact era).
struct WireFoldCaller {
    link: HostLink,
}

/// One event in a fold request: borrowed when unmodified, owned when the
/// registrant's data-field allowlist trims it.
#[derive(serde::Serialize)]
#[serde(untagged)]
enum FoldEvent<'a> {
    Borrowed(&'a Value),
    Owned(Value),
}

/// The borrowed fold request. The events are the tail past `fromSeq` when a
/// seed is present: endpoints skip rows at or below `fromSeq`, so sending the
/// already-folded prefix only burns JSON encode/decode CPU and memory.
#[derive(serde::Serialize)]
#[serde(rename_all = "camelCase")]
struct FoldRequest<'a> {
    header: &'a Value,
    inherited_event_count: u64,
    events: Vec<FoldEvent<'a>>,
    seed: Option<&'a Value>,
    from_seq: Option<i64>,
}

/// Filters a read log down to the rows the fold endpoint still needs.
///
/// Every endpoint skips rows at or below `fromSeq` (they are already folded
/// into `seed`), so the already-folded prefix never crosses the wire.
fn fold_request_events(log: &ColdLog, from_seq: Option<i64>) -> Vec<&Value> {
    from_seq.map_or_else(
        || log.events.iter().collect(),
        |from| {
            log.events
                .iter()
                .filter(|event| {
                    event
                        .get("seq")
                        .and_then(Value::as_i64)
                        .is_none_or(|seq| seq > from)
                })
                .collect()
        },
    )
}

/// Builds one event with its `data` object trimmed to the allowed keys (the
/// top-level envelope is kept verbatim).
fn trim_event_data(event: &Value, allowed: &[String], compact_stream: bool) -> Value {
    let Some(object) = event.as_object() else {
        return event.clone();
    };
    let kind = event.get("type").and_then(Value::as_str);
    let mut trimmed = serde_json::Map::with_capacity(object.len());
    for (key, value) in object {
        if key == "data" {
            let mut data: serde_json::Map<String, Value> = value
                .as_object()
                .map(|data| {
                    data.iter()
                        .filter(|(field, _)| {
                            allowed
                                .iter()
                                .any(|allowed| allowed.as_str() == field.as_str())
                        })
                        .map(|(field, value)| (field.clone(), value.clone()))
                        .collect()
                })
                .unwrap_or_default();
            if compact_stream
                && kind == Some("assistant/message")
                && data.get("usage").is_some_and(|usage| !usage.is_null())
            {
                // The settlement's own usage bucket wins; the stream's last
                // usage chunk is only its fallback, and folds that fold text
                // never read the stream.
                data.remove("stream");
            }
            trimmed.insert("data".to_owned(), Value::Object(data));
        } else {
            trimmed.insert(key.clone(), value.clone());
        }
    }
    Value::Object(trimmed)
}

/// Filtered variant used by the wire caller: applies the optional event-type
/// allowlist and per-type data-field allowlist before JSON encoding.
fn fold_request_events_filtered<'a>(
    log: &'a ColdLog,
    from_seq: Option<i64>,
    event_types: Option<&[String]>,
    data_fields: Option<&std::collections::BTreeMap<String, Vec<String>>>,
    compact_stream: bool,
) -> Vec<FoldEvent<'a>> {
    fold_request_events(log, from_seq)
        .into_iter()
        .filter_map(|event| {
            let kind = event.get("type").and_then(Value::as_str);
            if let Some(types) = event_types
                && !kind.is_some_and(|kind| types.iter().any(|allowed| allowed == kind))
            {
                return None;
            }
            if let (Some(fields), Some(kind)) = (data_fields, kind)
                && let Some(allowed) = fields.get(kind)
            {
                return Some(FoldEvent::Owned(trim_event_data(
                    event,
                    allowed,
                    compact_stream,
                )));
            }
            Some(FoldEvent::Borrowed(event))
        })
        .collect()
}

impl WireFoldCaller {
    #[expect(
        clippy::too_many_arguments,
        reason = "the fold wire request carries the endpoint plus the registration's filter set"
    )]
    fn send_fold(
        &self,
        endpoint: &FoldEndpoint,
        log: &ColdLog,
        seed: Option<&Value>,
        from_seq: Option<i64>,
        event_types: Option<&[String]>,
        data_fields: Option<&std::collections::BTreeMap<String, Vec<String>>>,
        compact_stream: bool,
    ) -> Result<Value, String> {
        let events =
            fold_request_events_filtered(log, from_seq, event_types, data_fields, compact_stream);
        let payload = FoldRequest {
            header: &log.header,
            inherited_event_count: log.inherited_event_count,
            events,
            seed,
            from_seq,
        };
        let bytes = serde_json::to_vec(&payload)
            .map_err(|error| format!("projection fold encode failed: {error}"))?;
        let reply = self
            .link
            .require(&endpoint.service, endpoint.method, &bytes)?;
        let reply: serde_json::Value = serde_json::from_slice(&reply)
            .map_err(|error| format!("projection fold reply decode failed: {error}"))?;
        reply
            .get("state")
            .cloned()
            .ok_or_else(|| "projection fold reply requires a state".to_owned())
    }
}

impl FoldCaller for WireFoldCaller {
    fn call_fold(
        &self,
        endpoint: &FoldEndpoint,
        log: &ColdLog,
        seed: Option<&Value>,
        from_seq: Option<i64>,
    ) -> Result<Value, String> {
        self.send_fold(endpoint, log, seed, from_seq, None, None, false)
    }

    fn call_fold_filtered(
        &self,
        endpoint: &FoldEndpoint,
        log: &ColdLog,
        seed: Option<&Value>,
        from_seq: Option<i64>,
        filter: crate::projections::FoldFilter<'_>,
    ) -> Result<Value, String> {
        self.send_fold(
            endpoint,
            log,
            seed,
            from_seq,
            filter.event_types,
            filter.data_fields,
            filter.compact_stream,
        )
    }
}

/// The client-view seam over one copied vtable: calls the registrant's
/// view endpoint (`{state}` → `{value}`) — the dsh `wire.view` executed on
/// the owner side.
struct WireViewCaller {
    link: HostLink,
}

impl ViewCaller for WireViewCaller {
    fn call_view(
        &self,
        endpoint: &ViewEndpoint,
        state: &serde_json::Value,
    ) -> Result<Option<serde_json::Value>, String> {
        let bytes = serde_json::to_vec(&serde_json::json!({ "state": state }))
            .map_err(|error| format!("projection view encode failed: {error}"))?;
        let reply = self
            .link
            .require(&endpoint.service, endpoint.method, &bytes)?;
        let reply: serde_json::Value = serde_json::from_slice(&reply)
            .map_err(|error| format!("projection view reply decode failed: {error}"))?;
        // `{value}` is the wire value; a reply without the key is the
        // registrant declining this state (the dsh view-throws arm).
        Ok(reply.get("value").cloned())
    }
}

/// The shell state: the projections registry (the persistence-side state
/// stayed behind in fr-session).
pub struct ShellState {
    projections: Projections,
}

impl std::fmt::Debug for ShellState {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ShellState")
            .field("projections", &self.projections)
            .finish_non_exhaustive()
    }
}

impl ShellState {
    /// Assembles the state over the persistence cold-read face and the
    /// fold-call vtable; `None` declines the activation fail-closed (the
    /// relay cannot exist without its fold-call leg — the approval-shell
    /// judgment).
    #[must_use]
    pub fn try_new(link: Option<HostLink>) -> Option<Self> {
        let link = link?;
        let mut projections = Projections::new(
            Arc::new(SpColdRead { link }),
            Arc::new(WireFoldCaller { link }),
        );
        projections.attach_owner_probe(Arc::new(link));
        projections.attach_change_sink(Arc::new(link));
        projections.attach_view_caller(Arc::new(WireViewCaller { link }));
        Some(Self { projections })
    }

    /// Serves one method invocation against the registry (the pure
    /// testable face).
    ///
    /// # Errors
    ///
    /// Returns the failure text the host surfaces as `STATUS_FAILED`.
    pub fn serve(&mut self, method: u32, payload: &[u8]) -> Result<Vec<u8>, String> {
        self.projections.serve(method, payload)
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
    // SAFETY: same host buffer contract as `plugin_name`.
    if unsafe { write_out(DESCRIPTOR, out, cap, len) } {
        STATUS_OK
    } else {
        STATUS_CAPACITY
    }
}

// ABI v3 hands the outbound `HostExports` vtable here; the relay copies it
// by value (the sanctioned pattern) and the copy lives no longer than this
// activation — the state it feeds is dropped in `teardown`, before the
// documented UB window opens.
unsafe extern "C" fn setup(
    host: *const HostExports,
    config: *const u8,
    config_len: usize,
) -> *mut std::os::raw::c_void {
    let link = if host.is_null() {
        None
    } else {
        // SAFETY: the vtable contract guarantees validity for this call;
        // copying by value is the sanctioned pattern (dylib-plugin.md).
        Some(HostLink::new(unsafe { *host }))
    };
    let config_bytes: &[u8] = if config.is_null() {
        b"null"
    } else {
        // SAFETY: the activation contract keeps `config` readable for
        // this call; absent config arrives as null (the fr-ptc judgment).
        unsafe { std::slice::from_raw_parts(config, config_len) }
    };
    let Ok(config_value) = serde_json::from_slice::<serde_json::Value>(config_bytes) else {
        return std::ptr::null_mut();
    };
    if fr_schema::validate_plugin_config("fr-session-projections", &config_value).is_err() {
        return std::ptr::null_mut();
    }
    let Some(state) = ShellState::try_new(link) else {
        // Decline activation (null handle): the relay cannot exist
        // without its fold-call leg.
        return std::ptr::null_mut();
    };
    Box::into_raw(Box::new(state)).cast::<std::ffi::c_void>()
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
    // SAFETY: the host passes back a handle previously returned by `setup`
    // and not yet released via `teardown`.
    let state = unsafe { &mut *(handle.cast::<ShellState>()) };
    let payload: &[u8] = if in_len == 0 || in_data.is_null() {
        &[]
    } else {
        // SAFETY: `in_len` is nonzero and `in_data` non-null here, valid
        // for `in_len` readable bytes per the host contract.
        unsafe { std::slice::from_raw_parts(in_data, in_len) }
    };
    let reply = match state.serve(method, payload) {
        Ok(reply) => reply,
        Err(message) => {
            let body = serde_json::json!({ "error": message }).to_string();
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
    // No listeners: the descriptor's listen map stays empty, so the host
    // never routes events here. A projection cell advances on READ (the next
    // `STATE_OF`/`CHECKPOINT` catches it up through the fold endpoint), not
    // on event delivery: driving from the event thread would `require` a
    // registrant's fold endpoint while that registrant's own event handler
    // holds its instance lock (the decision-51 reentrancy ring). dsh can
    // drive on event because its `apply` is in-process; fr's fold is a
    // cross-plugin call, so the advance belongs on the read thread.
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
    drop(unsafe { Box::from_raw(handle.cast::<ShellState>()) });
}

/// Export table for the fr-session-projections dylib artifact; the host
/// resolves this symbol by name at load time.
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

// Rust guideline compliant 2026-11-12

#[cfg(test)]
mod tests {
    use super::{DESCRIPTOR, HostLink, ShellState};
    use crate::projections::{
        ColdLog, FoldEndpoint, METHOD_REGISTER, METHOD_STATE_OF, SERVICE_NAME,
    };
    use dougong_abi::HostExports;
    use serde_json::{Value, json};
    use std::sync::Mutex;

    /// Test double for the host side of `dispatch` (D32): no projections
    /// test drives an outbound dispatch, so any surprise call fails loudly.
    #[cfg(test)]
    const unsafe extern "C" fn noop_dispatch(
        _host: *mut std::ffi::c_void,
        _event: *const u8,
        _event_len: usize,
        _mode: u32,
        _payload: *const u8,
        _payload_len: usize,
        _out_buf: *mut u8,
        _cap: usize,
        _out_len: *mut usize,
    ) -> i32 {
        dougong_abi::STATUS_FAILED
    }

    /// A scripted host whose require records every call and answers the
    /// persistence cold-read leg with a fixed stored log and the fold leg
    /// with a fixed state (the real vtable is exercised — only the far
    /// side is scripted).
    #[derive(Default)]
    struct ScriptedHost {
        requires: Mutex<Vec<(String, u32, Value)>>,
        log: Value,
        state: Value,
        /// Whether the scripted session is live: a live session answers the
        /// `SESSION_READ` face (method 9); a stored one refuses it and the
        /// cold read falls through to the persisted face (method 1003).
        live: bool,
        /// A non-liveness `SESSION_READ` failure text: when set, the live read
        /// fails with this message (NOT the `not live` family), so the cold
        /// read must propagate it rather than fall through.
        live_read_error: Option<String>,
    }

    // SAFETY: the recorded state is only touched behind its mutex from
    // the vtable callbacks, which the ABI contract may invoke from any
    // plugin thread.
    unsafe impl Send for ScriptedHost {}
    // SAFETY: same mutex-only access contract as `Send`.
    unsafe impl Sync for ScriptedHost {}

    unsafe extern "C" fn scripted_require(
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
        // ScriptedHost reference the test set.
        let host = unsafe { &*(host.cast::<ScriptedHost>()) };
        // SAFETY: the name buffer is valid for `service_len` per the
        // vtable contract.
        let service = unsafe {
            String::from_utf8_lossy(std::slice::from_raw_parts(service, service_len)).into_owned()
        };
        let payload: Value = if in_len == 0 || in_data.is_null() {
            Value::Null
        } else {
            // SAFETY: nonzero length with a non-null pointer, valid for
            // `in_len` bytes.
            serde_json::from_slice(unsafe { std::slice::from_raw_parts(in_data, in_len) })
                .unwrap_or(Value::Null)
        };
        host.requires
            .lock()
            .expect("lock")
            .push((service.clone(), method, payload));
        // The live read face (method 9): a live session answers with its
        // header and events; a stored session refuses it with a failure
        // status (the `not live` family), so the cold read falls through to
        // the persisted face.
        if (service.as_str(), method) == ("session-persistence", 9) {
            if let Some(error) = &host.live_read_error {
                // SAFETY: caller-owned out-buffer contract.
                let _ = unsafe { dougong_abi::write_out(error.as_bytes(), out, cap, out_len) };
                return dougong_abi::STATUS_FAILED;
            }
            if host.live {
                let reply = json!({
                    "header": host.log.get("header").cloned().unwrap_or(Value::Null),
                    "inheritedEventCount": host
                        .log
                        .get("inheritedEventCount")
                        .cloned()
                        .unwrap_or_else(|| json!(0)),
                    "events": host
                        .log
                        .get("events")
                        .cloned()
                        .unwrap_or_else(|| json!([])),
                })
                .to_string();
                // SAFETY: caller-owned out-buffer contract.
                return if unsafe { dougong_abi::write_out(reply.as_bytes(), out, cap, out_len) } {
                    dougong_abi::STATUS_OK
                } else {
                    dougong_abi::STATUS_CAPACITY
                };
            }
            let message = b"session \"s1\" is not live in this store";
            // SAFETY: caller-owned out-buffer contract.
            let _ = unsafe { dougong_abi::write_out(message, out, cap, out_len) };
            return dougong_abi::STATUS_FAILED;
        }
        let reply = match (service.as_str(), method) {
            // The real persistence face replies `{}` (no `log` key) when
            // the session has no stored log (service.rs readColdSessionLog
            // wire form).
            ("session-persistence", 1003) if host.log.is_null() => json!({}),
            ("session-persistence", 1003) => json!({ "log": host.log }),
            (_, _) => json!({ "state": host.state }),
        }
        .to_string();
        // SAFETY: caller-owned out-buffer contract.
        if unsafe { dougong_abi::write_out(reply.as_bytes(), out, cap, out_len) } {
            dougong_abi::STATUS_OK
        } else {
            dougong_abi::STATUS_CAPACITY
        }
    }

    unsafe extern "C" fn ok_emit(
        _host: *mut std::ffi::c_void,
        _event: *const u8,
        _event_len: usize,
        _payload: *const u8,
        _payload_len: usize,
    ) -> i32 {
        dougong_abi::STATUS_OK
    }

    unsafe extern "C" fn ok_grant(
        _host: *mut std::ffi::c_void,
        _target: *const u8,
        _target_len: usize,
        _granted: *const u8,
        _granted_len: usize,
    ) -> i32 {
        dougong_abi::STATUS_OK
    }

    fn scripted_exports(host: &'static ScriptedHost) -> HostExports {
        HostExports {
            host_handle: std::ptr::from_ref(host)
                .cast::<std::os::raw::c_void>()
                .cast_mut(),
            require: scripted_require,
            emit: ok_emit,
            grant: ok_grant,
            dispatch: noop_dispatch,
            realm_spawn: fr_wire::vtable::realm_stubs::spawn,
            realm_retire: fr_wire::vtable::realm_stubs::retire,
            realm_require: fr_wire::vtable::realm_stubs::require,
            ..fr_wire::vtable::inert_host_exports()
        }
    }

    #[test]
    fn descriptor_declares_the_split_faces() {
        let parsed: Value = serde_json::from_slice(DESCRIPTOR).expect("descriptor is JSON");
        assert_eq!(
            parsed["provide"],
            serde_json::json!(["session-projections"])
        );
        assert_eq!(parsed["inject"], serde_json::json!(["session-persistence"]));
        assert_eq!(parsed["name"], "fr-session-projections");
        // The registry advances cells on READ, never on event delivery: a
        // `session/event` drive would `require` a registrant's fold endpoint
        // while that registrant's own event handler holds its instance lock
        // (the decision-51 reentrancy ring). The listener map therefore stays
        // empty.
        assert_eq!(parsed["listen"], serde_json::json!({}));
    }

    #[test]
    fn wire_constants_match_the_fr_wire_table() {
        assert_eq!(
            SERVICE_NAME,
            fr_wire::services::session_projections::SERVICE_NAME
        );
        assert_eq!(
            METHOD_REGISTER,
            fr_wire::services::session_projections::METHOD_REGISTER
        );
        assert_eq!(
            METHOD_STATE_OF,
            fr_wire::services::session_projections::METHOD_STATE_OF
        );
        assert_eq!(
            crate::projections::METHOD_UPDATE,
            fr_wire::services::session_projections::METHOD_UPDATE
        );
        assert_eq!(
            crate::projections::METHOD_CHECKPOINT,
            fr_wire::services::session_projections::METHOD_CHECKPOINT
        );
        assert_eq!(
            crate::projections::METHOD_HYDRATE,
            fr_wire::services::session_projections::METHOD_HYDRATE
        );
        assert_eq!(
            crate::projections::METHOD_VIEW,
            fr_wire::services::session_projections::METHOD_VIEW
        );
    }

    /// The split's routing pin (REQ-FR-SESSION-PROJECTIONS-3): a `STATE_OF`
    /// relay miss on a STORED session cold-reads through the persistence read
    /// face (service `session-persistence`, method 1003) and drives the
    /// registrant's fold endpoint with the returned log — never a direct disk
    /// read.
    #[test]
    fn state_of_relay_routes_the_cold_read_through_the_persistence_face() {
        let host = Box::leak(Box::new(ScriptedHost {
            requires: Mutex::new(Vec::new()),
            log: json!({
                "header": { "id": "s1" },
                "inheritedEventCount": 0,
                "events": [{ "type": "permission/preset", "seq": 0, "data": { "preset": "read-only" } }],
            }),
            state: json!({ "preset": "read-only" }),
            live: false,
            ..ScriptedHost::default()
        })) as &'static ScriptedHost;
        let mut state = ShellState::try_new(Some(HostLink::new(scripted_exports(host))))
            .expect("activation over the scripted vtable");
        let registration = json!({
            "key": "permissions",
            "stateVersion": 2,
            "fold": { "service": "permission-presets", "method": 2 },
        });
        state
            .serve(METHOD_REGISTER, registration.to_string().as_bytes())
            .expect("register");
        let reply = state
            .serve(
                METHOD_STATE_OF,
                json!({ "id": "s1", "key": "permissions" })
                    .to_string()
                    .as_bytes(),
            )
            .expect("relay");
        assert_eq!(
            serde_json::from_slice::<Value>(&reply).expect("json"),
            json!({ "state": { "preset": "read-only" } })
        );
        let requires = host.requires.lock().expect("lock");
        assert_eq!(
            requires.len(),
            3,
            "one live-read probe + one persisted cold read + one fold call"
        );
        assert_eq!(requires[0].0, "session-persistence");
        assert_eq!(requires[0].1, 9, "the live read is probed first");
        assert_eq!(requires[1].0, "session-persistence");
        assert_eq!(requires[1].1, 1003, "the stored read answers the probe");
        assert_eq!(requires[1].2["id"], "s1");
        assert_eq!(requires[2].0, "permission-presets");
        assert_eq!(requires[2].1, 2);
        assert_eq!(requires[2].2["header"]["id"], "s1");
        assert_eq!(requires[2].2["inheritedEventCount"], 0);
        assert_eq!(requires[2].2["events"][0]["type"], "permission/preset");
        assert_eq!(requires[2].2["seed"], Value::Null);
        assert_eq!(requires[2].2["fromSeq"], Value::Null);
    }

    /// A LIVE session's relay miss folds the in-memory log directly (the dsh
    /// drive reads the live Session, never disk): the `SESSION_READ` probe
    /// answers and the persisted face is never consulted.
    #[test]
    fn state_of_relay_reads_a_live_session_from_the_live_face() {
        let host = Box::leak(Box::new(ScriptedHost {
            requires: Mutex::new(Vec::new()),
            log: json!({
                "header": { "id": "s1" },
                "inheritedEventCount": 0,
                "events": [{ "type": "permission/preset", "seq": 0, "data": { "preset": "read-only" } }],
            }),
            state: json!({ "preset": "read-only" }),
            live: true,
            ..ScriptedHost::default()
        })) as &'static ScriptedHost;
        let mut state = ShellState::try_new(Some(HostLink::new(scripted_exports(host))))
            .expect("activation over the scripted vtable");
        let registration = json!({
            "key": "permissions",
            "stateVersion": 2,
            "fold": { "service": "permission-presets", "method": 2 },
        });
        state
            .serve(METHOD_REGISTER, registration.to_string().as_bytes())
            .expect("register");
        state
            .serve(
                METHOD_STATE_OF,
                json!({ "id": "s1", "key": "permissions" })
                    .to_string()
                    .as_bytes(),
            )
            .expect("relay");
        let requires = host.requires.lock().expect("lock").clone();
        assert!(
            !requires
                .iter()
                .any(|(service, method, _)| service == "session-persistence" && *method == 1003),
            "a live session never falls through to the persisted face"
        );
    }

    /// A persistence cold read without a stored log (a stored session) answers
    /// the fresh-log arm: the wire form omits the state.
    #[test]
    fn a_logless_cold_read_fails_closed() {
        let host = Box::leak(Box::new(ScriptedHost {
            requires: Mutex::new(Vec::new()),
            log: Value::Null,
            state: json!({ "unused": true }),
            live: false,
            ..ScriptedHost::default()
        })) as &'static ScriptedHost;
        let mut state = ShellState::try_new(Some(HostLink::new(scripted_exports(host))))
            .expect("activation over the scripted vtable");
        let registration = json!({
            "key": "permissions",
            "stateVersion": 2,
            "fold": { "service": "permission-presets", "method": 2 },
        });
        state
            .serve(METHOD_REGISTER, registration.to_string().as_bytes())
            .expect("register");
        let reply = state
            .serve(
                METHOD_STATE_OF,
                json!({ "id": "s1", "key": "permissions" })
                    .to_string()
                    .as_bytes(),
            )
            .expect("fresh-log arm");
        assert_eq!(
            serde_json::from_slice::<Value>(&reply).expect("json"),
            json!({})
        );
        let requires = host.requires.lock().expect("lock");
        assert_eq!(
            requires.len(),
            2,
            "the live probe + the persisted cold read ran; the fold did not"
        );
        assert_eq!(requires[0].1, 9);
        assert_eq!(requires[1].1, 1003);
    }

    /// A NON-liveness live-read failure propagates instead of silently folding
    /// the not-yet-flushed disk tail (the stale-watermark shape the live-first
    /// read exists to prevent): only the `not live` family falls through.
    #[test]
    fn a_non_liveness_live_read_failure_propagates() {
        let host = Box::leak(Box::new(ScriptedHost {
            requires: Mutex::new(Vec::new()),
            log: json!({
                "header": { "id": "s1" },
                "inheritedEventCount": 0,
                "events": [{ "type": "permission/preset", "seq": 0, "data": { "preset": "read-only" } }],
            }),
            state: json!({ "preset": "read-only" }),
            live: true,
            live_read_error: Some("session persistence is busy".to_owned()),
        })) as &'static ScriptedHost;
        let mut state = ShellState::try_new(Some(HostLink::new(scripted_exports(host))))
            .expect("activation over the scripted vtable");
        let registration = json!({
            "key": "permissions",
            "stateVersion": 2,
            "fold": { "service": "permission-presets", "method": 2 },
        });
        state
            .serve(METHOD_REGISTER, registration.to_string().as_bytes())
            .expect("register");
        let error = state
            .serve(
                METHOD_STATE_OF,
                json!({ "id": "s1", "key": "permissions" })
                    .to_string()
                    .as_bytes(),
            )
            .expect_err("a genuine live-read failure is not a silent miss");
        assert!(
            error.contains("projection live read failed"),
            "the refusal names the live read: {error}"
        );
        let requires = host.requires.lock().expect("lock").clone();
        assert!(
            !requires
                .iter()
                .any(|(service, method, _)| service == "session-persistence" && *method == 1003),
            "a non-liveness failure must NOT fall through to the persisted face"
        );
    }

    #[test]
    fn a_null_host_declines_the_activation() {
        assert!(ShellState::try_new(None).is_none());
    }
    #[test]
    fn fold_request_events_drops_the_seeded_prefix() {
        let log = ColdLog {
            header: json!({ "id": "s1" }),
            inherited_event_count: 0,
            events: vec![
                json!({ "seq": 0, "type": "a" }),
                json!({ "seq": 1, "type": "b" }),
                json!({ "seq": 2, "type": "c" }),
            ],
        };
        let tail: Vec<i64> = super::fold_request_events(&log, Some(1))
            .into_iter()
            .filter_map(|event| event.get("seq").and_then(Value::as_i64))
            .collect();
        assert_eq!(tail, vec![2]);
        assert_eq!(super::fold_request_events(&log, None).len(), 3);
        assert_eq!(super::fold_request_events(&log, Some(2)).len(), 0);
    }

    #[test]
    fn state_of_reuses_the_folded_cell_and_requests_only_the_tail() {
        let host = Box::leak(Box::new(ScriptedHost {
            requires: Mutex::new(Vec::new()),
            log: json!({
                "header": { "id": "s1" },
                "inheritedEventCount": 0,
                "events": [
                    { "type": "permission/preset", "seq": 0, "data": { "preset": "read-only" } },
                    { "type": "permission/preset", "seq": 1, "data": { "preset": "workspace-write" } },
                ],
            }),
            state: json!({ "preset": "workspace-write" }),
            live: true,
            ..ScriptedHost::default()
        })) as &'static ScriptedHost;
        let mut state = ShellState::try_new(Some(HostLink::new(scripted_exports(host))))
            .expect("activation over the scripted vtable");
        let registration = json!({
            "key": "permissions",
            "stateVersion": 2,
            "fold": { "service": "permission-presets", "method": 2 },
        });
        state
            .serve(METHOD_REGISTER, registration.to_string().as_bytes())
            .expect("register");
        for _ in 0..2 {
            state
                .serve(
                    METHOD_STATE_OF,
                    json!({ "id": "s1", "key": "permissions" })
                        .to_string()
                        .as_bytes(),
                )
                .expect("relay");
        }
        let requires = host.requires.lock().expect("lock").clone();
        let live_reads: Vec<Value> = requires
            .iter()
            .filter(|(service, method, _)| service == "session-persistence" && *method == 9)
            .map(|(_, _, payload)| payload.clone())
            .collect();
        assert_eq!(live_reads.len(), 2);
        assert_eq!(live_reads[0].get("from"), None, "first read is full");
        assert_eq!(
            live_reads[1].get("from"),
            Some(&json!(2)),
            "second read resumes after the folded watermark"
        );
        let folds = requires
            .iter()
            .filter(|(service, _, _)| service == "permission-presets")
            .count();
        assert_eq!(folds, 1, "a covering cell skips the fold endpoint");
    }

    #[test]
    fn wire_fold_caller_sends_only_rows_past_from_seq() {
        let host = Box::leak(Box::new(ScriptedHost {
            requires: Mutex::new(Vec::new()),
            state: json!({ "preset": "workspace-write" }),
            ..ScriptedHost::default()
        })) as &'static ScriptedHost;
        let caller = super::WireFoldCaller {
            link: HostLink::new(scripted_exports(host)),
        };
        let log = ColdLog {
            header: json!({ "id": "s1" }),
            inherited_event_count: 0,
            events: (0..3)
                .map(|seq| json!({ "seq": seq, "type": "permission/preset", "data": { "preset": "x" } }))
                .collect(),
        };
        let endpoint = FoldEndpoint {
            service: "permission-presets".to_owned(),
            method: 2,
        };
        let seed = json!({ "preset": "old" });
        super::FoldCaller::call_fold(&caller, &endpoint, &log, Some(&seed), Some(1))
            .expect("fold reply");
        let requires = host.requires.lock().expect("lock");
        let payload = requires[0].2.clone();
        drop(requires);
        assert_eq!(payload["fromSeq"], 1);
        assert_eq!(payload["events"].as_array().map(Vec::len), Some(1));
        assert_eq!(payload["events"][0]["seq"], 2);
    }
}

// Rust guideline compliant 2026-11-12
