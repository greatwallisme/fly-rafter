use super::Ask;
use super::AskKind;
use crate::model::Model;
use crossterm::event::KeyCode;
use crossterm::event::KeyEvent;
use crossterm::event::KeyModifiers;
use dougong_abi::HostExports;
use fr_wire::event::SessionEvent;
use fr_wire::event::SessionEventData;
use fr_wire::event::UnknownEventData;
use fr_wire::ids::SessionSeq;
use serde_json::Value;
use serde_json::json;
use std::collections::VecDeque;
use std::sync::atomic::AtomicU64;
use std::sync::atomic::Ordering;
use std::sync::mpsc::channel;
use std::sync::{Arc, Condvar, Mutex};

/// One gate that parks a fake-host require until the test releases it
/// (the held-plugin-lock stand-in).
pub(super) struct Gate {
    state: Mutex<GateState>,
    ready: Condvar,
}

#[derive(Default)]
struct GateState {
    entered: bool,
    released: bool,
}

impl std::fmt::Debug for Gate {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Gate").finish_non_exhaustive()
    }
}

impl Gate {
    fn new() -> Self {
        Self {
            state: Mutex::new(GateState::default()),
            ready: Condvar::new(),
        }
    }

    /// Blocks the calling worker until the test releases the gate.
    fn park(&self) {
        let mut state = self.state.lock().expect("gate");
        state.entered = true;
        self.ready.notify_all();
        while !state.released {
            state = self.ready.wait(state).expect("gate wait");
        }
        drop(state);
    }

    /// Waits until a require has reached the gate.
    pub(super) fn wait_until_entered(&self) {
        let mut state = self.state.lock().expect("gate");
        while !state.entered {
            state = self.ready.wait(state).expect("gate wait");
        }
        drop(state);
    }

    /// Lets the parked require answer.
    pub(super) fn release(&self) {
        let mut state = self.state.lock().expect("gate");
        state.released = true;
        self.ready.notify_all();
        drop(state);
    }
}

type BlockEntry = ((String, u32), Arc<Gate>);

/// One recorded fake host: the calls, grants, and emissions the shell
/// makes, plus a per-method script queue for the responses.
#[derive(Debug, Default)]
pub(super) struct FakeLink {
    pub(super) calls: Mutex<Vec<(String, u32, Value)>>,
    pub(super) grants: Mutex<Vec<(String, String)>>,
    pub(super) emits: Mutex<Vec<(String, Value)>>,
    pub(super) scripts: Mutex<VecDeque<((String, u32), Value)>>,
    pub(super) failures: Mutex<Vec<(String, u32)>>,
    pub(super) failure_messages: Mutex<Vec<((String, u32), String)>>,
    pub(super) blocks: Mutex<Vec<BlockEntry>>,
    pub(super) tokens: AtomicU64,
}

impl FakeLink {
    pub(super) fn script(&self, service: &str, method: u32, reply: Value) {
        self.scripts
            .lock()
            .expect("scripts")
            .push_back(((service.to_owned(), method), reply));
    }

    pub(super) fn fail_with(&self, service: &str, method: u32, message: &str) {
        self.failure_messages
            .lock()
            .expect("failure messages")
            .push(((service.to_owned(), method), message.to_owned()));
    }

    pub(super) fn block(&self, service: &str, method: u32) -> Arc<Gate> {
        let gate = Arc::new(Gate::new());
        self.blocks
            .lock()
            .expect("blocks")
            .push(((service.to_owned(), method), Arc::clone(&gate)));
        gate
    }

    pub(super) fn calls(&self) -> Vec<(String, u32, Value)> {
        self.calls.lock().expect("calls").clone()
    }
}

pub(super) fn write_reply(value: &Value, out: *mut u8, cap: usize, out_len: *mut usize) -> i32 {
    let bytes = serde_json::to_vec(value).unwrap_or_default();
    // SAFETY: the host supplied the caller-owned out buffer per the
    // export-table contract.
    if unsafe { dougong_abi::write_out(&bytes, out, cap, out_len) } {
        dougong_abi::STATUS_OK
    } else {
        dougong_abi::STATUS_CAPACITY
    }
}

pub(super) fn default_reply(link: &FakeLink, service: &str, method: u32, payload: &Value) -> Value {
    use fr_wire::services::{agent, approval, session_query, user_questions};
    match (service, method) {
        (
            approval::SERVICE_NAME,
            approval::METHOD_REGISTER_ANSWERER | approval::METHOD_UNREGISTER_ANSWERER,
        )
        | (
            user_questions::SERVICE_NAME,
            user_questions::METHOD_REGISTER_ANSWERER | user_questions::METHOD_UNREGISTER_ANSWERER,
        ) => {
            if method == approval::METHOD_UNREGISTER_ANSWERER
                || method == user_questions::METHOD_UNREGISTER_ANSWERER
            {
                json!({ "removed": true })
            } else {
                json!({ "token": link.tokens.fetch_add(1, Ordering::Relaxed) + 1 })
            }
        }
        (agent::SERVICE_NAME, agent::METHOD_LIVE) => json!({ "live": false }),
        (agent::SERVICE_NAME, agent::METHOD_CREATE | agent::METHOD_RESUME) => {
            json!({ "sessionId": payload.get("sessionId").cloned().unwrap_or(Value::Null) })
        }
        (session_query::SERVICE_NAME, session_query::METHOD_OBSERVE) => {
            json!({ "header": null })
        }
        _ => json!({}),
    }
}

