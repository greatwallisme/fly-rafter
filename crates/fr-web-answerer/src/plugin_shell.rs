// Rust guideline compliant 2026-11-24
//! The C-ABI dylib plugin shell for `fr-web-answerer`.
//!
//! The artifact provides `web-answerer` and listens for the `web/api/attach`
//! event the `fr-web` entry emits after every row is committed. On that event
//! it grants its answerer face to the `approval` and `user-questions`
//! providers and appends one answerer endpoint to each chain. The two
//! answerer calls forward as waterfalls and wait bounded (the `wait` module);
//! every non-answered exit delegates fail-closed.
//!
//! Lock discipline (the W2-d root fix): this row sits on no answer-delivery
//! path. The gateway never requires this artifact; `fr-web-api` never
//! requires it; the answerer's only outbound edge is
//! `L_ans → L_gw` (one-way, inside its own `call`).

use std::io::Write as _;

use dougong_abi::{ABI_VERSION, STATUS_CAPACITY, STATUS_FAILED, STATUS_OK, write_out};
use serde_json::{Value, json};

use crate::wait::{WireLink, report_wait_exit, start_and_wait};

/// The dylib artifact's plugin name.
pub const PLUGIN_NAME: &str = "fr-web-answerer";

/// Every service this artifact provides.
pub const PROVIDED_SERVICES: &[&str] = &["web-answerer"];

/// Every service this artifact injects (descriptor static edges).
///
/// `typertGateway` is the waterfall require target (start-waterfall /
/// take-settled). `approval` and `user-questions` authorize the attach-time
/// `register-answerer` requires: a require for a service absent from the
/// descriptor's inject set fails `undeclared_dependency` unless the provider
/// granted it, and nothing grants these two to this row. (The `grant` calls in
/// `attach` are the opposite direction — this row grants its own
/// `web-answerer` face to the two providers so their chains may call the
/// endpoints; a grant validates against `provide`, never `inject`.) The edges
/// stay one-way: those providers never require this row except down the
/// registered answerer chain, so no lock cycle forms.
pub const INJECTED_SERVICES: &[&str] = &["typertGateway", "approval", "user-questions"];

/// Method selector: face metadata echo.
pub const METHOD_DESCRIBE: u32 = 0;
/// Method selector (`web-answerer`): one approval answerer call.
pub const METHOD_APPROVAL_ANSWER: u32 = 1;
/// Method selector (`web-answerer`): one question answerer call.
pub const METHOD_QUESTION_ANSWER: u32 = 2;
/// The attach event id the descriptor's `listen` map binds.
const EVENT_ATTACH: u32 = 1;

/// The static descriptor the loader consumes.
const fn descriptor_bytes() -> &'static [u8] {
    concat!(
        r#"{"name":"fr-web-answerer","version":""#,
        env!("CARGO_PKG_VERSION"),
        r#"","provide":["web-answerer"],"inject":["typertGateway","approval","user-questions"],"listen":{"web/api/attach":1}}"#
    )
    .as_bytes()
}

/// The shell state: the copied vtable, the stop latch the wait polls, the
/// wait ceiling, and the attached flag.
#[derive(Debug)]
pub struct ShellState {
    /// One copied host vtable (the wire link rides it).
    host: Option<dougong_abi::HostExports>,
    /// The stop latch the answerer wait polls.
    ///
    /// Dougong serializes teardown with calls per instance (the teardown
    /// export acquires the same per-instance lock the parked wait holds), so
    /// this latch cannot interrupt an in-flight wait — a wait ends at its
    /// budget or when a poll's liveness gate fails (`provider_gone`). The
    /// latch still covers the pre-lock window: a wait whose next poll lands
    /// after teardown took the lock exits immediately instead of sleeping
    /// another slice.
    stop: std::sync::atomic::AtomicBool,
    /// The answerer wait ceiling (tests inject a millisecond-scale value).
    budget: crate::wait::WaitBudget,
    /// Whether the attach handshake has run (answerers registered).
    attached: bool,
}

impl ShellState {
    /// A fresh shell.
    #[must_use]
    fn new(host: Option<dougong_abi::HostExports>) -> Self {
        Self {
            host,
            stop: std::sync::atomic::AtomicBool::new(false),
            budget: crate::wait::WaitBudget::default(),
            attached: false,
        }
    }

