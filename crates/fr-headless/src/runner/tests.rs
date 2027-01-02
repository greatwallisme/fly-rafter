use super::{
    AgentStatus, BusEvent, DriveEnd, Faces, ModelSelection, Observer, RunnerBus, RunnerDeps,
    SETTLE_PROBE_BUDGET, Sinks, agent_settled, children_progressing, decode_failure, decode_frames,
    decode_session_event, decode_status, parse, read_total_or_shutdown, run, run_values,
    shutdown_or_error, splice_is_canceled, summarize,
};
use crate::json_stream::JsonSink;
use crate::startup::{StartupOutcome, StartupValues};
use fr_agent_loop::outbound::Outbound;
use fr_wire::event::{SessionEvent, SessionHeader, TurnEndReasonKind};
use fr_wire::services::{
    agent, agent_default_model, approval, permission_presets, sandbox_policy,
    session_persistence as persistence, session_query, subagents,
};
use std::collections::HashMap;
use std::sync::atomic::Ordering;
use std::sync::{Arc, Mutex};

/// The scripted host: `(service, method)` handlers plus the recorded
/// emits (the fake `HostExports` the runner's vtable calls land on).
type Script = Box<dyn Fn(&[u8]) -> Result<Vec<u8>, String> + Send>;
type ScriptTable = Mutex<HashMap<(String, u32), Script>>;

struct ScriptedHost {
    handlers: ScriptTable,
    emits: Mutex<Vec<(String, Vec<u8>)>>,
}

impl ScriptedHost {
    fn new() -> Self {
        Self {
            handlers: Mutex::new(HashMap::new()),
            emits: Mutex::new(Vec::new()),
        }
    }

    fn on(
        &self,
        service: &str,
        method: u32,
        handler: impl Fn(&[u8]) -> Result<Vec<u8>, String> + Send + 'static,
    ) {
        self.handlers
            .lock()
            .expect("handlers lock")
            .insert((service.to_owned(), method), Box::new(handler));
    }

    fn emitted(&self) -> Vec<(String, serde_json::Value)> {
        self.emits
            .lock()
            .expect("emits lock")
            .iter()
            .map(|(name, payload)| {
                let payload = serde_json::from_slice(payload).unwrap_or(serde_json::Value::Null);
                (name.clone(), payload)
            })
            .collect()
    }
}

#[expect(
    clippy::significant_drop_tightening,
    reason = "the scripted handler runs against the table's own lock; the table is static within one test case"
)]
unsafe extern "C" fn scripted_require(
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
    // SAFETY: the host handle is the `ScriptedHost` the test installed
    // in the vtable; the raw pointer stays valid for the whole case.
    let host = unsafe { &*(host.cast::<ScriptedHost>()) };
    // SAFETY: the vtable contract passes valid slices for their lengths.
    let service = unsafe { fr_host_link::read_host_slice(service, service_len) };
    let service = String::from_utf8_lossy(service).to_string();
    let payload: &[u8] = if in_len == 0 {
        &[]
    } else {
        // SAFETY: the vtable contract passes `in_len` readable bytes
        // at `in_data` (null/0 pairs with the empty slice).
        unsafe { fr_host_link::read_host_slice(in_data, in_len) }
    };
    let handlers = host.handlers.lock().expect("handlers lock");
    let Some(handler) = handlers
        .get(&(service.clone(), method))
        .map(|handler| handler.as_ref())
    else {
        let detail = format!("unscripted call {service}/{method}");
        // SAFETY: host buffer contract.
        let _ = unsafe { dougong_abi::write_out(detail.as_bytes(), out, cap, out_len) };
        return dougong_abi::STATUS_FAILED;
    };
    match handler(payload) {
        Ok(reply) => {
            // SAFETY: host buffer contract.
            if unsafe { dougong_abi::write_out(&reply, out, cap, out_len) } {
                dougong_abi::STATUS_OK
            } else {
                dougong_abi::STATUS_CAPACITY
            }
        }
        Err(text) => {
            let body = serde_json::json!({ "error": text }).to_string();
            // SAFETY: host buffer contract.
            let _ = unsafe { dougong_abi::write_out(body.as_bytes(), out, cap, out_len) };
            dougong_abi::STATUS_FAILED
        }
    }
}

unsafe extern "C" fn scripted_emit(
    host: *mut std::ffi::c_void,
    event: *const u8,
    event_len: usize,
    payload: *const u8,
    payload_len: usize,
) -> i32 {
    // SAFETY: the host handle is the `ScriptedHost` the test installed
    // in the vtable.
    let host = unsafe { &*(host.cast::<ScriptedHost>()) };
    // SAFETY: the vtable contract passes a valid event slice.
    let event = unsafe { fr_host_link::read_host_slice(event, event_len) }.to_vec();
    // SAFETY: the vtable contract passes a valid payload slice.
    let payload = unsafe { fr_host_link::read_host_slice(payload, payload_len) }.to_vec();
    host.emits
        .lock()
        .expect("emits lock")
        .push((String::from_utf8_lossy(&event).to_string(), payload));
    dougong_abi::STATUS_OK
}

unsafe extern "C" fn quiet_grant(
    _host: *mut std::ffi::c_void,
    _target: *const u8,
    _target_len: usize,
    _granted: *const u8,
    _granted_len: usize,
) -> i32 {
    dougong_abi::STATUS_OK
}

