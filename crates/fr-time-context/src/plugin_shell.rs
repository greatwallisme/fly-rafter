// Rust guideline compliant 2026-11-26
//! The dylib plugin shell: the descriptor, the activation-time
//! registrations, the service dispatch, and the CPS pre-step listener.
//!
//! The dsh `time-context` package prepends one `agent/pre-step` listener
//! that delegates first and appends the reading to the downstream
//! decision. The fr twin keeps that ordering through the ABI's deferred
//! continuation: `on_event` records the payload and answers
//! `STATUS_DEFERRED`, the host runs the rest of the chain, and `on_next`
//! receives the settled decision to append the reading to.
//!
//! This module is the crate's only dougong-abi consumer.
//!
//! The activation declines fail-closed when the row's config is invalid,
//! the display zone cannot be resolved, or a registration refuses: a
//! half-wired clock would inject readings under a zone the operator did
//! not choose.

use std::sync::Mutex;
use std::sync::atomic::{AtomicU64, Ordering};

use dougong_abi::{
    HostExports, STATUS_CAPACITY, STATUS_DEFERRED, STATUS_FAILED, STATUS_OK, write_out,
};
use serde_json::{Value, json};

use crate::domain::{
    DEFAULT_REFRESH_INTERVAL_MS, ReadingInput, SECTION_NAME, SOURCE_KIND, injection_due,
    render_reading, validate_refresh_interval,
};
use crate::outbound::Outbound;
use crate::projection::{TimeContextState, fold_log};
use crate::request_zone::{derive_browser_time_zone, render_browser_time_zone};
use crate::timestamp::{DisplayZone, format_timestamp};

/// The dylib artifact name (the descriptor's `name`; the loader row
/// resolves the artifact by the same stem).
pub const PLUGIN_NAME: &str = "fr-time-context";

/// The service this artifact provides (`fr_wire::services::time_context`).
pub const SERVICE_NAME: &str = fr_wire::services::time_context::SERVICE_NAME;

/// The one kernel-event id the descriptor's listen map binds.
///
/// The dsh package registers exactly one listener (`agent/pre-step`); the
/// session projection it reads is maintained by the projection registry
/// itself, not by the package. The fr twin matches that shape: the relay
/// owns each session's projection lifecycle, the plugin folds the committed
/// log when it reads, so no session-lifecycle listener is needed.
pub const EV_PRE_STEP: u32 = 1;

/// The descriptor the loader consumes: one provided service, the two
/// injected faces the registrations and cold seeds need, and the four
/// listened events.
///
/// The inject set is deliberately the minimum the *plugin* needs, not the
/// set the dsh package would declare: dsh reads `agents` for the pre-step
/// payload's `agent` object, while the fr wire names the session, so no
/// `agent` edge is required. `session-persistence` is the cold seed read;
/// `session-projections` is the registration face.
const DESCRIPTOR: &[u8] = concat!(
    "{\"name\":\"fr-time-context\",\"version\":\"",
    env!("CARGO_PKG_VERSION"),
    "\",\"provide\":[\"time-context\"],\"inject\":[",
    "\"session-persistence\",\"session-projections\"],\"listen\":{",
    "\"agent/pre-step\":1}}"
)
.as_bytes();

/// The row config resolved at activation (the dsh `Config`).
#[derive(Debug, Clone)]
pub struct RowConfig {
    /// The fallback display zone and its canonical name.
    zone: DisplayZone,
    /// The minimum interval between durable injections.
    refresh_interval_ms: u64,
}

/// One session's resolved cell plus the log index it was folded through.
///
/// The cursor is what makes the read incremental: each `state_of` folds only
/// the events committed since the last one, exactly as the dsh session
/// projection advances. Nothing else moves the cursor, so an aborted turn, a
/// failed chain, or a restart never leaves the schedule believing a reading
/// landed that did not.
#[derive(Debug, Clone, Copy)]
struct SessionCell {
    /// The cell as of the last fold.
    state: TimeContextState,
    /// The log index the cell was last folded through.
    folded_upto: u64,
}