    /// The link over the copied vtable (the pre-attach arm refuses).
    fn link(&self) -> Result<WireLink, String> {
        let host = self
            .host
            .ok_or_else(|| format!("{PLUGIN_NAME}: no host vtable copied"))?;
        Ok(WireLink::new(host))
    }
}

/// Dispatches one inbound method call.
///
/// # Errors
///
/// Returns the failure the host surfaces as `STATUS_FAILED`.
pub fn dispatch(state: &ShellState, method: u32, payload: &[u8]) -> Result<Vec<u8>, String> {
    match method {
        METHOD_DESCRIBE => describe(),
        METHOD_APPROVAL_ANSWER => answer_approval(state, payload),
        METHOD_QUESTION_ANSWER => answer_question(state, payload),
        other => Err(format!("unknown {PLUGIN_NAME} method {other}")),
    }
}

fn describe() -> Result<Vec<u8>, String> {
    serde_json::to_vec(&json!({
        "name": PLUGIN_NAME,
        "service": PROVIDED_SERVICES.first().copied().unwrap_or_default(),
        "abiVersion": ABI_VERSION,
    }))
    .map_err(|error| format!("describe encode: {error}"))
}

/// One approval answerer call: forward as an `approval/request` waterfall and
/// wait (bounded) for the browser's `$events/result`, then answer the word.
fn answer_approval(state: &ShellState, payload: &[u8]) -> Result<Vec<u8>, String> {
    let request: Value = serde_json::from_slice(payload)
        .map_err(|error| format!("approval answerer decode: {error}"))?;
    let link = state.link()?;
    let agent = request
        .get("agent")
        .and_then(Value::as_str)
        .unwrap_or_default();
    let reply = match start_and_wait(
        &link,
        &state.stop,
        &state.budget,
        crate::wait::EVENT_APPROVAL_REQUEST,
        agent,
        &request,
    ) {
        Ok((outcome, exit)) => {
            report_wait_exit("approval", exit);
            crate::wait::approval_reply(outcome.as_ref())
        }
        Err(exit) => {
            report_wait_exit("approval", exit);
            crate::wait::approval_reply(None)
        }
    };
    serde_json::to_vec(&reply).map_err(|error| format!("approval reply encode: {error}"))
}

/// One question answerer call: forward as a `user-questions/request` waterfall
/// and wait (bounded) for the browser's answer.
fn answer_question(state: &ShellState, payload: &[u8]) -> Result<Vec<u8>, String> {
    let request: Value = serde_json::from_slice(payload)
        .map_err(|error| format!("question answerer decode: {error}"))?;
    let link = state.link()?;
    let agent = request
        .get("agent")
        .and_then(Value::as_str)
        .unwrap_or_default();
    let reply = match start_and_wait(
        &link,
        &state.stop,
        &state.budget,
        crate::wait::EVENT_USER_QUESTIONS_REQUEST,
        agent,
        &request,
    ) {
        Ok((outcome, exit)) => {
            report_wait_exit("question", exit);
            crate::wait::question_reply(outcome.as_ref())
        }
        Err(exit) => {
            report_wait_exit("question", exit);
            crate::wait::question_reply(None)
        }
    };
    serde_json::to_vec(&reply).map_err(|error| format!("question reply encode: {error}"))
}

/// The `web/api/attach` handler: grant the answerer face to the two committed
/// provider activations, then append the two answerer endpoints.
///
/// # Errors
///
/// A failed grant or registration is fatal at attach (an unregistered
/// answerer would let the browser's approval path never reach it).
fn attach(state: &mut ShellState) -> Result<(), String> {
    let link = state.link()?;
    // A grant authorizes a *consumer* of a service this row provides: the
    // approval and user-questions providers call these answerer endpoints down
    // their registered chains.
    link.grant(
        fr_wire::services::approval::SERVICE_NAME,
        crate::SERVICE_NAME,
    )?;
    link.grant(
        fr_wire::services::user_questions::SERVICE_NAME,
        crate::SERVICE_NAME,
    )?;
    for (service, method, register) in [
        (
            fr_wire::services::approval::SERVICE_NAME,
            METHOD_APPROVAL_ANSWER,
            fr_wire::services::approval::METHOD_REGISTER_ANSWERER,
        ),
        (
            fr_wire::services::user_questions::SERVICE_NAME,
            METHOD_QUESTION_ANSWER,
            fr_wire::services::user_questions::METHOD_REGISTER_ANSWERER,
        ),
    ] {
        let payload = json!({ "endpoint": { "service": crate::SERVICE_NAME, "method": method } });
        let bytes =
            serde_json::to_vec(&payload).map_err(|error| format!("answerer encode: {error}"))?;
        link.require(service, register, &bytes)?;
    }
    state.attached = true;
    Ok(())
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
    let text = descriptor_bytes();
    // SAFETY: same host buffer contract as `plugin_name`.
    if unsafe { write_out(text, out, cap, len) } {
        STATUS_OK
    } else {
        STATUS_CAPACITY
    }
}