unsafe extern "C" fn noop_dispatch(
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

/// The runner faces over one scripted host plus its bus.
fn rig(host: &Arc<ScriptedHost>) -> (RunnerDeps, Arc<RunnerBus>) {
    let bus = Arc::new(RunnerBus::new());
    let outbound = Outbound::new(dougong_abi::HostExports {
        grant: quiet_grant,
        dispatch: noop_dispatch,
        // SAFETY: the raw pointer rides the vtable only; the test
        // holds the owning `Arc` for the whole case.
        host_handle: Arc::as_ptr(host).cast_mut().cast::<std::ffi::c_void>(),
        require: scripted_require,
        emit: scripted_emit,
        realm_spawn: fr_wire::vtable::realm_stubs::spawn,
        realm_retire: fr_wire::vtable::realm_stubs::retire,
        realm_require: fr_wire::vtable::realm_stubs::require,
        ..fr_wire::vtable::inert_host_exports()
    });
    (
        RunnerDeps {
            outbound,
            bus: Arc::clone(&bus),
        },
        bus,
    )
}

/// The cancel-splice fixture the pending-flag test absorbs.
fn fixture_event() -> SessionEvent {
    event(
        1,
        "agent/inbox/spliced",
        &serde_json::json!({
            "target": "next-turn",
            "start": 0,
            "removedCount": 1,
            "inserted": [],
            "outcome": "canceled"
        }),
    )
}

/// One durable event decoded from its full wire envelope.
fn event(seq: u64, kind: &str, data: &serde_json::Value) -> SessionEvent {
    serde_json::from_value(serde_json::json!({
        "type": kind,
        "seq": seq,
        "time": 0,
        "data": data,
    }))
    .expect("fixture event")
}

fn header_with_cwd(cwd: Option<&str>) -> SessionHeader {
    serde_json::from_value(serde_json::json!({
        "version": 4,
        "id": "session-fixture",
        "createdAt": 0,
        "cwd": cwd,
        "isSeeded": false,
        "delegationDepth": 0,
    }))
    .expect("fixture header")
}

/// The capture faces over shared buffers.
fn capture_faces() -> Faces<CaptureSink, CaptureSink> {
    Faces {
        out: CaptureSink::default(),
        err: CaptureSink::default(),
    }
}

/// A string-capturing sink whose clones share one buffer.
#[derive(Clone, Default, Debug)]
struct CaptureSink(Arc<Mutex<String>>);

impl JsonSink for CaptureSink {
    fn write(&mut self, chunk: &str) {
        self.0.lock().expect("capture lock").push_str(chunk);
    }
}

fn captured(sink: &CaptureSink) -> String {
    sink.0.lock().expect("capture lock").clone()
}

fn values_of(argv: &[String]) -> StartupValues {
    match crate::startup::parse(argv, true) {
        crate::startup::StartupOutcome::Values(values) => values,
        other => panic!("expected values, got {other:?}"),
    }
}

fn current_cwd() -> String {
    std::env::current_dir()
        .expect("test cwd")
        .to_string_lossy()
        .into_owned()
}

const SESSION: &str = "session-fixture";

/// The followup arm's body: the claim, the durable slice (with the
/// optional boundary failure and its cure), then the idle commit.
fn followup_arm(
    bus: &RunnerBus,
    events: &Mutex<Vec<SessionEvent>>,
    payload: &[u8],
    failure: Option<&(u64, String, String)>,
    terminal: bool,
    expected_task: &str,
) -> Result<Vec<u8>, String> {
    let request: serde_json::Value =
        serde_json::from_slice(payload).map_err(|error| format!("decode: {error}"))?;
    assert_eq!(
        request["message"]["content"][0]["text"].as_str(),
        Some(expected_task),
        "the followup carries the task text"
    );
    // The created identity is the runner's own fresh uuid (the dsh
    // no-id path), so the turn rides the payload's session id.
    let session_id = request["sessionId"]
        .as_str()
        .ok_or("no sessionId")?
        .to_owned();
    // The turn runs: the claim, the durable slice, then idle.
    bus.push(BusEvent::Status {
        session_id: session_id.clone(),
        status: fr_agent_loop::phase::AgentStatus::Running,
    });
    let mut slice = vec![
        event(0, "turn/start", &serde_json::json!({ "turn": 1 })),
        event(
            1,
            "user/message",
            &serde_json::json!({
                "turn": 1,
                "message": {
                    "role": "user",
                    "id": "u1",
                    "content": [{ "type": "text", "text": "run the tests" }],
                    "source": { "kind": "user" },
                },
            }),
        ),
        event(
            2,
            "assistant/message",
            &serde_json::json!({
                "turn": 1,
                "step": 1,
                "message": {
                    "role": "assistant",
                    "id": "a1",
                    "content": [{ "type": "text", "text": "all green" }],
                    "source": { "kind": "model", "provider": "p", "model": "m" },
                },
                "stream": [],
            }),
        ),
    ];
    // A contained boundary failure leaves the turn terminal-less (the
    // dsh tracker's uncured shape); a healthy run commits its
    // terminal, which also cures any earlier failure at or past it.
    if terminal {
        slice.push(event(
            3,
            "turn/end",
            &serde_json::json!({
                "turn": 1,
                "reason": { "kind": "completed" },
            }),
        ));
    }
    *events.lock().expect("events lock") = slice.clone();
    // The bus order mirrors the live turn: the slice up to the
    // failure boundary, the boundary error, then the terminal (the
    // cure), then the idle commit.
    let pre_terminal = if failure.is_some() && terminal {
        3
    } else {
        slice.len()
    };
    for item in &slice[..pre_terminal] {
        bus.push(BusEvent::SessionEvent {
            session_id: session_id.clone(),
            event: Box::new(item.clone()),
        });
    }
    if let Some((seq, code, message)) = failure {
        bus.push(
            decode_failure(
                &serde_json::to_vec(&serde_json::json!({
                    "sessionId": session_id,
                    "turn": 1,
                    "step": 1,
                    "error": { "message": message, "code": code },
                    "seq": seq,
                }))
                .expect("error payload"),
            )
            .expect("decode"),
        );
    }
    for item in &slice[pre_terminal..] {
        bus.push(BusEvent::SessionEvent {
            session_id: session_id.clone(),
            event: Box::new(item.clone()),
        });
    }
    bus.push(BusEvent::Status {
        session_id,
        status: fr_agent_loop::phase::AgentStatus::Idle,
    });
    Ok(serde_json::to_vec(&serde_json::json!({ "queued": true })).expect("reply"))
}

/// Installs the default-model read script (the `agent-default-model`
/// face the create/resume arms read before touching the agent).
fn script_default_model(host: &ScriptedHost) {
    host.on(
        agent_default_model::SERVICE_NAME,
        agent_default_model::METHOD_CURRENT_SELECTION,
        |_payload| {
            Ok(serde_json::to_vec(&serde_json::json!({
                "provider": "deepseek-official",
                "model": "deepseek-flash",
            }))
            .expect("reply"))
        },
    );
}

/// Installs the happy-path lifecycle script: CREATE echoes the id,
/// FOLLOWUP runs the turn (status flips + the four durable events),
/// FLUSH participates, READ serves the live log length.
fn script_happy_turn(
    host: &ScriptedHost,
    bus: &Arc<RunnerBus>,
    events: &Arc<Mutex<Vec<SessionEvent>>>,
    failure: Option<(u64, &str, &str)>,
    terminal: bool,
) {
    host.on(agent::SERVICE_NAME, agent::METHOD_CREATE, |payload| {
        let request: serde_json::Value =
            serde_json::from_slice(payload).map_err(|error| format!("decode: {error}"))?;
        let id = request
            .get("sessionId")
            .and_then(serde_json::Value::as_str)
            .ok_or("no sessionId")?
            .to_owned();
        Ok(serde_json::to_vec(&serde_json::json!({ "sessionId": id })).expect("reply"))
    });
    let followup_bus = Arc::clone(bus);
    let followup_events = Arc::clone(events);
    let failure = failure.map(|(seq, code, message)| (seq, code.to_owned(), message.to_owned()));
    host.on(
        agent::SERVICE_NAME,
        agent::METHOD_FOLLOWUP,
        move |payload| {
            followup_arm(
                &followup_bus,
                &followup_events,
                payload,
                failure.as_ref(),
                terminal,
                "run the tests",
            )
        },
    );
    host.on(
        persistence::SERVICE_NAME,
        persistence::METHOD_SESSION_FLUSH,
        |_| Ok(br#"{"participated": true}"#.to_vec()),
    );
    let read_events = Arc::clone(events);
    host.on(
        persistence::SERVICE_NAME,
        persistence::METHOD_SESSION_READ,
        move |_| {
            let (items, total) = {
                let events = read_events.lock().expect("events lock");
                let items: Vec<serde_json::Value> = events
                    .iter()
                    .map(|event| serde_json::to_value(event).expect("event encode"))
                    .collect();
                (items, events.len())
            };
            Ok(serde_json::to_vec(&serde_json::json!({
                "events": items,
                "total": total,
                "header": header_with_cwd(Some("cwd")),
                "inheritedEventCount": 0,
            }))
            .expect("read reply"))
        },
    );
}

fn empty_observation_script(host: &ScriptedHost, live: bool) {
    host.on(agent::SERVICE_NAME, agent::METHOD_LIVE, move |_| {
        Ok(serde_json::to_vec(&serde_json::json!({ "live": live })).expect("reply"))
    });
    host.on(
        session_query::SERVICE_NAME,
        session_query::METHOD_DESCRIBE,
        |_| Ok(br"{}".to_vec()),
    );
    host.on(
        persistence::SERVICE_NAME,
        persistence::METHOD_DESCRIBE,
        |_| Ok(br"{}".to_vec()),
    );
    host.on(
        session_query::SERVICE_NAME,
        session_query::METHOD_OBSERVE,
        |_| {
            Ok(serde_json::to_vec(&serde_json::json!({
                "source": "live",
                "header": header_with_cwd(Some(&current_cwd())),
                "inheritedEventCount": 0,
                "events": [],
            }))
            .expect("observe reply"))
        },
    );
}

#[test]
fn create_path_drives_to_completion_and_prints_the_answer() {
    let host = Arc::new(ScriptedHost::new());
    let (deps, bus) = rig(&host);
    let events = Arc::new(Mutex::new(Vec::new()));
    script_happy_turn(&host, &bus, &events, None, true);
    script_default_model(&host);
    let values = values_of(&["run the tests".to_owned()]);
    let selection = ModelSelection::read(&deps).expect("the default model reads");
    let mut io = capture_faces();
    let code = run_values(&deps, &values, &selection, || Ok(String::new()), &mut io)
        .expect("the run completes");
    assert_eq!(code, DriveEnd::Code(0), "completed exits zero");
    assert_eq!(captured(&io.out), "all green\n");
    assert_eq!(captured(&io.err), "");
}

#[test]
fn json_mode_projects_the_frames_and_the_final_answer() {
    let host = Arc::new(ScriptedHost::new());
    let (deps, bus) = rig(&host);
    let events = Arc::new(Mutex::new(Vec::new()));
    script_happy_turn(&host, &bus, &events, None, true);
    let values = values_of(&["--json".to_owned(), "run the tests".to_owned()]);
    assert!(values.json);
    let selection = ModelSelection::default();
    let mut io = capture_faces();
    let code = run_values(&deps, &values, &selection, || Ok(String::new()), &mut io)
        .expect("the run completes");
    assert_eq!(code, DriveEnd::Code(0));
    let stream = captured(&io.out);
    let lines: Vec<serde_json::Value> = stream
        .lines()
        .map(|line| serde_json::from_str(line).expect("json line"))
        .collect();
    assert_eq!(
        lines.first().expect("frames")["type"],
        "session",
        "the opening frame"
    );
    let opened = lines.first().expect("frames")["sessionId"]
        .as_str()
        .expect("session id");
    assert!(
        opened.starts_with("session-"),
        "the fresh identity: {opened}"
    );
    let texts: Vec<&str> = lines
        .iter()
        .filter(|frame| frame["type"] == "text")
        .map(|frame| frame["text"].as_str().expect("text"))
        .collect();
    assert_eq!(texts, ["all green"], "the committed text projects once");
    assert_eq!(lines.last().expect("frames")["type"], "final");
    assert_eq!(lines.last().expect("frames")["text"], "all green");
}

#[test]
fn reasoning_streams_to_stderr_in_default_mode() {
    let host = Arc::new(ScriptedHost::new());
    let (deps, bus) = rig(&host);
    let events = Arc::new(Mutex::new(Vec::new()));
    script_happy_turn(&host, &bus, &events, None, true);
    // One reasoning burst rides the bus ahead of the turn slice: the
    // followup handler pushes the frames, then runs the shared arm.
    let reasoning_bus = Arc::clone(&bus);
    let events_for_frames = Arc::clone(&events);
    host.on(
        agent::SERVICE_NAME,
        agent::METHOD_FOLLOWUP,
        move |payload| {
            // The frames name the session the followup targets: the
            // fresh-uuid path mints the id at run time, so the fixture
            // reads it back rather than assuming one.
            let session_id = serde_json::from_slice::<serde_json::Value>(payload)
                .ok()
                .and_then(|request| {
                    request
                        .get("sessionId")
                        .and_then(serde_json::Value::as_str)
                        .map(str::to_owned)
                })
                .expect("the followup names its session");
            let frames = decode_frames(
                &serde_json::to_vec(&serde_json::json!({ "sessionId": session_id, "frames": [
                { "type": "chunk", "attemptId": "att-1", "revision": 1, "index": 0, "time": 0,
                  "chunk": { "type": "reasoning-delta", "index": 0, "text": "thinking" } },
            ] }))
                .expect("frames payload"),
            )
            .expect("decode");
            reasoning_bus.push(frames);
            followup_arm(
                &reasoning_bus,
                &events_for_frames,
                payload,
                None,
                true,
                "run the tests",
            )
        },
    );
    let values = values_of(&["run the tests".to_owned()]);
    let mut io = capture_faces();
    let code = run_values(
        &deps,
        &values,
        &ModelSelection::default(),
        || Ok(String::new()),
        &mut io,
    )
    .expect("the run completes");
    assert_eq!(code, DriveEnd::Code(0));
    assert!(captured(&io.err).starts_with("fr: reasoning:\n"));
    assert!(captured(&io.err).contains("thinking"));
}

/// A batch naming another session never reaches this run's reasoning
/// feed: one process may host an in-process subagent child whose
/// deltas would otherwise print beside the observed session's.
#[test]
fn foreign_session_frames_never_reach_this_runs_reasoning_feed() {
    let host = Arc::new(ScriptedHost::new());
    let (deps, bus) = rig(&host);
    let events = Arc::new(Mutex::new(Vec::new()));
    script_happy_turn(&host, &bus, &events, None, true);
    let reasoning_bus = Arc::clone(&bus);
    let events_for_frames = Arc::clone(&events);
    host.on(
        agent::SERVICE_NAME,
        agent::METHOD_FOLLOWUP,
        move |payload| {
            let frames = decode_frames(
                &serde_json::to_vec(&serde_json::json!({ "sessionId": "child", "frames": [
                    { "type": "chunk", "attemptId": "child:1", "revision": 1, "index": 0, "time": 0,
                      "chunk": { "type": "reasoning-delta", "index": 0, "text": "child thinking" } },
                ] }))
                .expect("frames payload"),
            )
            .expect("decode");
            reasoning_bus.push(frames);
            followup_arm(
                &reasoning_bus,
                &events_for_frames,
                payload,
                None,
                true,
                "run the tests",
            )
        },
    );
    let values = values_of(&["run the tests".to_owned()]);
    let mut io = capture_faces();
    let code = run_values(
        &deps,
        &values,
        &ModelSelection::default(),
        || Ok(String::new()),
        &mut io,
    )
    .expect("the run completes");
    assert_eq!(code, DriveEnd::Code(0));
    assert!(
        !captured(&io.err).contains("child thinking"),
        "a foreign session's reasoning never prints: {}",
        captured(&io.err)
    );
}

#[test]
fn uncured_agent_error_fails_the_run() {
    let host = Arc::new(ScriptedHost::new());
    let (deps, bus) = rig(&host);
    let events = Arc::new(Mutex::new(Vec::new()));
    // The failure at seq 2 with no terminal at or past it.
    script_happy_turn(
        &host,
        &bus,
        &events,
        Some((2, "boom-code", "the model exploded")),
        false,
    );
    let mut io = capture_faces();
    // Through the run() face so the fail output and the exit request
    // pin together (the dsh `fail` twin).
    run(&["run the tests".to_owned()], &deps, true, &mut io, || {
        Ok(String::new())
    });
    assert_eq!(captured(&io.out), "", "no answer text prints");
    assert_eq!(captured(&io.err), "fr: the model exploded\n");
    let exits: Vec<u32> = host
        .emitted()
        .iter()
        .filter(|(name, _)| name == "headless/exit")
        .map(|(_, payload)| u32::try_from(payload["code"].as_u64().expect("code")).expect("code"))
        .collect();
    assert_eq!(exits, [1]);
}

#[test]
fn cured_agent_error_completes_the_run() {
    let host = Arc::new(ScriptedHost::new());
    let (deps, bus) = rig(&host);
    let events = Arc::new(Mutex::new(Vec::new()));
    // The terminal at seq 3 (>= the failure offset) cures the tracker.
    script_happy_turn(
        &host,
        &bus,
        &events,
        Some((2, "boom-code", "the model exploded")),
        true,
    );
    let values = values_of(&["run the tests".to_owned()]);
    let mut io = capture_faces();
    let code = run_values(
        &deps,
        &values,
        &ModelSelection::default(),
        || Ok(String::new()),
        &mut io,
    )
    .expect("the cured failure completes");
    assert_eq!(code, DriveEnd::Code(0));
    assert_eq!(captured(&io.out), "all green\n");
}

/// The durable log alone completes the run: the advisory pump pushes
/// only status flips, so a lost `session/event` lane must not park the
/// post-turn collection.
#[test]
fn pump_loss_does_not_block_completion() {
    let host = Arc::new(ScriptedHost::new());
    let (deps, bus) = rig(&host);
    let events = Arc::new(Mutex::new(Vec::new()));
    script_happy_turn(&host, &bus, &events, None, true);
    let followup_bus = Arc::clone(&bus);
    let followup_events = Arc::clone(&events);
    host.on(
        agent::SERVICE_NAME,
        agent::METHOD_FOLLOWUP,
        move |payload| {
            let request: serde_json::Value =
                serde_json::from_slice(payload).map_err(|error| format!("decode: {error}"))?;
            let session_id = request["sessionId"]
                .as_str()
                .ok_or("no sessionId")?
                .to_owned();
            followup_bus.push(BusEvent::Status {
                session_id: session_id.clone(),
                status: fr_agent_loop::phase::AgentStatus::Running,
            });
            let slice = vec![
                event(0, "turn/start", &serde_json::json!({ "turn": 1 })),
                event(
                    1,
                    "user/message",
                    &serde_json::json!({
                        "turn": 1,
                        "message": {
                            "role": "user",
                            "id": "u1",
                            "content": [{ "type": "text", "text": "run the tests" }],
                            "source": { "kind": "user" },
                        },
                    }),
                ),
                event(
                    2,
                    "assistant/message",
                    &serde_json::json!({
                        "turn": 1, "step": 1,
                        "message": {
                            "role": "assistant",
                            "id": "a1",
                            "content": [{ "type": "text", "text": "all green" }],
                            "source": { "kind": "model", "provider": "p", "model": "m" },
                        },
                        "stream": [],
                    }),
                ),
                event(
                    3,
                    "turn/end",
                    &serde_json::json!({
                        "turn": 1,
                        "reason": { "kind": "completed" },
                    }),
                ),
            ];
            *followup_events.lock().expect("events lock") = slice;
            followup_bus.push(BusEvent::Status {
                session_id,
                status: fr_agent_loop::phase::AgentStatus::Idle,
            });
            Ok(serde_json::to_vec(&serde_json::json!({ "queued": true })).expect("reply"))
        },
    );
    let values = values_of(&["run the tests".to_owned()]);
    let mut io = capture_faces();
    let code = run_values(
        &deps,
        &values,
        &ModelSelection::default(),
        || Ok(String::new()),
        &mut io,
    )
    .expect("the durable log completes the run without the pump");
    assert_eq!(code, DriveEnd::Code(0));
    assert_eq!(captured(&io.out), "all green\n");
}

/// A mid-slice pump gap closes from the durable log: the skipped event
/// still projects, in order and exactly once.
#[test]
fn json_projection_fills_mid_slice_gaps() {
    let host = Arc::new(ScriptedHost::new());
    let (deps, bus) = rig(&host);
    let events = Arc::new(Mutex::new(Vec::new()));
    script_happy_turn(&host, &bus, &events, None, true);
    let followup_bus = Arc::clone(&bus);
    let followup_events = Arc::clone(&events);
    host.on(
        agent::SERVICE_NAME,
        agent::METHOD_FOLLOWUP,
        move |payload| {
            let request: serde_json::Value =
                serde_json::from_slice(payload).map_err(|error| format!("decode: {error}"))?;
            let session_id = request["sessionId"]
                .as_str()
                .ok_or("no sessionId")?
                .to_owned();
            followup_bus.push(BusEvent::Status {
                session_id: session_id.clone(),
                status: fr_agent_loop::phase::AgentStatus::Running,
            });
            let slice = vec![
                event(0, "turn/start", &serde_json::json!({ "turn": 1 })),
                event(
                    1,
                    "user/message",
                    &serde_json::json!({
                        "turn": 1,
                        "message": {
                            "role": "user",
                            "id": "u1",
                            "content": [{ "type": "text", "text": "run the tests" }],
                            "source": { "kind": "user" },
                        },
                    }),
                ),
                event(
                    2,
                    "assistant/message",
                    &serde_json::json!({
                        "turn": 1, "step": 1,
                        "message": {
                            "role": "assistant",
                            "id": "a1",
                            "content": [{ "type": "text", "text": "all green" }],
                            "source": { "kind": "model", "provider": "p", "model": "m" },
                        },
                        "stream": [],
                    }),
                ),
                event(
                    3,
                    "turn/end",
                    &serde_json::json!({
                        "turn": 1,
                        "reason": { "kind": "completed" },
                    }),
                ),
            ];
            *followup_events.lock().expect("events lock") = slice.clone();
            // The pump delivers the opening and the assistant event only;
            // seq 1 and seq 3 never arrive live.
            followup_bus.push(BusEvent::SessionEvent {
                session_id: session_id.clone(),
                event: Box::new(slice[0].clone()),
            });
            followup_bus.push(BusEvent::SessionEvent {
                session_id: session_id.clone(),
                event: Box::new(slice[2].clone()),
            });
            followup_bus.push(BusEvent::Status {
                session_id,
                status: fr_agent_loop::phase::AgentStatus::Idle,
            });
            Ok(serde_json::to_vec(&serde_json::json!({ "queued": true })).expect("reply"))
        },
    );
    let values = values_of(&["--json".to_owned(), "run the tests".to_owned()]);
    let mut io = capture_faces();
    let code = run_values(
        &deps,
        &values,
        &ModelSelection::default(),
        || Ok(String::new()),
        &mut io,
    )
    .expect("the durable log fills the gap");
    assert_eq!(code, DriveEnd::Code(0));
    let lines: Vec<serde_json::Value> = captured(&io.out)
        .lines()
        .map(|line| serde_json::from_str(line).expect("json line"))
        .collect();
    let texts: Vec<&str> = lines
        .iter()
        .filter(|line| line["type"] == "text")
        .map(|line| line["text"].as_str().expect("text"))
        .collect();
    assert_eq!(texts, ["all green"], "the gap-filled text projects once");
    assert_eq!(lines.last().expect("final")["type"], "final");
}

/// The durable terminal cures a boundary failure even when the failure
/// event arrives after it on the bus.
#[test]
fn late_failure_is_cured_by_the_log_terminal() {
    let host = Arc::new(ScriptedHost::new());
    let (deps, bus) = rig(&host);
    let events = Arc::new(Mutex::new(Vec::new()));
    script_happy_turn(&host, &bus, &events, None, true);
    let followup_bus = Arc::clone(&bus);
    let followup_events = Arc::clone(&events);
    host.on(
        agent::SERVICE_NAME,
        agent::METHOD_FOLLOWUP,
        move |payload| {
            let request: serde_json::Value =
                serde_json::from_slice(payload).map_err(|error| format!("decode: {error}"))?;
            let session_id = request["sessionId"]
                .as_str()
                .ok_or("no sessionId")?
                .to_owned();
            followup_bus.push(BusEvent::Status {
                session_id: session_id.clone(),
                status: fr_agent_loop::phase::AgentStatus::Running,
            });
            let slice = vec![
                event(0, "turn/start", &serde_json::json!({ "turn": 1 })),
                event(
                    1,
                    "user/message",
                    &serde_json::json!({
                        "turn": 1,
                        "message": {
                            "role": "user",
                            "id": "u1",
                            "content": [{ "type": "text", "text": "run the tests" }],
                            "source": { "kind": "user" },
                        },
                    }),
                ),
                event(
                    2,
                    "assistant/message",
                    &serde_json::json!({
                        "turn": 1, "step": 1,
                        "message": {
                            "role": "assistant",
                            "id": "a1",
                            "content": [{ "type": "text", "text": "all green" }],
                            "source": { "kind": "model", "provider": "p", "model": "m" },
                        },
                        "stream": [],
                    }),
                ),
                event(
                    3,
                    "turn/end",
                    &serde_json::json!({
                        "turn": 1,
                        "reason": { "kind": "completed" },
                    }),
                ),
            ];
            *followup_events.lock().expect("events lock") = slice.clone();
            for item in &slice {
                followup_bus.push(BusEvent::SessionEvent {
                    session_id: session_id.clone(),
                    event: Box::new(item.clone()),
                });
            }
            let failure = decode_failure(
                &serde_json::to_vec(&serde_json::json!({
                    "sessionId": session_id,
                    "turn": 1,
                    "step": 1,
                    "error": { "message": "late failure", "code": "TRANSPORT" },
                    "seq": 2,
                }))
                .expect("failure payload"),
            )
            .expect("decode");
            followup_bus.push(failure);
            followup_bus.push(BusEvent::Status {
                session_id,
                status: fr_agent_loop::phase::AgentStatus::Idle,
            });
            Ok(serde_json::to_vec(&serde_json::json!({ "queued": true })).expect("reply"))
        },
    );
    let values = values_of(&["run the tests".to_owned()]);
    let mut io = capture_faces();
    let code = run_values(
        &deps,
        &values,
        &ModelSelection::default(),
        || Ok(String::new()),
        &mut io,
    )
    .expect("the log terminal cures the late failure");
    assert_eq!(code, DriveEnd::Code(0));
    assert_eq!(captured(&io.out), "all green\n");
}

/// A collection-step failure during teardown is the quiet return, not
/// an exit-1 failure.
#[test]
fn teardown_during_collection_returns_quietly() {
    let host = Arc::new(ScriptedHost::new());
    let (deps, bus) = rig(&host);
    let events = Arc::new(Mutex::new(Vec::new()));
    script_happy_turn(&host, &bus, &events, None, true);
    let flush_bus = Arc::clone(&bus);
    host.on(
        persistence::SERVICE_NAME,
        persistence::METHOD_SESSION_FLUSH,
        move |_| {
            flush_bus.close();
            Err("provider_gone".to_owned())
        },
    );
    let values = values_of(&["run the tests".to_owned()]);
    let mut io = capture_faces();
    let code = run_values(
        &deps,
        &values,
        &ModelSelection::default(),
        || Ok(String::new()),
        &mut io,
    )
    .expect("teardown is quiet");
    assert_eq!(code, DriveEnd::Shutdown);
    assert_eq!(captured(&io.out), "");
}

#[test]
fn resume_path_adopts_and_rechecks() {
    let host = Arc::new(ScriptedHost::new());
    let (deps, bus) = rig(&host);
    let events = Arc::new(Mutex::new(Vec::new()));
    empty_observation_script(&host, false);
    script_happy_turn(&host, &bus, &events, None, true);
    host.on(agent::SERVICE_NAME, agent::METHOD_RESUME, |payload| {
        let request: serde_json::Value =
            serde_json::from_slice(payload).map_err(|error| format!("decode: {error}"))?;
        let id = request["sessionId"]
            .as_str()
            .ok_or("no sessionId")?
            .to_owned();
        Ok(serde_json::to_vec(&serde_json::json!({ "sessionId": id })).expect("reply"))
    });
    let values = values_of(&[
        "--session-id".to_owned(),
        SESSION.to_owned(),
        "run the tests".to_owned(),
    ]);
    let mut io = capture_faces();
    let code = run_values(
        &deps,
        &values,
        &ModelSelection::default(),
        || Ok(String::new()),
        &mut io,
    )
    .expect("the adoption completes");
    assert_eq!(code, DriveEnd::Code(0));
}

#[test]
fn missing_session_maps_to_the_omission_refusal() {
    let host = Arc::new(ScriptedHost::new());
    let (deps, _bus) = rig(&host);
    empty_observation_script(&host, false);
    host.on(
        session_query::SERVICE_NAME,
        session_query::METHOD_OBSERVE,
        |_| Err("SESSION_QUERY_SESSION_NOT_FOUND: session \"ghost\" not found".to_owned()),
    );
    let values = values_of(&[
        "--session-id".to_owned(),
        "ghost".to_owned(),
        "run the tests".to_owned(),
    ]);
    let mut io = capture_faces();
    let error = run_values(
        &deps,
        &values,
        &ModelSelection::default(),
        || Ok(String::new()),
        &mut io,
    )
    .expect_err("a missing session refuses");
    assert_eq!(
        error,
        "session \"ghost\" does not exist; omit --session-id to start a new Session"
    );
}

#[test]
fn live_session_refuses_after_the_adoptability_rules() {
    let host = Arc::new(ScriptedHost::new());
    let (deps, _bus) = rig(&host);
    empty_observation_script(&host, true);
    let values = values_of(&[
        "--session-id".to_owned(),
        SESSION.to_owned(),
        "run the tests".to_owned(),
    ]);
    let mut io = capture_faces();
    let error = run_values(
        &deps,
        &values,
        &ModelSelection::default(),
        || Ok(String::new()),
        &mut io,
    )
    .expect_err("a live session refuses");
    assert_eq!(
        error,
        format!(
            "session \"{SESSION}\" is live in this process, so the one-shot runner cannot own an exclusive run interval"
        )
    );
}

#[test]
fn preset_mismatch_is_named_before_the_live_refusal() {
    let host = Arc::new(ScriptedHost::new());
    let (deps, _bus) = rig(&host);
    host.on(agent::SERVICE_NAME, agent::METHOD_LIVE, |_| {
        Ok(br#"{"live": true}"#.to_vec())
    });
    host.on(
        session_query::SERVICE_NAME,
        session_query::METHOD_DESCRIBE,
        |_| Ok(br"{}".to_vec()),
    );
    host.on(
        persistence::SERVICE_NAME,
        persistence::METHOD_DESCRIBE,
        |_| Ok(br"{}".to_vec()),
    );
    host.on(
        session_query::SERVICE_NAME,
        session_query::METHOD_OBSERVE,
        |_| {
            Ok(serde_json::to_vec(&serde_json::json!({
                "source": "live",
                "header": header_with_cwd(Some(&current_cwd())),
                "inheritedEventCount": 0,
                "events": [serde_json::json!({
                    "type": "agent-preset/selected",
                    "seq": 0,
                    "time": 0,
                    "data": { "agentPreset": "compact" },
                })],
            }))
            .expect("observe reply"))
        },
    );
    let values = values_of(&[
        "--session-id".to_owned(),
        SESSION.to_owned(),
        "run the tests".to_owned(),
    ]);
    let mut io = capture_faces();
    let error = run_values(
        &deps,
        &values,
        &ModelSelection::default(),
        || Ok(String::new()),
        &mut io,
    )
    .expect_err("a preset session refuses");
    assert!(
        error.contains("runs under agent preset \"compact\""),
        "{error}"
    );
}

#[test]
fn persistence_absence_fails_the_double_check() {
    let host = Arc::new(ScriptedHost::new());
    let (deps, _bus) = rig(&host);
    host.on(
        session_query::SERVICE_NAME,
        session_query::METHOD_DESCRIBE,
        |_| Ok(br"{}".to_vec()),
    );
    let values = values_of(&[
        "--session-id".to_owned(),
        SESSION.to_owned(),
        "run the tests".to_owned(),
    ]);
    let mut io = capture_faces();
    let error = run_values(
        &deps,
        &values,
        &ModelSelection::default(),
        || Ok(String::new()),
        &mut io,
    )
    .expect_err("the persistence check refuses");
    assert_eq!(
        error,
        "headless --session-id requires the sessionPersistence service; the Session would not survive this process"
    );
}

#[test]
fn blank_session_id_and_blank_task_fail_verbatim() {
    let host = Arc::new(ScriptedHost::new());
    let (deps, _bus) = rig(&host);
    // The runner-level checks guard the overlay path (the CLI parse
    // rejects blanks with its own usage face), so the rows arrive
    // constructed directly.
    let values = StartupValues {
        task: Some("run the tests".to_owned()),
        session_id: Some("   ".to_owned()),
        json: false,
        permission_mode: None,
        approval_policy: None,
        additional_writable_roots: None,
    };
    let mut io = capture_faces();
    let error = run_values(
        &deps,
        &values,
        &ModelSelection::default(),
        || Ok(String::new()),
        &mut io,
    )
    .expect_err("blank identity");
    assert_eq!(error, "headless-runner: sessionId must not be blank");

    let values = StartupValues {
        task: Some("   ".to_owned()),
        session_id: None,
        json: false,
        permission_mode: None,
        approval_policy: None,
        additional_writable_roots: None,
    };
    let mut io = capture_faces();
    let error = run_values(
        &deps,
        &values,
        &ModelSelection::default(),
        || Ok(String::new()),
        &mut io,
    )
    .expect_err("blank task");
    assert_eq!(
        error,
        "a task is required, for example: fr headless \"run the tests\""
    );
}

#[test]
fn run_face_reports_help_usage_and_failures() {
    let host = Arc::new(ScriptedHost::new());
    let (deps, _bus) = rig(&host);
    // Help.
    let mut io = capture_faces();
    run(&["--help".to_owned()], &deps, true, &mut io, || {
        Ok(String::new())
    });
    assert!(captured(&io.out).starts_with("Usage:"));
    assert_eq!(captured(&io.err), "");
    let exits: Vec<u32> = host
        .emitted()
        .iter()
        .filter(|(name, _)| name == "headless/exit")
        .map(|(_, payload)| u32::try_from(payload["code"].as_u64().expect("code")).expect("code"))
        .collect();
    assert_eq!(exits.last(), Some(&0));
    // Usage error.
    let mut io = capture_faces();
    run(&[], &deps, true, &mut io, || Ok(String::new()));
    assert!(captured(&io.err).starts_with("error: "));
    // The blank task at the CLI layer surfaces the usage face (the
    // runner-level wording guards the overlay path, the blank test).
    let mut io = capture_faces();
    run(&["   ".to_owned()], &deps, true, &mut io, || {
        Ok(String::new())
    });
    assert_eq!(
        captured(&io.err),
        "error: a task is required, for example: fr headless \"run the tests\"\n"
    );
}

#[test]
fn json_usage_error_also_emits_the_error_event() {
    let host = Arc::new(ScriptedHost::new());
    let (deps, _bus) = rig(&host);
    let mut io = capture_faces();
    run(&["--json".to_owned()], &deps, true, &mut io, || {
        Ok(String::new())
    });
    let stream = captured(&io.out);
    let line: serde_json::Value = serde_json::from_str(stream.trim()).expect("json line");
    assert_eq!(line["type"], "error");
    // dsh strips commander's prefix from the event message because the
    // runner's runtime errors carry none; the caller must not receive
    // two shapes of `message`.
    assert_eq!(
        line["message"],
        "a task is required, for example: fr headless \"run the tests\""
    );
    // The JSON contract keeps stderr to `fr:` diagnostics, so a usage
    // error writes nothing there (dsh pins `err === ''`).
    assert_eq!(captured(&io.err), "");
}

#[test]
fn summarize_takes_the_last_nonempty_text_and_the_final_reason() {
    let events = vec![
        event(0, "turn/start", &serde_json::json!({ "turn": 1 })),
        event(
            1,
            "assistant/message",
            &serde_json::json!({
                "turn": 1, "step": 1,
                "message": { "role": "assistant", "id": "a", "content": [], "source": { "kind": "model", "provider": "p", "model": "m" } }, "stream": [],
            }),
        ),
        event(
            2,
            "assistant/message",
            &serde_json::json!({
                "turn": 1, "step": 2,
                "message": { "role": "assistant", "id": "b", "content": [
                    { "type": "text", "text": "first " },
                    { "type": "text", "text": "answer" },
                ], "source": { "kind": "model", "provider": "p", "model": "m" } }, "stream": [],
            }),
        ),
        event(
            3,
            "turn/end",
            &serde_json::json!({ "turn": 1, "reason": { "kind": "completed" } }),
        ),
    ];
    let outcome = summarize(&events, 0, 4).expect("the slice is intact");
    assert_eq!(outcome.text, "first answer");
    assert!(matches!(
        outcome.reason,
        Some(fr_wire::event::TurnEndReason::Known(
            TurnEndReasonKind::Completed
        ))
    ));
    // A later turn's non-empty text wins.
    let events = vec![
        event(0, "turn/start", &serde_json::json!({ "turn": 1 })),
        event(
            1,
            "assistant/message",
            &serde_json::json!({
                "turn": 1, "step": 1,
                "message": { "role": "assistant", "id": "a", "content": [{ "type": "text", "text": "stale" }], "source": { "kind": "model", "provider": "p", "model": "m" } }, "stream": [],
            }),
        ),
        event(
            2,
            "turn/end",
            &serde_json::json!({ "turn": 1, "reason": { "kind": "completed" } }),
        ),
        event(3, "turn/start", &serde_json::json!({ "turn": 2 })),
        event(
            4,
            "assistant/message",
            &serde_json::json!({
                "turn": 2, "step": 1,
                "message": { "role": "assistant", "id": "c", "content": [{ "type": "text", "text": "fresh" }], "source": { "kind": "model", "provider": "p", "model": "m" } }, "stream": [],
            }),
        ),
        event(
            5,
            "turn/end",
            &serde_json::json!({ "turn": 2, "reason": { "kind": "completed" } }),
        ),
    ];
    let outcome = summarize(&events, 0, 6).expect("the slice is intact");
    assert_eq!(outcome.text, "fresh");
}

#[test]
fn stdin_task_flows_when_the_argument_is_the_bare_hyphen() {
    let host = Arc::new(ScriptedHost::new());
    let (deps, bus) = rig(&host);
    let events = Arc::new(Mutex::new(Vec::new()));
    script_happy_turn(&host, &bus, &events, None, true);
    // The bare `-` hands the task to stdin: the runner-level followup
    // carries the piped text (the arm asserts the exact task).
    let stdin_bus = Arc::clone(&bus);
    let stdin_events = Arc::clone(&events);
    host.on(
        agent::SERVICE_NAME,
        agent::METHOD_FOLLOWUP,
        move |payload| {
            followup_arm(
                &stdin_bus,
                &stdin_events,
                payload,
                None,
                true,
                "the piped task",
            )
        },
    );
    let values = values_of(&["-".to_owned()]);
    assert_eq!(values.task.as_deref(), Some("-"), "the bare hyphen");
    let mut io = capture_faces();
    let code = run_values(
        &deps,
        &values,
        &ModelSelection::default(),
        || Ok("the piped task".to_owned()),
        &mut io,
    )
    .expect("the piped run completes");
    assert_eq!(code, DriveEnd::Code(0));
}

#[test]
fn given_task_skips_the_stdin_read() {
    let host = Arc::new(ScriptedHost::new());
    let (deps, bus) = rig(&host);
    let events = Arc::new(Mutex::new(Vec::new()));
    script_happy_turn(&host, &bus, &events, None, true);
    let values = values_of(&["run the tests".to_owned()]);
    let mut io = capture_faces();
    // The reader face fails the run if it is ever touched: the run
    // completing proves the argument short-circuited stdin.
    let code = run_values(
        &deps,
        &values,
        &ModelSelection::default(),
        || Err("stdin must not be read".to_owned()),
        &mut io,
    )
    .expect("the argument run completes");
    assert_eq!(code, DriveEnd::Code(0));
}

#[test]
fn uncured_json_run_emits_the_error_event_without_final() {
    let host = Arc::new(ScriptedHost::new());
    let (deps, bus) = rig(&host);
    let events = Arc::new(Mutex::new(Vec::new()));
    script_happy_turn(
        &host,
        &bus,
        &events,
        Some((2, "boom-code", "the model exploded")),
        false,
    );
    let mut io = capture_faces();
    // Through the run() face: the fail face owns the error event line.
    run(
        &["--json".to_owned(), "run the tests".to_owned()],
        &deps,
        true,
        &mut io,
        || Ok(String::new()),
    );
    // The fail face: the error event line, never a final frame.
    let stream = captured(&io.out);
    let lines: Vec<serde_json::Value> = stream
        .lines()
        .map(|line| serde_json::from_str(line).expect("json line"))
        .collect();
    let kinds: Vec<&str> = lines
        .iter()
        .filter_map(|frame| frame["type"].as_str())
        .collect();
    assert!(kinds.contains(&"error"), "the error event prints: {stream}");
    assert!(!kinds.contains(&"final"), "no final frames: {stream}");
}

#[test]
fn bus_decoders_pin_the_four_payload_shapes() {
    let status = decode_status(br#"{"sessionId":"s","status":"running"}"#).expect("status");
    let BusEvent::Status { session_id, status } = status else {
        panic!("status shape");
    };
    assert_eq!(session_id, "s");
    assert_eq!(status, fr_agent_loop::phase::AgentStatus::Running);
    let failure = decode_failure(
        br#"{"sessionId":"s","turn":1,"step":0,"error":{"message":"m","code":"c"},"seq":5}"#,
    )
    .expect("failure");
    let BusEvent::Failure { seq, error, .. } = failure else {
        panic!("failure shape");
    };
    assert_eq!(seq, 5);
    assert_eq!(error.message, "m");
    let frames = decode_frames(
        br#"{"sessionId":"s","frames":[{"type":"start","attemptId":"att-1","revision":1,"turn":1,"step":1}]}"#,
    )
    .expect("frames");
    let BusEvent::Frames {
        session_id,
        frames: decoded,
    } = frames
    else {
        panic!("frames shape");
    };
    assert_eq!(session_id, "s", "the batch names its session");
    assert_eq!(decoded.len(), 1);
    let session_event = decode_session_event(
        br#"{"sessionId":"s","event":{"type":"turn/start","seq":0,"time":0,"data":{"turn":1}}}"#,
    )
    .expect("session event");
    let BusEvent::SessionEvent { session_id, event } = session_event else {
        panic!("session event shape");
    };
    assert_eq!(session_id, "s");
    assert_eq!(event.seq.get(), 0);
}

#[test]
fn fence_probes_hold_the_wait_on_transient_query_errors() {
    let host = Arc::new(ScriptedHost::new());
    host.on(agent::SERVICE_NAME, agent::METHOD_STATUS, |_| {
        Err("transient contention".to_owned())
    });
    host.on(agent::SERVICE_NAME, agent::METHOD_DESCRIBE, |_| {
        Ok(br#"{"service":"agent"}"#.to_vec())
    });
    host.on(
        subagents::SERVICE_NAME,
        subagents::METHOD_WAIT_FOR_CHILDREN,
        |_| Err("transient contention".to_owned()),
    );
    host.on(subagents::SERVICE_NAME, subagents::METHOD_DESCRIBE, |_| {
        Ok(br#"{"service":"subagents"}"#.to_vec())
    });
    let (deps, _bus) = rig(&host);
    // The describe face latches the positive capability on the first
    // error already, so even the first transient error holds the
    // wait instead of reading as settled.
    let mut agent_present = false;
    assert!(!agent_settled(&deps, "s", &mut agent_present));
    assert!(agent_present, "the describe answer latches the capability");
    assert!(!agent_settled(&deps, "s", &mut agent_present));

    let mut children_present = false;
    assert!(children_progressing(&deps, "s", &mut children_present));
    assert!(children_present);
    assert!(children_progressing(&deps, "s", &mut children_present));
}

#[test]
fn fence_probes_fail_soft_only_for_absent_services() {
    let host = Arc::new(ScriptedHost::new());
    // No handlers at all: every require errors, including describe,
    // so the composition reads as without the plugins.
    let (deps, _bus) = rig(&host);
    assert!(agent_settled(&deps, "s", &mut false));
    assert!(!children_progressing(&deps, "s", &mut false));
}

/// The settle gate is positive: only `idle` reads as settled. A
/// status word this build does not know, a malformed reply, and an
/// unexpected vocabulary all hold the wait — reading "not running" as
/// settled tore the agent down under a queued turn (dsh requires
/// `agent.status === 'idle'`).
#[test]
fn the_settle_gate_requires_the_idle_word() {
    let host = Arc::new(ScriptedHost::new());
    host.on(agent::SERVICE_NAME, agent::METHOD_STATUS, |_| {
        Ok(br#"{"status":"maintenance"}"#.to_vec())
    });
    let (deps, _bus) = rig(&host);
    assert!(
        !agent_settled(&deps, "s", &mut true),
        "an unknown status word must hold the wait, not read as settled"
    );
    assert!(
        !agent_settled(&deps, "s", &mut true),
        "the gate must not degrade to settled on a repeated probe"
    );

    let host = Arc::new(ScriptedHost::new());
    host.on(agent::SERVICE_NAME, agent::METHOD_STATUS, |_| {
        Ok(br"not json at all".to_vec())
    });
    let (deps, _bus) = rig(&host);
    assert!(
        !agent_settled(&deps, "s", &mut true),
        "a malformed status reply must hold the wait (fail-closed)"
    );

    let host = Arc::new(ScriptedHost::new());
    host.on(agent::SERVICE_NAME, agent::METHOD_STATUS, |_| {
        Ok(br#"{"status":"running"}"#.to_vec())
    });
    let (deps, _bus) = rig(&host);
    assert!(!agent_settled(&deps, "s", &mut true));

    // An idle phase with undrained/queued work still holds the fence:
    // the settlement-notice closing-message race lives in this window.
    let host = Arc::new(ScriptedHost::new());
    host.on(agent::SERVICE_NAME, agent::METHOD_STATUS, |_| {
        Ok(br#"{"status":"idle","scheduled":true}"#.to_vec())
    });
    let (deps, _bus) = rig(&host);
    assert!(
        !agent_settled(&deps, "s", &mut true),
        "scheduled work must hold the wait even when the phase is idle"
    );

    let host = Arc::new(ScriptedHost::new());
    host.on(agent::SERVICE_NAME, agent::METHOD_STATUS, |_| {
        Ok(br#"{"status":"idle"}"#.to_vec())
    });
    let (deps, _bus) = rig(&host);
    assert!(agent_settled(&deps, "s", &mut true));
}

#[test]
fn fence_probes_trust_successful_answers() {
    let host = Arc::new(ScriptedHost::new());
    host.on(agent::SERVICE_NAME, agent::METHOD_STATUS, |_| {
        Ok(br#"{"status":"idle"}"#.to_vec())
    });
    host.on(
        subagents::SERVICE_NAME,
        subagents::METHOD_WAIT_FOR_CHILDREN,
        |_| Ok(br#"{"progressing":false}"#.to_vec()),
    );
    let (deps, _bus) = rig(&host);
    let mut agent_present = false;
    assert!(agent_settled(&deps, "s", &mut agent_present));
    assert!(agent_present);
    let mut children_present = false;
    assert!(!children_progressing(&deps, "s", &mut children_present));
    assert!(children_present);
}

/// The settle loop's backoff park: `pop_wait_timeout` returns on the
/// deadline rather than parking forever, so a persistently false
/// settle gate re-probes at the backoff rate instead of pegging a
/// core (the pre-review shape spun on two cross-plugin reads per
/// iteration). A queued event still wins over the timeout.
#[test]
fn the_settle_park_times_out_and_prefers_a_queued_event() {
    let bus = RunnerBus::new();
    let start = std::time::Instant::now();
    assert!(
        bus.pop_wait_timeout(std::time::Duration::from_millis(20))
            .is_none(),
        "an empty bus must return None on the deadline"
    );
    assert!(
        start.elapsed() >= std::time::Duration::from_millis(15),
        "the park must actually wait (not spin): {:?}",
        start.elapsed()
    );

    let bus = RunnerBus::new();
    bus.push(BusEvent::Status {
        session_id: "s".to_owned(),
        status: AgentStatus::Idle,
    });
    let start = std::time::Instant::now();
    assert!(
        bus.pop_wait_timeout(std::time::Duration::from_secs(5))
            .is_some(),
        "a queued event must resolve the park immediately"
    );
    assert!(
        start.elapsed() < std::time::Duration::from_secs(1),
        "a queued event must not wait for the deadline"
    );

    // A closed bus ends the park with None regardless of the deadline.
    let bus = RunnerBus::new();
    bus.close();
    assert!(
        bus.pop_wait_timeout(std::time::Duration::from_secs(5))
            .is_none(),
        "a closed bus must end the park"
    );
}

/// A settlement-probe read that fails inside the exit window is the
/// quiet shutdown, not a failed run: the settle loop's two
/// `read_total` calls used to propagate with `?`, turning a
/// supervisor's stop request into `fr: <message>` plus exit 1 racing
/// the host's mapped code.
#[test]
fn a_settle_read_during_teardown_is_the_quiet_shutdown() {
    let host = Arc::new(ScriptedHost::new());
    // No persistence handler: the read itself fails.
    let (deps, bus) = rig(&host);
    assert!(
        read_total_or_shutdown(&deps, "s").is_err(),
        "with the bus live a failing read is a real failure"
    );
    // The same failure once the bus closed (the teardown window) is
    // the quiet shutdown.
    bus.close();
    assert_eq!(
        read_total_or_shutdown(&deps, "s"),
        Ok(None),
        "a read failing inside the exit window must not fail the run"
    );
}

/// The kernel's teardown window begins before the headless shell
/// closes its bus: during retire the consumed services fail their
/// requires with the `provider_gone` pair while `bus.is_closed()` is
/// still false. Both readings are the quiet shutdown, so a stop
/// request that lands there does not become `fr: <message>` + exit 1.
#[test]
fn a_provider_gone_read_is_the_quiet_shutdown_before_the_bus_closes() {
    let host = Arc::new(ScriptedHost::new());
    host.on(
        persistence::SERVICE_NAME,
        persistence::METHOD_SESSION_READ,
        |_| {
            Err(
                "outbound require failed with host status -4: {\"code\":\"provider_gone\",\"message\":\"dylib provider activation is tearing down\"}"
                    .to_owned(),
            )
        },
    );
    let (deps, _bus) = rig(&host);
    assert!(
        !deps.bus.is_closed(),
        "the fixture must exercise the window before the bus closes"
    );
    assert_eq!(
        read_total_or_shutdown(&deps, "s"),
        Ok(None),
        "a provider_gone read is the teardown window, not a failed run"
    );
}

/// The settle probe runs on a demonstrably live bus: a transient
/// non-teardown failure there is a hiccup, not a run failure. It used to
/// propagate on the first refusal, turning an already completed turn
/// into "run failed" and dropping the final frame.
#[test]
fn a_transient_settle_read_failure_is_retried_then_reported() {
    let attempts = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let seen = Arc::clone(&attempts);
    let host = Arc::new(ScriptedHost::new());
    host.on(
        persistence::SERVICE_NAME,
        persistence::METHOD_SESSION_READ,
        move |_| {
            // The first two reads fail transiently; the third answers.
            let attempt = seen.fetch_add(1, Ordering::SeqCst);
            if attempt < 2 {
                Err("session-persistence is busy".to_owned())
            } else {
                Ok(br#"{"events":[],"total":9}"#.to_vec())
            }
        },
    );
    let (deps, _bus) = rig(&host);
    assert!(!deps.bus.is_closed(), "the bus stays live in this window");
    assert_eq!(
        read_total_or_shutdown(&deps, "s"),
        Ok(Some(9)),
        "a transient failure is retried, not propagated"
    );
    assert!(
        attempts.load(Ordering::SeqCst) >= 3,
        "the probe actually retried: {}",
        attempts.load(Ordering::SeqCst)
    );
}

/// A persistent non-teardown failure still fails the run once the
/// retry budget runs out: the bound is a deadline, not a swallow.
#[test]
fn a_persistent_settle_read_failure_is_reported_after_the_budget() {
    let host = Arc::new(ScriptedHost::new());
    host.on(
        persistence::SERVICE_NAME,
        persistence::METHOD_SESSION_READ,
        |_| Err("session-persistence is busy".to_owned()),
    );
    let (deps, _bus) = rig(&host);
    let started = std::time::Instant::now();
    let error =
        read_total_or_shutdown(&deps, "s").expect_err("a persistent failure is a run failure");
    assert!(error.contains("busy"), "{error}");
    assert!(
        started.elapsed() >= SETTLE_PROBE_BUDGET,
        "the probe spends its budget before failing (elapsed {:?})",
        started.elapsed()
    );
}

/// The positive control: a live bus and a working read return the
/// length, so the gate above cannot pass by never reading at all.
#[test]
fn a_settle_read_with_a_live_bus_returns_the_length() {
    let host = Arc::new(ScriptedHost::new());
    host.on(
        persistence::SERVICE_NAME,
        persistence::METHOD_SESSION_READ,
        |_| Ok(br#"{"events":[],"total":7}"#.to_vec()),
    );
    let (deps, _bus) = rig(&host);
    assert_eq!(read_total_or_shutdown(&deps, "s"), Ok(Some(7)));
}
/// A canceled splice (outcome "canceled" — the cancel discard) clears
/// the pending flag instead of latching it: otherwise a cancel with a
/// non-empty inbox left `splice_pending` forever true and the idle gate
/// never settled (foundation.md item 8).
#[test]
fn canceled_splice_clears_the_pending_flag() {
    let mut observer = Observer::default();
    let session = "s-splice";
    let mut sinks = Sinks::<CaptureSink> {
        projection: None,
        reasoning: None,
    };
    let mut err = CaptureSink::default();
    // The mutation regression (test-coverage gate finding): pre-set
    // the flag, so the canceled splice must actively CLEAR it — a
    // regression that merely never sets would leave it true here.
    observer.splice_pending = true;
    // The cancel-splice event: removal with outcome canceled.
    observer.absorb(
        BusEvent::SessionEvent {
            session_id: session.to_owned(),
            event: Box::new(fixture_event()),
        },
        session,
        &mut sinks,
        &mut err,
    );
    // The canceled fixture classifies as canceled (probe-verified), so
    // the absorb must have CLEARED the pending flag; a plain splice
    // would have set it. Assert the flag directly — a wait-loop here
    // cannot distinguish the flag from the running latch, and the
    // mutation (always latch) shows up as flag=true.
    assert!(
        splice_is_canceled(&fixture_event()),
        "the canceled fixture must classify as canceled"
    );
    assert!(
        !observer.splice_pending,
        "a canceled splice must clear the pending flag (mutation regression: reverting the clear latches it true)"
    );
}

/// A plain next-turn splice (no cancel outcome) still latches the
/// pending flag: the gate must not settle before the announced turn
/// cycle commits.
#[test]
fn plain_splice_still_latches_the_pending_flag() {
    let mut observer = Observer::default();
    let session = "s-splice2";
    let mut sinks = Sinks::<CaptureSink> {
        projection: None,
        reasoning: None,
    };
    let mut err = CaptureSink::default();
    observer.absorb(
        BusEvent::SessionEvent {
            session_id: session.to_owned(),
            event: Box::new(event(
                1,
                "agent/inbox/spliced",
                &serde_json::json!({
                    "target": "next-turn",
                    "start": 0,
                    "inserted": [{"role": "user"}]
                }),
            )),
        },
        session,
        &mut sinks,
        &mut err,
    );
    // Feed an idle flip: the splice must hold the gate (the wait would
    // block on the empty bus and return false via close — use close to
    // prove the gate was NOT satisfied by idle alone).
    let (deps, bus) = rig(&Arc::new(ScriptedHost::new()));
    bus.push(BusEvent::Status {
        session_id: session.to_owned(),
        status: AgentStatus::Idle,
    });
    bus.close();
    let settled = observer.wait_turn_cycle(&deps, session, false, &mut sinks, &mut err);
    // The bus closed after delivering the idle flip; the loop kept
    // waiting because splice_pending held the gate — the last pop
    // returned None (closed). A `true` here would mean the splice did
    // not latch.
    assert!(
        !settled || observer.splice_pending,
        "a plain splice must hold the idle gate until its turn cycle"
    );
}

/// A swallowed teardown failure must still reach stderr (foundation.md
/// item 10) — but only genuine failures: a benign teardown failure
/// (provider gone, the routine interrupt shape) stays silent so every
/// interrupted run does not log a data-loss-shaped line (gate finding
/// error-reporting-noise).
#[test]
fn swallowed_teardown_failure_leaves_a_stderr_line() {
    let (deps, bus) = rig(&Arc::new(ScriptedHost::new()));
    bus.close();
    let mut err = CaptureSink::default();
    let collected = shutdown_or_error(
        &deps,
        &mut err,
        "session \"s-1\" is not in the store".to_owned(),
    );
    assert!(
        collected.expect("quiet return").is_none(),
        "teardown quiet path"
    );
    let text = err.0.lock().expect("capture lock").clone();
    assert!(
        text.contains("fr: swallowed during teardown: session \"s-1\" is not in the store"),
        "the swallowed message must reach stderr, got: {text:?}"
    );
}

/// The benign teardown failures (provider gone / activation tearing
/// down) stay silent on the quiet path.
#[test]
fn benign_teardown_failures_stay_silent() {
    let (deps, bus) = rig(&Arc::new(ScriptedHost::new()));
    bus.close();
    let mut err = CaptureSink::default();
    let collected = shutdown_or_error(
        &deps,
        &mut err,
        "require failed: provider_gone — activation is tearing down".to_owned(),
    );
    assert!(
        collected.expect("quiet return").is_none(),
        "teardown quiet path"
    );
    assert!(
        err.0.lock().expect("capture lock").is_empty(),
        "the benign interrupt must not log a data-loss-shaped line"
    );
}

/// A live-bus failure is a real failure (the quiet path must not
/// swallow when the composition is not tearing down).
#[test]
fn live_bus_failure_still_fails_the_run() {
    let (deps, _bus) = rig(&Arc::new(ScriptedHost::new()));
    let mut err = CaptureSink::default();
    let error = shutdown_or_error(&deps, &mut err, "disk full".to_owned())
        .expect_err("a live-bus failure is a real failure");
    assert_eq!(error, "disk full");
    // No stderr line on the propagated path (the caller owns the
    // `fr:` line).
    assert!(err.0.lock().expect("capture lock").is_empty());
}

/// `--session-id=` (empty attached value) reaches the domain check
/// instead of the unknown-option pile (foundation.md item 12).
#[test]
fn session_id_empty_attached_value_reports_the_domain_error() {
    let outcome = parse(&["--session-id=".to_owned(), "go".to_owned()], false);
    match outcome {
        StartupOutcome::Usage(usage) => {
            assert!(
                usage
                    .message
                    .contains("--session-id requires a non-empty session id"),
                "the domain error expected, got: {:?}",
                usage.message
            );
        }
        other => panic!("expected usage with the domain error, got {other:?}"),
    }
}

/// One recorded cross-plugin call: service, method selector, and the
/// decoded request payload.
type CallLog = Arc<Mutex<Vec<(String, u32, serde_json::Value)>>>;

/// Scripts one service method to record its call and answer a fixed reply.
fn record_handler(
    host: &ScriptedHost,
    service: &'static str,
    method: u32,
    log: &CallLog,
    reply: serde_json::Value,
) {
    let log = Arc::clone(log);
    host.on(service, method, move |payload| {
        let value: serde_json::Value =
            serde_json::from_slice(payload).map_err(|error| format!("decode: {error}"))?;
        log.lock()
            .expect("call log")
            .push((service.to_owned(), method, value));
        Ok(serde_json::to_vec(&reply).expect("reply"))
    });
}

/// The position of one recorded call in the log.
fn call_position(calls: &[(String, u32, serde_json::Value)], service: &str, method: u32) -> usize {
    calls
        .iter()
        .position(|(candidate, selector, _)| candidate == service && *selector == method)
        .unwrap_or_else(|| panic!("{service}/{method} was not called: {calls:?}"))
}

/// Scripts the create handler to record its payload and echo the session id.
fn record_create(host: &ScriptedHost, log: &CallLog) {
    let log = Arc::clone(log);
    host.on(agent::SERVICE_NAME, agent::METHOD_CREATE, move |payload| {
        let request: serde_json::Value =
            serde_json::from_slice(payload).map_err(|error| format!("decode: {error}"))?;
        let id = request
            .get("sessionId")
            .and_then(serde_json::Value::as_str)
            .ok_or("no sessionId")?
            .to_owned();
        log.lock()
            .expect("call log")
            .push(("agent".to_owned(), agent::METHOD_CREATE, request));
        Ok(serde_json::to_vec(&serde_json::json!({ "sessionId": id })).expect("reply"))
    });
}

/// Scripts the permission/approval/sandbox-policy call recorders.
/// The host refusal text of one optional service with no committed provider.
fn inactive_error(service: &str) -> String {
    format!(
        "require {service} failed with host status -4: {{\"class\":\"logic\",\"code\":\"inactive_dependency\",\"message\":\"cannot get required service \\\"{service}\\\" in inactive context\"}}"
    )
}

fn record_permission_calls(host: &ScriptedHost, log: &CallLog) {
    host.on(approval::SERVICE_NAME, approval::METHOD_DESCRIBE, |_| {
        Ok(b"{}".to_vec())
    });
    record_handler(
        host,
        permission_presets::SERVICE_NAME,
        permission_presets::METHOD_RESOLVE,
        log,
        serde_json::json!({ "sandbox": "read-only", "approval": "ask" }),
    );
    record_handler(
        host,
        permission_presets::SERVICE_NAME,
        permission_presets::METHOD_SET,
        log,
        serde_json::json!({}),
    );
    record_handler(
        host,
        approval::SERVICE_NAME,
        approval::METHOD_OVERRIDE_OF,
        log,
        serde_json::json!({}),
    );
    record_handler(
        host,
        sandbox_policy::SERVICE_NAME,
        sandbox_policy::METHOD_RESOLVE,
        log,
        serde_json::json!({
            "mode": "read-only",
            "workspace_root": "/work",
            "additional_writable_roots": ["/tmp/extra"],
        }),
    );
    record_handler(
        host,
        persistence::SERVICE_NAME,
        persistence::METHOD_SESSION_APPEND,
        log,
        serde_json::json!({}),
    );
}

/// The args record the headless permission/approval/add-dir flags as
/// durable state before the run interval starts: the permission and
/// sandbox-policy resolve checks run before create, then the policy writes
/// after the first idle; `--add-dir` is config-level (never registered on
/// the session).
#[test]
fn headless_permission_flags_apply_before_the_run_interval() {
    let host = Arc::new(ScriptedHost::new());
    let (deps, bus) = rig(&host);
    let events = Arc::new(Mutex::new(Vec::new()));
    script_happy_turn(&host, &bus, &events, None, true);
    script_default_model(&host);
    let log: CallLog = Arc::new(Mutex::new(Vec::new()));
    record_create(&host, &log);
    record_permission_calls(&host, &log);
    let values = values_of(&[
        "--permission-mode".to_owned(),
        "read-only".to_owned(),
        "--approval-policy".to_owned(),
        "never".to_owned(),
        "--add-dir".to_owned(),
        "/tmp/extra".to_owned(),
        "run the tests".to_owned(),
    ]);
    let mut io = capture_faces();
    let end = run_values(
        &deps,
        &values,
        &ModelSelection::default(),
        || Ok(String::new()),
        &mut io,
    )
    .expect("the run completes");
    assert_eq!(end, DriveEnd::Code(0));
    let calls = log.lock().expect("call log").clone();
    let resolve = call_position(
        &calls,
        permission_presets::SERVICE_NAME,
        permission_presets::METHOD_RESOLVE,
    );
    let create = call_position(&calls, agent::SERVICE_NAME, agent::METHOD_CREATE);
    let sandbox_resolve = call_position(
        &calls,
        sandbox_policy::SERVICE_NAME,
        sandbox_policy::METHOD_RESOLVE,
    );
    let set = call_position(
        &calls,
        permission_presets::SERVICE_NAME,
        permission_presets::METHOD_SET,
    );
    let override_of = call_position(&calls, approval::SERVICE_NAME, approval::METHOD_OVERRIDE_OF);
    let append = call_position(
        &calls,
        persistence::SERVICE_NAME,
        persistence::METHOD_SESSION_APPEND,
    );
    assert!(resolve < create, "resolve precedes create");
    assert!(
        sandbox_resolve < create,
        "the add-dir config check precedes create"
    );
    assert!(create < set && create < override_of);
    assert!(set < override_of && override_of < append);
    assert!(
        !calls.iter().any(
            |(service, method, _)| service == sandbox_policy::SERVICE_NAME
                && *method == sandbox_policy::METHOD_REGISTER_WRITABLE_ROOT
        ),
        "add-dir is config-level, not a session runtime registration: {calls:?}"
    );
    let session = calls[create].2["sessionId"]
        .as_str()
        .expect("create sessionId")
        .to_owned();
    assert_eq!(calls[resolve].2, serde_json::json!({ "name": "read-only" }));
    assert_eq!(
        calls[sandbox_resolve].2,
        serde_json::json!({}),
        "the config-level root check resolves without a session"
    );
    assert_eq!(
        calls[set].2,
        serde_json::json!({ "session": session, "name": "read-only" })
    );
    assert_eq!(
        calls[override_of].2,
        serde_json::json!({ "session_id": session })
    );
    assert_eq!(
        calls[append].2,
        serde_json::json!({
            "id": session,
            "type": "approval/policy",
            "data": { "policy": "never" },
        })
    );
}

/// `--approval-policy` matching the session's recorded override appends
/// nothing (the dsh `overrideOf(session) !== approvalPolicy` guard).
#[test]
fn headless_approval_policy_skips_an_unchanged_override() {
    let host = Arc::new(ScriptedHost::new());
    let (deps, bus) = rig(&host);
    let events = Arc::new(Mutex::new(Vec::new()));
    script_happy_turn(&host, &bus, &events, None, true);
    script_default_model(&host);
    let log: CallLog = Arc::new(Mutex::new(Vec::new()));
    host.on(approval::SERVICE_NAME, approval::METHOD_DESCRIBE, |_| {
        Ok(b"{}".to_vec())
    });
    record_handler(
        &host,
        approval::SERVICE_NAME,
        approval::METHOD_OVERRIDE_OF,
        &log,
        serde_json::json!({ "policy": "never" }),
    );
    let values = values_of(&[
        "--approval-policy".to_owned(),
        "never".to_owned(),
        "run the tests".to_owned(),
    ]);
    let mut io = capture_faces();
    let end = run_values(
        &deps,
        &values,
        &ModelSelection::default(),
        || Ok(String::new()),
        &mut io,
    )
    .expect("the run completes");
    assert_eq!(end, DriveEnd::Code(0));
    let calls = log.lock().expect("call log").clone();
    assert_eq!(calls.len(), 1, "only the override read happened: {calls:?}");
    assert_eq!(calls[0].1, approval::METHOD_OVERRIDE_OF);
}

/// An unknown `--permission-mode` preset fails in preflight, before the
/// Agent is created or the task is read.
#[test]
fn headless_unknown_permission_preset_fails_before_agent_creation() {
    let host = Arc::new(ScriptedHost::new());
    host.on(
        permission_presets::SERVICE_NAME,
        permission_presets::METHOD_RESOLVE,
        |_| Err("permission: unknown preset \"nope\" (known: read-only)".to_owned()),
    );
    let (deps, _bus) = rig(&host);
    let values = values_of(&[
        "--permission-mode".to_owned(),
        "nope".to_owned(),
        "run the tests".to_owned(),
    ]);
    let mut io = capture_faces();
    let error = run_values(
        &deps,
        &values,
        &ModelSelection::default(),
        || panic!("stdin must not be read after a failed preflight"),
        &mut io,
    )
    .expect_err("the unknown preset fails the run");
    assert!(error.contains("unknown preset \"nope\""), "{error}");
}

/// The optional flag providers surface the dsh runtime errors when absent
/// (descriptor `optional`, ABI v11) before stdin or an Agent is touched.
#[test]
fn headless_missing_optional_flag_providers_report_the_dsh_errors() {
    let cases = [
        (
            permission_presets::SERVICE_NAME,
            permission_presets::METHOD_RESOLVE,
            vec!["--permission-mode".to_owned(), "read-only".to_owned()],
            "headless --permission-mode requires the permissionPresets service",
        ),
        (
            approval::SERVICE_NAME,
            approval::METHOD_DESCRIBE,
            vec!["--approval-policy".to_owned(), "never".to_owned()],
            "headless --approval-policy requires the approval service",
        ),
        (
            sandbox_policy::SERVICE_NAME,
            sandbox_policy::METHOD_RESOLVE,
            vec!["--add-dir".to_owned(), "/tmp/extra".to_owned()],
            "headless --add-dir requires the sandbox-policy row to include headlessStartup.additionalWritableRoots; check the profile overlays",
        ),
    ];
    for (service, method, mut flags, expected) in cases {
        let host = Arc::new(ScriptedHost::new());
        let missing = service.to_owned();
        host.on(service, method, move |_| Err(inactive_error(&missing)));
        let (deps, _bus) = rig(&host);
        flags.push("run the tests".to_owned());
        let values = values_of(&flags);
        let mut io = capture_faces();
        let error = run_values(
            &deps,
            &values,
            &ModelSelection::default(),
            || panic!("stdin must not be read after a failed preflight"),
            &mut io,
        )
        .expect_err("the absent optional provider fails the run");
        assert_eq!(error, expected, "service {service}");
    }
}

/// If a provider withdraws between preflight and apply, the policy write
/// reports the same dsh missing-service error instead of a raw refusal.
#[test]
fn headless_optional_service_withdrawal_after_preflight_reports_the_missing_service() {
    // permission-presets present at resolve, gone at set.
    let host = Arc::new(ScriptedHost::new());
    let (deps, bus) = rig(&host);
    let events = Arc::new(Mutex::new(Vec::new()));
    script_happy_turn(&host, &bus, &events, None, true);
    script_default_model(&host);
    host.on(
        permission_presets::SERVICE_NAME,
        permission_presets::METHOD_RESOLVE,
        |_| Ok(br#"{"sandbox":"read-only","approval":"ask"}"#.to_vec()),
    );
    host.on(
        permission_presets::SERVICE_NAME,
        permission_presets::METHOD_SET,
        |_| Err(inactive_error(permission_presets::SERVICE_NAME)),
    );
    let values = values_of(&[
        "--permission-mode".to_owned(),
        "read-only".to_owned(),
        "run the tests".to_owned(),
    ]);
    let mut io = capture_faces();
    let error = run_values(
        &deps,
        &values,
        &ModelSelection::default(),
        || Ok(String::new()),
        &mut io,
    )
    .expect_err("withdrawn permission-presets fails the write");
    assert_eq!(
        error,
        "headless --permission-mode requires the permissionPresets service"
    );

    // approval present at describe, gone at override-of.
    let host = Arc::new(ScriptedHost::new());
    let (deps, bus) = rig(&host);
    let events = Arc::new(Mutex::new(Vec::new()));
    script_happy_turn(&host, &bus, &events, None, true);
    script_default_model(&host);
    host.on(approval::SERVICE_NAME, approval::METHOD_DESCRIBE, |_| {
        Ok(b"{}".to_vec())
    });
    host.on(approval::SERVICE_NAME, approval::METHOD_OVERRIDE_OF, |_| {
        Err(inactive_error(approval::SERVICE_NAME))
    });
    let values = values_of(&[
        "--approval-policy".to_owned(),
        "never".to_owned(),
        "run the tests".to_owned(),
    ]);
    let mut io = capture_faces();
    let error = run_values(
        &deps,
        &values,
        &ModelSelection::default(),
        || Ok(String::new()),
        &mut io,
    )
    .expect_err("withdrawn approval fails the override read");
    assert_eq!(
        error,
        "headless --approval-policy requires the approval service"
    );
}

/// A malformed sandbox-policy resolve reply fails loud with the decode
/// diagnostic instead of collapsing to the generic missing-root overlay text.
#[test]
fn headless_add_dir_rejects_a_malformed_policy_reply() {
    let host = Arc::new(ScriptedHost::new());
    let (deps, bus) = rig(&host);
    let events = Arc::new(Mutex::new(Vec::new()));
    script_happy_turn(&host, &bus, &events, None, true);
    script_default_model(&host);
    host.on(
        sandbox_policy::SERVICE_NAME,
        sandbox_policy::METHOD_RESOLVE,
        |_| {
            Ok(serde_json::to_vec(&serde_json::json!({
                "mode": "workspace-write",
                "workspace_root": "/work",
                "additional_writable_roots": "/tmp/extra",
            }))
            .expect("reply"))
        },
    );
    let values = values_of(&[
        "--add-dir".to_owned(),
        "/tmp/extra".to_owned(),
        "run the tests".to_owned(),
    ]);
    let mut io = capture_faces();
    let error = run_values(
        &deps,
        &values,
        &ModelSelection::default(),
        || panic!("stdin must not be read after a failed preflight"),
        &mut io,
    )
    .expect_err("the malformed reply fails the run");
    assert!(
        error.contains("additional_writable_roots must be an array of strings"),
        "{error}"
    );
}

/// A requested `--add-dir` directory missing from the sandbox-policy row's
/// configured additional writable roots fails the run with the dsh overlay
/// text before stdin is read, an Agent is created, or a followup is sent.
#[test]
fn headless_add_dir_missing_from_sandbox_config_fails_the_run() {
    let host = Arc::new(ScriptedHost::new());
    let (deps, bus) = rig(&host);
    let events = Arc::new(Mutex::new(Vec::new()));
    script_happy_turn(&host, &bus, &events, None, true);
    script_default_model(&host);
    let log: CallLog = Arc::new(Mutex::new(Vec::new()));
    record_handler(
        &host,
        sandbox_policy::SERVICE_NAME,
        sandbox_policy::METHOD_RESOLVE,
        &log,
        serde_json::json!({
            "mode": "workspace-write",
            "workspace_root": "/work",
            "additional_writable_roots": [],
        }),
    );
    let values = values_of(&[
        "--add-dir".to_owned(),
        "/tmp/extra".to_owned(),
        "run the tests".to_owned(),
    ]);
    let mut io = capture_faces();
    let error = run_values(
        &deps,
        &values,
        &ModelSelection::default(),
        || panic!("stdin must not be read after a failed preflight"),
        &mut io,
    )
    .expect_err("the missing configured root fails the run");
    assert_eq!(
        error,
        "headless --add-dir requires the sandbox-policy row to include headlessStartup.additionalWritableRoots; check the profile overlays"
    );
    let calls = log.lock().expect("call log").clone();
    assert_eq!(
        calls.len(),
        1,
        "only the sandbox policy resolve ran: {calls:?}"
    );
    assert_eq!(calls[0].1, sandbox_policy::METHOD_RESOLVE);
}