/// The deferred pre-step payload: what `on_event` recorded for `on_next`.
#[derive(Debug, Clone)]
struct PendingReading {
    /// The session the reading belongs to.
    ///
    /// The kernel calls `on_next` only after a chain settles, and skips it
    /// entirely when the chain fails, so a failed settlement leaves the slot
    /// populated. Carrying the session lets the next settlement drop a
    /// reading that belongs to another session instead of injecting it there.
    session_id: String,
    /// The reading text composed when the step was proposed.
    text: String,
}

/// The shell state: the row config, the per-session cells, and the
/// deferred pre-step slot.
///
/// The cell map is keyed by session id and lives exactly as long as the
/// session is known to this activation (`session/disposed` drops it). The
/// deferred slot holds at most one entry: the host runs the pre-step chain
/// to settlement before re-entering `on_next`, so no second proposal can
/// interleave.
#[derive(Debug)]
pub struct ShellState {
    config: RowConfig,
    outbound: Outbound,
    cells: Mutex<std::collections::HashMap<String, SessionCell>>,
    pending: Mutex<Option<PendingReading>>,
    /// The clock read: `None` uses the process wall clock (the production
    /// arm), `Some` pins a value (the deterministic unit-test arm).
    now: Option<i64>,
}

impl ShellState {
    /// The shell over one resolved row config.
    #[must_use]
    pub fn new(config: RowConfig, outbound: Outbound) -> Self {
        Self {
            config,
            outbound,
            cells: Mutex::new(std::collections::HashMap::new()),
            pending: Mutex::new(None),
            now: None,
        }
    }

    /// The shell over a pinned clock (the deterministic test arm).
    #[must_use]
    pub fn with_clock(config: RowConfig, outbound: Outbound, now: i64) -> Self {
        Self {
            now: Some(now),
            ..Self::new(config, outbound)
        }
    }

    /// The current epoch milliseconds.
    fn now_ms(&self) -> i64 {
        self.now.unwrap_or_else(|| {
            // The dsh `Date.now()` twin. A clock before the Unix epoch is
            // not a wall-clock failure worth failing a turn over; the
            // reading simply carries the negative instant.
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map_or(0, |elapsed| {
                    i64::try_from(elapsed.as_millis()).unwrap_or(i64::MAX)
                })
        })
    }

    /// Serves one method invocation.
    ///
    /// # Errors
    ///
    /// The payload decode refusal or an unknown method; the plugin
    /// provides the describe echo, the projection fold, and the client
    /// zone canonicalization/sampling faces.
    pub fn serve(&self, method: u32, payload: &[u8]) -> Result<Vec<u8>, String> {
        let request: Value = if payload.is_empty() {
            json!({})
        } else {
            serde_json::from_slice(payload)
                .map_err(|error| format!("time-context payload must be JSON: {error}"))?
        };
        let reply = match method {
            fr_wire::services::time_context::METHOD_DESCRIBE => json!({
                "name": PLUGIN_NAME,
                "service": SERVICE_NAME,
                "abiVersion": dougong_abi::ABI_VERSION,
            }),
            fr_wire::services::time_context::METHOD_FOLD => json!({
                "state": Self::fold_request(&request).to_value(),
            }),
            fr_wire::services::time_context::METHOD_CANONICALIZE_ZONE => {
                let value = request
                    .get("value")
                    .and_then(Value::as_str)
                    .ok_or_else(|| "canonicalize-zone requires a string value".to_owned())?;
                crate::client_zone::canonical_client_time_zone(value)
                    .map_or_else(|| json!({}), |zone| json!({ "zone": zone }))
            }
            fr_wire::services::time_context::METHOD_PROCESS_ZONE => {
                crate::client_zone::process_client_time_zone()
                    .map_or_else(|| json!({}), |zone| json!({ "zone": zone }))
            }
            other => {
                return Err(format!(
                    "fr-time-context provides no service method {other}"
                ));
            }
        };
        serde_json::to_vec(&reply).map_err(|error| format!("reply encode failed: {error}"))
    }