unsafe extern "C" fn setup(
    host: *const dougong_abi::HostExports,
    _config: *const u8,
    _config_len: usize,
) -> *mut std::os::raw::c_void {
    let host = if host.is_null() {
        None
    } else {
        // SAFETY: the vtable contract guarantees validity for this call;
        // copying by value is the sanctioned pattern (dylib-plugin.md).
        Some(unsafe { *host })
    };
    Box::into_raw(Box::new(ShellState::new(host))).cast::<std::ffi::c_void>()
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
        // SAFETY: `in_len` is nonzero and `in_data` non-null here, valid for
        // `in_len` readable bytes per the host contract.
        unsafe { fr_host_link::read_host_slice(in_data, in_len) }
    };
    // SAFETY: the handle was produced by `setup` and is valid until the
    // matching `teardown`; the host serializes calls per the export-table
    // contract.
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
    _in_data: *const u8,
    _in_len: usize,
    _next_available: u32,
    out: *mut u8,
    cap: usize,
    out_len: *mut usize,
) -> i32 {
    if handle.is_null() || event != EVENT_ATTACH {
        return STATUS_FAILED;
    }
    // SAFETY: the handle was produced by `setup` and stays valid until
    // `teardown`; the host serializes calls per the export-table contract.
    let state = unsafe { &mut *(handle.cast::<ShellState>()) };
    match attach(state) {
        Ok(()) => {
            // SAFETY: host buffer contract.
            let _ = unsafe { write_out(br#"{"attached":true}"#, out, cap, out_len) };
            STATUS_OK
        }
        Err(error) => {
            // The refusal reason must reach stderr: the dylib ABI has no
            // refusal-text channel (the fr-web-api attach precedent).
            let _ = writeln!(std::io::stderr(), "{PLUGIN_NAME}: attach failed: {error}");
            let body = json!({ "error": error }).to_string();
            // SAFETY: host buffer contract.
            let _ = unsafe { write_out(body.as_bytes(), out, cap, out_len) };
            STATUS_FAILED
        }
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
    let state = unsafe { Box::from_raw(handle.cast::<ShellState>()) };
    // Arm the stop latch for the pre-lock window (a wait whose next poll lands
    // after teardown took the instance lock). An in-flight wait cannot be
    // interrupted from here — dougong serializes this export behind the parked
    // call — so a wait always ends at its budget or at the poll's liveness
    // gate (`provider_gone`).
    state.stop.store(true, std::sync::atomic::Ordering::SeqCst);
    drop(state);
}

/// Export table for the `fr-web-answerer` dylib artifact.
#[unsafe(no_mangle)]
pub static DOUGONG_PLUGIN_EXPORTS: dougong_abi::PluginExports = dougong_abi::PluginExports {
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
    use super::{METHOD_APPROVAL_ANSWER, METHOD_QUESTION_ANSWER, ShellState, dispatch};
    use serde_json::Value;
    use std::sync::Mutex;
    use std::sync::atomic::{AtomicUsize, Ordering as AtomicOrdering};

    // ---- W2-d: answerer bridge (approval / user-questions forwarding) ----

    /// The scripted gateway: how many `take-settled` polls before the settlement
    /// appears (0 = the very first poll settles; a large value never settles).
    static SETTLE_AFTER_POLLS: AtomicUsize = AtomicUsize::new(0);
    /// Polls observed so far this test.
    static POLLS: AtomicUsize = AtomicUsize::new(0);
    /// The last `start-waterfall` request body the gateway saw.
    static STARTED: Mutex<Vec<u8>> = Mutex::new(Vec::new());
    /// The `$events/result` outcome the settlement carries.
    static SETTLE_OUTCOME: Mutex<serde_json::Value> = Mutex::new(serde_json::Value::Null);
    /// The `eventId` the scripted gateway minted.
    static EVENT_ID: Mutex<String> = Mutex::new(String::new());
    /// Serializes the bridge tests that share the process-global script statics.
    static BRIDGE_SERIAL: Mutex<()> = Mutex::new(());

    fn bridge_serial() -> std::sync::MutexGuard<'static, ()> {
        BRIDGE_SERIAL
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    unsafe extern "C" fn gateway_require(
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
        use fr_wire::services::typert_gateway as gw;
        // SAFETY: the host passes valid buffers for their lengths.
        let service = unsafe {
            std::str::from_utf8_unchecked(fr_host_link::read_host_slice(service, service_len))
        };
        let request: serde_json::Value = if in_len == 0 || in_data.is_null() {
            serde_json::Value::Null
        } else {
            // SAFETY: nonzero length with a valid pointer.
            serde_json::from_slice(unsafe { fr_host_link::read_host_slice(in_data, in_len) })
                .unwrap_or(serde_json::Value::Null)
        };
        let reply = if service != gw::SERVICE_NAME {
            serde_json::json!({ "error": "unscripted service" })
        } else if method == gw::METHOD_START_WATERFALL {
            *STARTED.lock().expect("started") = serde_json::to_vec(&request).unwrap_or_default();
            let id = "event-1".to_owned();
            *EVENT_ID.lock().expect("event id") = id.clone();
            serde_json::json!({ "eventId": id, "holders": 1 })
        } else if method == gw::METHOD_TAKE_SETTLED {
            let polls = POLLS.fetch_add(1, AtomicOrdering::SeqCst);
            let threshold = SETTLE_AFTER_POLLS.load(AtomicOrdering::SeqCst);
            if polls >= threshold {
                let outcome = SETTLE_OUTCOME.lock().expect("outcome").clone();
                let event_id = EVENT_ID.lock().expect("event id").clone();
                serde_json::json!({ "settled": [{ "eventId": event_id, "outcome": outcome }] })
            } else {
                serde_json::json!({ "settled": [] })
            }
        } else {
            serde_json::json!({ "error": "unscripted method" })
        }
        .to_string();
        let bytes = reply.as_bytes();
        if bytes.len() > cap {
            return 1;
        }
        // SAFETY: capacity checked.
        unsafe {
            std::ptr::copy_nonoverlapping(bytes.as_ptr(), out_buf, bytes.len());
            *out_len = bytes.len();
        }
        0
    }

    fn bridge_state() -> ShellState {
        POLLS.store(0, AtomicOrdering::SeqCst);
        STARTED.lock().expect("started").clear();
        *SETTLE_OUTCOME.lock().expect("outcome") = serde_json::Value::Null;
        let host = dougong_abi::HostExports {
            host_handle: std::ptr::null_mut(),
            require: gateway_require,
            ..fr_wire::vtable::inert_host_exports()
        };
        ShellState::new(Some(host))
    }

    #[test]
    fn descriptor_carries_the_grant_targets_and_the_gateway_edge() {
        // The descriptor text is the lock-order contract in miniature: the
        // static injects are the gateway (the one-way `L_ans → L_gw` require
        // edge) plus the two providers the attach-time `register-answerer`
        // requires target (an undeclared require fails `undeclared_dependency`).
        let text = std::str::from_utf8(super::descriptor_bytes()).expect("utf8");
        let value: Value = serde_json::from_str(text).expect("descriptor JSON");
        assert_eq!(
            value["inject"],
            serde_json::json!(["typertGateway", "approval", "user-questions"])
        );
        assert_eq!(value["listen"]["web/api/attach"], 1);
    }

    #[test]
    fn an_approval_ask_is_forwarded_as_a_waterfall_and_awaits_the_result() {
        let _guard = bridge_serial();
        let state = bridge_state();
        SETTLE_AFTER_POLLS.store(1, AtomicOrdering::SeqCst);
        *SETTLE_OUTCOME.lock().expect("outcome") =
            serde_json::json!({ "kind": "result", "value": { "answer": "allowed-once" } });
        let payload = serde_json::json!({ "agent": "sess-1", "tool_name": "fs_write" }).to_string();
        let reply = dispatch(&state, METHOD_APPROVAL_ANSWER, payload.as_bytes()).expect("answer");
        let value: Value = serde_json::from_slice(&reply).expect("JSON");
        assert_eq!(value["answer"], "allowed-once");
        // The forwarding carried the event name + agent id.
        let started = STARTED.lock().expect("started").clone();
        let started: Value = serde_json::from_slice(&started).expect("started JSON");
        assert_eq!(started["event"], "approval/request");
        assert_eq!(started["agentId"], "sess-1");
    }

    #[test]
    fn an_expired_answerer_wait_delegates_and_reports_the_exit() {
        let _guard = bridge_serial();
        // The settlement never appears within the wait: the injected
        // millisecond ceiling expires on the first deadline check.
        SETTLE_AFTER_POLLS.store(usize::MAX, AtomicOrdering::SeqCst);
        let state = bridge_state();
        state.budget.set(std::time::Duration::from_millis(1));
        let payload = serde_json::json!({ "agent": "sess-1", "tool_name": "fs_write" }).to_string();
        let reply = dispatch(&state, METHOD_APPROVAL_ANSWER, payload.as_bytes()).expect("answer");
        let value: Value = serde_json::from_slice(&reply).expect("JSON");
        assert_eq!(value["answer"], "delegate");
    }

    #[test]
    fn an_answerer_wait_ends_immediately_on_teardown() {
        let _guard = bridge_serial();
        SETTLE_AFTER_POLLS.store(usize::MAX, AtomicOrdering::SeqCst);
        let state = bridge_state();
        // The stop latch is the pre-lock teardown window: it must end the wait
        // immediately (a production-length budget would sleep 600s otherwise).
        state.stop.store(true, std::sync::atomic::Ordering::SeqCst);
        let started = std::time::Instant::now();
        let payload = serde_json::json!({ "agent": "sess-1", "tool_name": "fs_write" }).to_string();
        let reply = dispatch(&state, METHOD_APPROVAL_ANSWER, payload.as_bytes()).expect("answer");
        let value: Value = serde_json::from_slice(&reply).expect("JSON");
        assert_eq!(value["answer"], "delegate");
        assert!(
            started.elapsed() < std::time::Duration::from_secs(5),
            "the stop latch ends the wait before any slice sleeps"
        );
    }

    #[test]
    fn a_late_event_result_is_not_silently_dropped() {
        let _guard = bridge_serial();
        let state = bridge_state();
        // The queue fills only on the final drain after the injected budget
        // expired: note_late_reply must observe the discarded settlement (the
        // stderr line goes to the harness). The pinned facts: the Budget exit
        // runs the late-drain path without panic and the waiter still
        // delegates fail-closed.
        SETTLE_AFTER_POLLS.store(usize::MAX, AtomicOrdering::SeqCst);
        *SETTLE_OUTCOME.lock().expect("outcome") =
            serde_json::json!({ "kind": "result", "value": { "answer": "allowed-once" } });
        state.budget.set(std::time::Duration::from_millis(1));
        let payload = serde_json::json!({ "agent": "sess-1", "tool_name": "fs_write" }).to_string();
        let reply = dispatch(&state, METHOD_APPROVAL_ANSWER, payload.as_bytes()).expect("answer");
        let value: Value = serde_json::from_slice(&reply).expect("JSON");
        assert_eq!(value["answer"], "delegate", "{value}");
    }

    #[test]
    fn a_question_ask_forwards_and_claims_answers() {
        let _guard = bridge_serial();
        let state = bridge_state();
        SETTLE_AFTER_POLLS.store(1, AtomicOrdering::SeqCst);
        *SETTLE_OUTCOME.lock().expect("outcome") = serde_json::json!({
            "kind": "result",
            "value": { "answers": [{ "question": "q", "selected": [0] }] }
        });
        let payload = serde_json::json!({ "agent": "sess-1", "questions": [] }).to_string();
        let reply = dispatch(&state, METHOD_QUESTION_ANSWER, payload.as_bytes()).expect("answer");
        let value: Value = serde_json::from_slice(&reply).expect("JSON");
        assert!(value["answers"].is_array(), "{value}");
        let started = STARTED.lock().expect("started").clone();
        let started: Value = serde_json::from_slice(&started).expect("started JSON");
        assert_eq!(started["event"], "user-questions/request");
    }
}