pub(super) unsafe extern "C" fn fake_require(
    host: *mut std::ffi::c_void,
    service: *const u8,
    service_len: usize,
    method: u32,
    in_data: *const u8,
    in_len: usize,
    out: *mut u8,
    cap: usize,
    out_len: *mut usize,
) -> i32 {
    // SAFETY: the host handle is the FakeLink pointer supplied in
    // `host_exports`, alive for the call.
    let link = unsafe { &*host.cast::<FakeLink>() };
    let service = if service.is_null() || service_len == 0 {
        String::new()
    } else {
        // SAFETY: the caller passes a service-name byte slice.
        String::from_utf8_lossy(unsafe { fr_host_link::read_host_slice(service, service_len) })
            .into_owned()
    };
    let payload: Value = if in_len == 0 || in_data.is_null() {
        Value::Null
    } else {
        // SAFETY: the caller passes a payload byte slice.
        serde_json::from_slice(unsafe { fr_host_link::read_host_slice(in_data, in_len) })
            .unwrap_or(Value::Null)
    };
    link.calls
        .lock()
        .expect("calls")
        .push((service.clone(), method, payload.clone()));
    let gate = link
        .blocks
        .lock()
        .expect("blocks")
        .iter()
        .find(|((name, selector), _)| name == &service && *selector == method)
        .map(|(_, gate)| Arc::clone(gate));
    if let Some(gate) = gate {
        gate.park();
    }
    let failing = link
        .failures
        .lock()
        .expect("failures")
        .contains(&(service.clone(), method));
    if failing {
        return dougong_abi::STATUS_FAILED;
    }
    let failure_message = link
        .failure_messages
        .lock()
        .expect("failure messages")
        .iter()
        .find(|((name, selector), _)| name == &service && *selector == method)
        .map(|(_, message)| message.clone());
    if let Some(message) = failure_message {
        let bytes = message.as_bytes();
        // SAFETY: the host supplied the caller-owned out buffer per the
        // export-table contract.
        return if unsafe { dougong_abi::write_out(bytes, out, cap, out_len) } {
            dougong_abi::STATUS_FAILED
        } else {
            dougong_abi::STATUS_CAPACITY
        };
    }
    let scripted = {
        let mut scripts = link.scripts.lock().expect("scripts");
        scripts
            .iter()
            .position(|((name, selector), _)| name == &service && *selector == method)
            .map(|index| scripts.remove(index).expect("scripted reply").1)
    };
    let reply = scripted.unwrap_or_else(|| default_reply(link, &service, method, &payload));
    write_reply(&reply, out, cap, out_len)
}

pub(super) unsafe extern "C" fn fake_emit(
    host: *mut std::ffi::c_void,
    event: *const u8,
    event_len: usize,
    payload: *const u8,
    payload_len: usize,
) -> i32 {
    // SAFETY: the host handle follows the export contract.
    let link = unsafe { &*host.cast::<FakeLink>() };
    // SAFETY: the event-name slice follows the export contract.
    let name = String::from_utf8_lossy(unsafe { fr_host_link::read_host_slice(event, event_len) })
        .into_owned();
    // SAFETY: the payload slice follows the export contract.
    let value: Value =
        serde_json::from_slice(unsafe { fr_host_link::read_host_slice(payload, payload_len) })
            .unwrap_or(Value::Null);
    link.emits.lock().expect("emits").push((name, value));
    dougong_abi::STATUS_OK
}

pub(super) unsafe extern "C" fn fake_grant(
    host: *mut std::ffi::c_void,
    target: *const u8,
    target_len: usize,
    granted: *const u8,
    granted_len: usize,
) -> i32 {
    // SAFETY: the host handle follows the export contract.
    let link = unsafe { &*host.cast::<FakeLink>() };
    // SAFETY: the target-name slice follows the export contract.
    let target =
        String::from_utf8_lossy(unsafe { fr_host_link::read_host_slice(target, target_len) })
            .into_owned();
    // SAFETY: the granted-name slice follows the export contract.
    let granted =
        String::from_utf8_lossy(unsafe { fr_host_link::read_host_slice(granted, granted_len) })
            .into_owned();
    link.grants.lock().expect("grants").push((target, granted));
    dougong_abi::STATUS_OK
}

pub(super) const unsafe extern "C" fn noop_dispatch(
    _host: *mut std::ffi::c_void,
    _event: *const u8,
    _event_len: usize,
    _mode: u32,
    _payload: *const u8,
    _payload_len: usize,
    _out: *mut u8,
    _cap: usize,
    _out_len: *mut usize,
) -> i32 {
    dougong_abi::STATUS_FAILED
}