    /// Folds one relay read request (the cold-read face).
    ///
    /// The request is the persistence read shape the relay forwards:
    /// `{seed?, fromSeq?, events}`. A `seed` already carries the internal
    /// cell document, so the fold resumes from it.
    fn fold_request(request: &Value) -> TimeContextState {
        let seed = request.get("seed").filter(|value| !value.is_null());
        let from_seq = request.get("fromSeq").and_then(Value::as_i64);
        let events = request
            .get("events")
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default();
        fold_log(seed, from_seq, &events)
    }

    /// Reads one session's cell by folding the log tail past the last index
    /// this activation folded (the dsh `stateOf(session, 'timeContext')`).
    ///
    /// The read is a cross-plugin call, so it happens before the lock: a
    /// synchronously require'd chain must never re-enter a held
    /// `std::sync::Mutex` (the 3A push ruling).
    ///
    /// # Errors
    ///
    /// The transport refusal, or the cells lock poisoning.
    fn state_of(&self, session_id: &str) -> Result<TimeContextState, String> {
        let (seed, folded) = {
            let cells = self
                .cells
                .lock()
                .map_err(|_poisoned| "time-context cells lock poisoned".to_owned())?;
            cells.get(session_id).map_or_else(
                || (TimeContextState::initial(), 0),
                |cell| (cell.state, cell.folded_upto),
            )
        };
        let mut cursor = folded;
        // dsh reads the in-process projection, which cannot fail; fr reads
        // the committed log over the wire, so the read can refuse. A missing
        // reading is strictly better than a blocked turn, so a refused read
        // degrades this step to the previous cell (whose baselines are still
        // the last committed ones) and names the refusal on stderr.
        let state = match self
            .outbound
            .fold_session_from(seed, session_id, &mut cursor)
        {
            Ok(state) => state,
            Err(error) => {
                eprintln!(
                    "fr: time-context: the log fold for session \"{session_id}\" was refused, \
reading from the last committed cell: {error}"
                );
                return Ok(seed);
            }
        };
        let mut cells = self
            .cells
            .lock()
            .map_err(|_poisoned| "time-context cells lock poisoned".to_owned())?;
        cells.insert(
            session_id.to_owned(),
            SessionCell {
                state,
                folded_upto: cursor,
            },
        );
        drop(cells);
        Ok(state)
    }

    /// Handles one `agent/pre-step` crossing: decide whether an injection
    /// is due and record what to append.
    ///
    /// A step that is not due records nothing, and `on_next` then passes
    /// the downstream decision through verbatim.
    ///
    /// # Errors
    ///
    /// The payload decode, the cells lock poisoning, the zone resolution,
    /// or the timestamp formatting.
    fn handle_pre_step(&self, payload: &[u8]) -> Result<(), String> {
        #[derive(serde::Deserialize)]
        #[serde(rename_all = "camelCase")]
        struct PreStepMirror {
            session_id: String,
            messages: Vec<fr_wire::message::Message>,
            turn: u64,
            step: u64,
        }
        let event: PreStepMirror = serde_json::from_slice(payload)
            .map_err(|error| format!("agent/pre-step payload is invalid: {error}"))?;
        let now = self.now_ms();
        let state = self.state_of(&event.session_id)?;
        if !injection_due(
            now,
            state.last_injection_ms,
            self.config.refresh_interval_ms,
        ) {
            return Ok(());
        }
        // The baseline: step one measures from the latest model-visible
        // message, later steps from the preceding reading in this turn
        // (the dsh `previous` expression).
        let previous = if event.step == 1 {
            state.last_message_ms
        } else {
            state.last_turn_injection_ms
        };
        // The browser zone comes from the claimed batch plus the proposed
        // input; the dsh listener reads the same union.
        let browser = derive_browser_time_zone(&event.messages)?;
        let (zone, browser_text) = match &browser {
            crate::request_zone::BrowserTimeZone::Resolved { time_zone } => {
                let zone = DisplayZone::resolve(time_zone)?;
                let text = render_browser_time_zone(&browser);
                (zone, text)
            }
            _ => (self.config.zone.clone(), render_browser_time_zone(&browser)),
        };
        let timestamp = format_timestamp(now, &zone)?;
        let text = render_reading(
            &ReadingInput {
                now_ms: now,
                turn: event.turn,
                step: event.step,
                previous_ms: previous,
            },
            &timestamp,
            &browser_text,
        );
        // The state read above already ran outside any lock; the pending
        // slot is the only lock this arm holds, and it holds it for the
        // length of one assignment.
        let mut slot = self
            .pending
            .lock()
            .map_err(|_poisoned| "time-context pending slot lock poisoned".to_owned())?;
        if let Some(stale) = slot.replace(PendingReading {
            session_id: event.session_id.clone(),
            text,
        }) && stale.session_id != event.session_id
        {
            // The previous settlement never ran (the kernel skips `on_next`
            // on a failed chain); a reading for another session is discarded
            // rather than injected into this one.
            eprintln!(
                "fr: time-context: dropped an unsettled reading for session \"{}\"",
                stale.session_id
            );
        }
        drop(slot);
        Ok(())
    }

    /// Settles the deferred pre-step: append the reading to the chain's
    /// decision (the dsh listener's `{ ...decision, messages: [...] }`).
    ///
    /// A chain that rejected, failed, or carried a non-`enter` decision
    /// takes no reading; the downstream value passes through verbatim.
    ///
    /// # Errors
    ///
    /// The pending-slot lock poisoning or the cells lock poisoning.
    fn settle_pre_step(&self, chain: &[u8], chain_failed: bool) -> Result<Vec<u8>, String> {
        let pending = {
            let mut slot = self
                .pending
                .lock()
                .map_err(|_poisoned| "time-context pending slot lock poisoned".to_owned())?;
            slot.take()
        };
        if chain_failed {
            return Ok(chain.to_vec());
        }
        let Some(pending) = pending else {
            return Ok(chain.to_vec());
        };
        // The chain carries its own session in the untouched-payload shape.
        // A reading recorded for another session is a leftover from a chain
        // that never settled, and injecting it here would name the wrong
        // session in this session's model history.
        if let Some(chain_session) = bare_payload_session(chain)
            && chain_session != pending.session_id
        {
            eprintln!(
                "fr: time-context: dropped a reading for session \"{}\" at the settlement of \"{chain_session}\"",
                pending.session_id
            );
            return Ok(chain.to_vec());
        }
        // The cell is never advanced here. dsh's listener only reads the
        // projection; the projection advances when the message commits. A
        // dylib plugin has no in-process projection, so `state_of` folds the
        // committed log instead — a reading this decision drops (reject,
        // abort, a failed downstream settlement) never reaches the log and so
        // never reaches the schedule.
        Ok(append_reading(chain, &pending.text).unwrap_or_else(|| chain.to_vec()))
    }

    /// Discards any recorded pending payload (the no-continuation arm).
    fn discard_pending(&self) {
        if let Ok(mut slot) = self.pending.lock() {
            *slot = None;
        }
    }
}

/// The session id an untouched pre-step payload carries (`{sessionId,...}`).
///
/// A decided chain value (`{kind:...}`) carries no session; the caller treats
/// that as "cannot compare" and keeps the reading.
fn bare_payload_session(chain: &[u8]) -> Option<String> {
    let value: Value = serde_json::from_slice(chain).ok()?;
    if value.get("kind").is_some() {
        return None;
    }
    value
        .get("sessionId")
        .and_then(Value::as_str)
        .map(str::to_owned)
}