pub(super) fn host_exports(link: &FakeLink) -> HostExports {
    HostExports {
        grant: fake_grant,
        dispatch: noop_dispatch,
        host_handle: std::ptr::from_ref(link).cast_mut().cast(),
        require: fake_require,
        emit: fake_emit,
        realm_spawn: fr_wire::vtable::realm_stubs::spawn,
        realm_retire: fr_wire::vtable::realm_stubs::retire,
        realm_require: fr_wire::vtable::realm_stubs::require,
        ..fr_wire::vtable::inert_host_exports()
    }
}

pub(super) fn key(code: KeyCode) -> KeyEvent {
    KeyEvent::new(code, KeyModifiers::NONE)
}

pub(super) fn ctrl(ch: char) -> KeyEvent {
    KeyEvent::new(KeyCode::Char(ch), KeyModifiers::CONTROL)
}

pub(super) fn unknown(seq: u64, type_name: &str, data: Value) -> SessionEvent {
    let Value::Object(data) = data else {
        panic!("unknown-event data must be an object");
    };
    SessionEvent {
        seq: SessionSeq::new(seq).expect("seq"),
        time: i64::try_from(seq).unwrap_or(0),
        data: SessionEventData::Unknown(UnknownEventData {
            type_name: type_name.to_owned(),
            data,
        }),
        ignorable: None,
        surface_op: None,
        source_event_seqs: None,
    }
}

/// One persisted log slice with the timeline surfaces this slice
/// exercises: a user prompt, an assistant text with one tool call, and
/// the paired tool result.
#[expect(
    dead_code,
    reason = "the adopted-timeline scenario exercises this slice through the tmux smoke chain; the unit arms use lighter fixtures"
)]
pub(super) fn persisted_log_slice() -> Vec<Value> {
    let mut events: Vec<Value> = Vec::new();
    let mut push = |data: Value| {
        let mut event = json!({
            "type": "user/message",
            "seq": events.len() as u64 + 1,
            "time": 0,
            "data": data,
        });
        event["surfaceOp"] = json!("append");
        events.push(event);
    };
    push(json!({
        "id": "m1",
        "role": "user",
        "content": [{"type": "text", "text": "hello"}],
        "source": {"kind": "user"},
    }));
    push(json!({
        "turn": 1,
        "step": 1,
        "message": {
            "id": "m2",
            "role": "assistant",
            "content": [
                {"type": "text", "text": "answer"},
                {"type": "tool-call", "id": "c1", "name": "bash", "arguments": "{}"},
            ],
            "source": {"kind": "model", "provider": "deepseek-official", "model": "deepseek-flash"},
        },
        "stream": [],
    }));
    let call = json!({
        "turn": 1,
        "step": 1,
        "callId": "c1",
        "name": "bash",
        "arguments": "{}",
    });
    events.push(json!({"type": "tool/call", "seq": 3, "time": 0, "data": call}));
    let result = json!({
        "turn": 1,
        "step": 1,
        "message": {
            "id": "m3",
            "role": "tool",
            "content": [{"type": "text", "text": "ok"}],
            "source": {"kind": "tool", "callId": "c1"},
            "toolCallId": "c1",
        },
    });
    events.push(json!({"type": "tool/result", "seq": 4, "time": 0, "data": result}));
    events
}

/// Removes the fixture root even when an assertion panics: a leaked
/// temp directory fails the workspace residue gate on every later run.
pub(super) struct TempRoot(pub(super) std::path::PathBuf);

impl Drop for TempRoot {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

pub(super) fn turn_end(seq: u64) -> SessionEvent {
    serde_json::from_value(json!({
        "seq": seq,
        "time": seq,
        "type": "turn/end",
        "data": {"turn": 1, "reason": {"kind": "completed"}}
    }))
    .expect("turn/end event")
}

pub(super) fn approval_ask() -> Ask {
    let (tx, _rx) = channel();
    Ask {
        kind: AskKind::Approval {
            agent: "s1".to_owned(),
            tool: "bash".to_owned(),
            kind: "command".to_owned(),
            call_id: Some("c1".to_owned()),
            subject: Some("echo hi".to_owned()),
            reason: None,
        },
        reply: tx,
    }
}

pub(super) fn question_ask() -> Ask {
    let (tx, _rx) = channel();
    Ask {
        kind: AskKind::Question {
            agent: Some("s1".to_owned()),
            call_id: Some("q1".to_owned()),
            questions: Vec::new(),
        },
        reply: tx,
    }
}

pub(super) fn changes_marker() -> Model {
    let mut model = Model::new("s1", "/work");
    model.apply_event(&unknown(7, "workspace/changes", json!({"turn": 2})));
    model
}

pub(super) fn unknown_event(
    seq: u64,
    type_name: &str,
    data: &Value,
) -> fr_wire::event::SessionEvent {
    fr_wire::event::SessionEvent {
        seq: fr_wire::ids::SessionSeq::new(seq).expect("seq"),
        time: i64::try_from(seq).unwrap_or(0),
        data: fr_wire::event::SessionEventData::Unknown(fr_wire::event::UnknownEventData {
            type_name: type_name.to_owned(),
            data: data.as_object().expect("object").clone(),
        }),
        ignorable: None,
        surface_op: None,
        source_event_seqs: None,
    }
}