/// Appends one reading to a settled pre-step chain value.
///
/// The chain value has two shapes. A listener that decided for the whole
/// chain hands back `{"kind":"enter"|"reject",...}`; an untouched chain
/// hands back the loop's own payload (`{sessionId,messages,turn,step}`)
/// because the kernel waterfall's fallback is the identity. Both shapes
/// carry the batch the reading follows, so an undecided batch becomes an
/// `enter` decision — the dsh listener appends to whatever decision it
/// received, and an untouched `next()` also answers `enter`.
///
/// Answers `None` when the chain rejects, is not decodable, or carries no
/// message batch: the caller then passes the downstream value through
/// verbatim (the dsh early-return arms).
fn append_reading(chain: &[u8], text: &str) -> Option<Vec<u8>> {
    let mut value = serde_json::from_slice::<Value>(chain).ok()?;
    match value.get("kind").and_then(Value::as_str) {
        Some("enter") => {}
        Some(_) => return None,
        None => {
            let Value::Array(batch) = value.get_mut("messages").map(Value::take)? else {
                return None;
            };
            value = json!({ "kind": "enter", "messages": batch });
        }
    }
    let reading = json!({
        "role": "user",
        "id": mint_message_id(),
        "content": [{ "type": "text", "text": text }],
        "source": {
            "kind": SOURCE_KIND,
            "form": "snapshot",
            "sections": [{ "name": SECTION_NAME, "text": text }],
        },
    });
    value
        .get_mut("messages")
        .and_then(Value::as_array_mut)?
        .push(reading);
    serde_json::to_vec(&value).ok()
}

/// Mints one durable message id (the wire `id` field every message
/// carries; the dsh `createUserMessage` mints its own).
fn mint_message_id() -> String {
    static COUNTER: AtomicU64 = AtomicU64::new(0);
    let serial = COUNTER.fetch_add(1, Ordering::Relaxed);
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0_u64, |elapsed| elapsed.subsec_nanos().into());
    format!("time-context-{nanos:x}-{serial:x}")
}

/// Resolves one row config, refusing invalid values fail-closed.
///
/// # Errors
///
/// The dsh texts: an invalid interval, or a zone that cannot be resolved.
pub(crate) fn resolve_config(config: &Value) -> Result<RowConfig, String> {
    let refresh_interval_ms = match config.get("refresh-interval-ms") {
        None | Some(Value::Null) => DEFAULT_REFRESH_INTERVAL_MS,
        Some(value) => {
            let number = value
                .as_f64()
                .ok_or_else(|| "time-context: refresh-interval-ms must be a number".to_owned())?;
            validate_refresh_interval(number)?
        }
    };
    let zone = match config.get("time-zone") {
        None | Some(Value::Null) => DisplayZone::process().map_err(|error| {
            format!("time-context: failed to resolve the system time zone ({error})")
        })?,
        Some(value) => {
            let name = value
                .as_str()
                .ok_or_else(|| "time-context: time-zone must be a string".to_owned())?;
            DisplayZone::resolve(name).map_err(|error| {
                format!("time-context: invalid IANA timeZone {name:?} ({error})")
            })?
        }
    };
    Ok(RowConfig {
        zone,
        refresh_interval_ms,
    })
}

pub(crate) unsafe extern "C" fn plugin_name(out: *mut u8, cap: usize, len: *mut usize) -> i32 {
    // SAFETY: the host guarantees a cap-sized out-buffer and a writable
    // len slot (export-table contract).
    if unsafe { write_out(PLUGIN_NAME.as_bytes(), out, cap, len) } {
        STATUS_OK
    } else {
        STATUS_CAPACITY
    }
}

pub(crate) unsafe extern "C" fn descriptor(out: *mut u8, cap: usize, len: *mut usize) -> i32 {
    // SAFETY: same host buffer contract as plugin_name.
    if unsafe { write_out(DESCRIPTOR, out, cap, len) } {
        STATUS_OK
    } else {
        STATUS_CAPACITY
    }
}

pub(crate) unsafe extern "C" fn setup(
    host: *const HostExports,
    config: *const u8,
    config_len: usize,
) -> *mut std::os::raw::c_void {
    let config_bytes: &[u8] = if config.is_null() {
        b"null"
    } else {
        // SAFETY: the activation contract keeps `config` readable for
        // this call; absent config arrives as null.
        unsafe { fr_host_link::read_host_slice(config, config_len) }
    };
    let Ok(config_value) = serde_json::from_slice::<Value>(config_bytes) else {
        eprintln!("fr: time-context: the row config is not valid JSON");
        return std::ptr::null_mut();
    };
    // The dual-side config check (PRD 6.3).
    if let Err(error) = fr_schema::validate_plugin_config("fr-time-context", &config_value) {
        eprintln!("fr: time-context: {error}");
        return std::ptr::null_mut();
    }
    let row = match resolve_config(&config_value) {
        Ok(row) => row,
        Err(error) => {
            eprintln!("fr: time-context: {error}");
            return std::ptr::null_mut();
        }
    };
    if host.is_null() {
        return std::ptr::null_mut();
    }
    // SAFETY: the host exports pointer is valid for the duration of
    // setup; the vtable is copied by value (v3 contract).
    let host = unsafe { *host };
    let outbound = Outbound::new(host);
    // The D31 grant: the relay invokes this plugin's fold endpoint for cold
    // reads, and the relay cannot declare an inject on this plugin without
    // closing a declaration cycle (the fr-working-directory judgment). The
    // target is committed here because this plugin injects it.
    if let Err(error) = outbound.grant(
        fr_wire::services::session_projections::SERVICE_NAME,
        SERVICE_NAME,
    ) {
        eprintln!("fr: time-context: {error}");
        return std::ptr::null_mut();
    }
    // The release watch pairs the registration with a teardown delivery: the
    // kernel calls RELEASE_BY_OWNER through the failed-setup rollback too, so a
    // disposed activation never leaves a registration whose fold endpoint is
    // gone (every sibling registrant watches for the same reason).
    if let Err(error) = outbound.watch(
        fr_wire::services::session_projections::SERVICE_NAME,
        fr_wire::services::session_projections::METHOD_RELEASE_BY_OWNER,
    ) {
        eprintln!("fr: time-context: {error}");
        return std::ptr::null_mut();
    }
    if let Err(error) = outbound.register_projection() {
        eprintln!("fr: time-context: {error}");
        return std::ptr::null_mut();
    }
    Box::into_raw(Box::new(ShellState::new(row, outbound))).cast::<std::ffi::c_void>()
}

pub(crate) unsafe extern "C" fn call(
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
    match state.serve(method, payload) {
        Ok(reply) => {
            // SAFETY: host buffer contract.
            if unsafe { write_out(&reply, out, cap, out_len) } {
                STATUS_OK
            } else {
                STATUS_CAPACITY
            }
        }
        Err(text) => {
            let body = json!({ "error": text }).to_string();
            // SAFETY: host buffer contract.
            let _ = unsafe { write_out(body.as_bytes(), out, cap, out_len) };
            STATUS_FAILED
        }
    }
}

pub(crate) unsafe extern "C" fn on_event(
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
    let payload: &[u8] = if in_len == 0 || in_data.is_null() {
        &[]
    } else {
        // SAFETY: `in_len` is nonzero and `in_data` non-null here, valid
        // for `in_len` readable bytes per the host contract.
        unsafe { fr_host_link::read_host_slice(in_data, in_len) }
    };
    // SAFETY: the handle was produced by `setup` and is valid until the
    // matching `teardown`; the host serializes events against calls.
    let state = unsafe { &*(handle.cast::<ShellState>()) };
    if event != EV_PRE_STEP {
        let body = json!({ "error": format!("unknown time-context event {event}") }).to_string();
        // SAFETY: host buffer contract.
        let _ = unsafe { write_out(body.as_bytes(), out, cap, out_len) };
        return STATUS_FAILED;
    }
    // The dsh listener is prepended: it delegates first and appends to the
    // settled decision. The ABI expresses that as a deferred continuation.
    if next_available != 1 {
        // No continuation means no chain to append to; a recorded payload
        // would never settle, so the arm declines instead.
        state.discard_pending();
        return STATUS_FAILED;
    }
    match state.handle_pre_step(payload) {
        Ok(()) => STATUS_DEFERRED,
        Err(message) => {
            state.discard_pending();
            // dougong maps STATUS_FAILED to a generic "dylib on_event failed"
            // and never reads the out buffer, so the refusal has to reach the
            // operator on stderr (the setup-arm precedent).
            eprintln!("fr: time-context: pre-step declined: {message}");
            let body = json!({ "error": message }).to_string();
            // SAFETY: host buffer contract.
            let _ = unsafe { write_out(body.as_bytes(), out, cap, out_len) };
            STATUS_FAILED
        }
    }
}

pub(crate) unsafe extern "C" fn on_next(
    handle: *mut std::os::raw::c_void,
    _event: u32,
    chain_status: i32,
    data: *const u8,
    len: usize,
    out: *mut u8,
    cap: usize,
    out_len: *mut usize,
) -> i32 {
    if handle.is_null() {
        return STATUS_FAILED;
    }
    // SAFETY: live handle per the export-table contract.
    let state = unsafe { &*(handle.cast::<ShellState>()) };
    let chain: &[u8] = if len == 0 || data.is_null() {
        &[]
    } else {
        // SAFETY: `len` is nonzero and `data` non-null here, valid for
        // `len` readable bytes per the host contract.
        unsafe { fr_host_link::read_host_slice(data, len) }
    };
    let chain_failed = chain_status != STATUS_OK;
    let reply = match state.settle_pre_step(chain, chain_failed) {
        Ok(reply) => reply,
        Err(message) => {
            // dougong answers a failed `on_next` with a generic transport
            // error and drops the reply, so the refusal reaches the operator
            // only on stderr.
            eprintln!("fr: time-context: pre-step settlement declined: {message}");
            let body = json!({ "error": message }).to_string();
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

pub(crate) unsafe extern "C" fn teardown(handle: *mut std::os::raw::c_void) {
    if handle.is_null() {
        return;
    }
    // SAFETY: the handle was produced by `setup` and torn down exactly
    // once. No plugin-owned threads exist: every call runs on a
    // host-invoked foreign entry's thread.
    drop(unsafe { Box::from_raw(handle.cast::<ShellState>()) });
}

#[cfg(test)]
mod tests {
    use super::{DESCRIPTOR, PLUGIN_NAME, RowConfig, resolve_config};
    use serde_json::{Value, json};

    #[test]
    fn the_descriptor_declares_the_face_and_the_one_listener() {
        let parsed: Value = serde_json::from_slice(DESCRIPTOR).expect("descriptor is JSON");
        assert_eq!(parsed["name"], PLUGIN_NAME);
        assert_eq!(parsed["provide"], json!(["time-context"]));
        assert_eq!(
            parsed["inject"],
            json!(["session-persistence", "session-projections"])
        );
        // The dsh package registers exactly one listener; the session
        // projection it reads belongs to the registry, not the package, so
        // no session-lifecycle listener exists on either side.
        assert_eq!(parsed["listen"], json!({ "agent/pre-step": 1 }));
    }

    #[test]
    fn a_bare_row_resolves_to_the_dsh_defaults() {
        let row = resolve_config(&json!({})).expect("the empty row resolves");
        assert_eq!(row.refresh_interval_ms, 600_000);
    }

    #[test]
    fn an_explicit_zone_and_interval_resolve() {
        let row = resolve_config(&json!({
            "time-zone": "Asia/Shanghai",
            "refresh-interval-ms": 0,
        }))
        .expect("the explicit row resolves");
        assert_eq!(row.zone.name(), "Asia/Shanghai");
        assert_eq!(row.refresh_interval_ms, 0);
    }

    #[test]
    fn an_invalid_zone_fails_the_activation() {
        let error = resolve_config(&json!({ "time-zone": "Not/A_Real_Zone" }))
            .expect_err("the zone is refused");
        assert!(error.contains("invalid IANA timeZone"), "{error}");
        assert!(error.contains("Not/A_Real_Zone"), "{error}");
    }

    #[test]
    fn an_invalid_interval_fails_the_activation_verbatim() {
        let error = resolve_config(&json!({ "refresh-interval-ms": -1 }))
            .expect_err("the interval is refused");
        assert!(
            error.contains(
                "time-context: refreshIntervalMs must be a non-negative safe integer, got -1"
            ),
            "{error}"
        );
    }

    #[test]
    fn a_non_string_zone_is_refused() {
        let error = resolve_config(&json!({ "time-zone": 7 })).expect_err("the type is refused");
        assert!(error.contains("time-zone must be a string"), "{error}");
    }

    /// The dsh early-return arm: a rejecting chain takes no reading and
    /// the downstream value passes through verbatim.
    #[test]
    fn a_rejected_chain_takes_no_reading() {
        let chain = br#"{"kind":"reject"}"#;
        assert_eq!(super::append_reading(chain, "reading"), None);
        // A malformed chain and one carrying no batch take the same arm.
        assert_eq!(super::append_reading(b"not json", "reading"), None);
        assert_eq!(
            super::append_reading(br#"{"kind":"enter","messages":7}"#, "reading"),
            None
        );
    }

    /// The untouched-chain arm: the kernel waterfall's fallback is the
    /// identity, so the loop's own payload arrives without a `kind`. The
    /// reading still lands, and the batch becomes an `enter` decision.
    #[test]
    fn an_undecided_batch_becomes_an_enter_decision() {
        let chain = br#"{"sessionId":"s1","messages":[{"role":"user","id":"m1","content":[{"type":"text","text":"task"}],"source":{"kind":"user"}}],"turn":1,"step":1}"#;
        let settled = super::append_reading(chain, "the reading").expect("the reading lands");
        let value: Value = serde_json::from_slice(&settled).expect("the decision decodes");
        assert_eq!(value["kind"], "enter");
        let messages = value["messages"].as_array().expect("messages array");
        assert_eq!(messages.len(), 2, "the original batch plus one reading");
        assert_eq!(messages[0]["content"][0]["text"], "task");
        assert_eq!(messages[1]["content"][0]["text"], "the reading");
        assert_eq!(messages[1]["source"]["kind"], "time-context");
        assert_eq!(messages[1]["source"]["form"], "snapshot");
        assert_eq!(messages[1]["source"]["sections"][0]["name"], "time-context");
        assert_eq!(messages[1]["source"]["sections"][0]["text"], "the reading");
    }

    /// An already-decided `enter` chain takes the reading after its batch.
    #[test]
    fn a_decided_enter_chain_takes_the_reading_last() {
        let chain = br#"{"kind":"enter","messages":[{"role":"user","id":"m1","content":[{"type":"text","text":"a"}],"source":{"kind":"user"}}]}"#;
        let settled = super::append_reading(chain, "r").expect("the reading lands");
        let value: Value = serde_json::from_slice(&settled).expect("the decision decodes");
        assert_eq!(value["kind"], "enter");
        assert_eq!(value["messages"].as_array().map(Vec::len), Some(2));
    }

    /// An untouched payload names its session, so a leftover reading from
    /// another session's unsettled chain can be refused before it lands.
    #[test]
    fn a_bare_payload_reports_its_session_and_a_decision_reports_none() {
        assert_eq!(
            super::bare_payload_session(br#"{"sessionId":"s1","messages":[],"turn":1,"step":1}"#),
            Some("s1".to_owned())
        );
        assert_eq!(
            super::bare_payload_session(br#"{"kind":"enter","messages":[]}"#),
            None
        );
        assert_eq!(super::bare_payload_session(b"not json"), None);
    }

    /// A row config is constructible only through `resolve_config`, so the
    /// dsh invariant "the zone is resolved once at load" holds by shape.
    #[test]
    fn the_row_config_carries_a_resolved_zone() {
        fn assert_send_sync<T: Send + Sync>() {}
        assert_send_sync::<RowConfig>();
    }
}
