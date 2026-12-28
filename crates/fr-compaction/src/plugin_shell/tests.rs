use super::{
    EV_DISPOSED, EV_PRE_STEP, EV_REQUEST_ERROR, EV_SESSION_EVENT, EV_STATUS, MODE_WATERFALL,
    ShellState, WindowGuard, maintenance_begin,
};
use crate::config::resolve_config;
use dougong_abi::{HostExports, STATUS_CAPACITY, STATUS_DEFERRED, STATUS_FAILED, STATUS_OK};
use fr_session::EventVocabulary;
use fr_session_store::service::{SessionService, dispatch as session_dispatch};
use std::collections::HashMap;
use std::ffi::c_void;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

const RETRY_CHAIN_VALUE: &[u8] = br#"{"kind":"retry"}"#;

fn checkpoint_batch(text: &str) -> serde_json::Value {
    serde_json::json!({
        "generationId": "g1",
        "chunks": [
            { "type": "text-delta", "index": 0, "text": text },
            { "type": "finish", "reason": { "kind": "stop" } },
        ],
        "done": true,
    })
}

/// One full-fidelity host: `'session-persistence'` routes to a real
/// [`SessionService`] over a temp root; `'token-meter'` answers the
/// scripted measurement; `'llm'` answers the scripted model info and
/// generation batches; `'agent'` answers the scripted route facts and
/// serves the real maintenance-window state machine.
struct TestHost {
    sessions: Mutex<SessionService>,
    llm_batches: Mutex<Vec<serde_json::Value>>,
    agent_route: Mutex<Option<(Option<String>, Option<String>)>>,
    agent_fails: AtomicBool,
    dispatch_log: Mutex<Vec<(String, Vec<u8>)>>,
    /// Every `'llm'` BEGIN request body, in call order (the
    /// summarizer-input pin point).
    begin_log: Mutex<Vec<serde_json::Value>>,
    /// The grants the shell issued, in call order.
    grants: Mutex<Vec<(String, String)>>,
    /// Every `'tools'` registration body, in call order.
    tools_calls: Mutex<Vec<serde_json::Value>>,
    /// Scripted estimate-content prices (unscripted texts price at
    /// the fixed density the real estimator pins).
    estimates: Mutex<HashMap<String, u64>>,
    /// The agent-side maintenance window: `(token, aborted)` (the
    /// loop shell's window state machine, scripted).
    window: Mutex<Option<(String, bool)>>,
    /// Arms the BEGIN busy refusal (a running turn or another open
    /// window).
    agent_busy: AtomicBool,
    /// Arms the missing-context-window face (the warned-once skip
    /// arm drives against a capacity-less adapter).
    no_context_window: AtomicBool,
    /// Arms the window-close (`MAINTENANCE_END`) refusal (P2-6: the
    /// close lands after the transaction, so its failure must not
    /// replace the compaction answer).
    end_fails: AtomicBool,
    /// Arms the POLL abort flag from the first poll (a cancel racing
    /// the admission).
    cancel_at_entry: AtomicBool,
    /// Raises the window abort when the llm DRAIN arm serves a
    /// non-final batch (a cancel landing mid-summarization).
    cancel_on_first_drain: AtomicBool,
    /// Every flush request id, in call order (the durability pin).
    flush_log: Mutex<Vec<String>>,
    /// Every `session-persistence` event-type declaration payload, in
    /// call order (the activation-declare pin, D21).
    declared: Mutex<Vec<String>>,
    /// Arms a scripted flush refusal (the persistence face).
    flush_fails: AtomicBool,
    /// Every `'llm'` ABORT request body, in call order (the
    /// cancellation forwarding pin).
    llm_aborts: Mutex<Vec<serde_json::Value>>,
}

/// Routes one `'session-persistence'` require to the real service,
/// recording (or refusing, when scripted) the flush face on the way
/// through.
fn serve_persistence(
    state: &TestHost,
    method: u32,
    payload: &serde_json::Value,
) -> Result<serde_json::Value, String> {
    if method == fr_wire::services::session_persistence::METHOD_DECLARE_EVENT_TYPES_ENSURE {
        // Record the activation-declared event types (the D21 pin). The
        // service.rs `dispatch` the harness drives lacks this branch (the
        // running plugin's shell dispatch owns it), so answer here.
        let types = payload
            .get("types")
            .and_then(serde_json::Value::as_array)
            .map(|types| {
                types
                    .iter()
                    .filter_map(serde_json::Value::as_str)
                    .map(str::to_owned)
                    .collect::<Vec<_>>()
            })
            .unwrap_or_default();
        state
            .declared
            .lock()
            .expect("host declared lock")
            .extend(types.clone());
        return Ok(serde_json::json!({ "declared": types.len() }));
    }
    if method == fr_wire::services::session_persistence::METHOD_SESSION_FLUSH {
        state
            .flush_log
            .lock()
            .expect("host flush lock")
            .push(payload["id"].as_str().unwrap_or_default().to_owned());
        if state.flush_fails.load(Ordering::Acquire) {
            return Err("disk full".to_owned());
        }
    }
    serve_sessions(state, method, payload)
}

/// Routes one `'session-persistence'` require to the real service.
fn serve_sessions(
    state: &TestHost,
    method: u32,
    payload: &serde_json::Value,
) -> Result<serde_json::Value, String> {
    let mut sessions = state.sessions.lock().expect("host session lock");
    match session_dispatch(method, payload.to_string().as_bytes(), &mut sessions) {
        Ok(bytes) => serde_json::from_slice(&bytes).map_err(|e| e.to_string()),
        Err(message) => Err(message),
    }
}

/// Routes one `'llm'` require to the scripted faces.
fn serve_llm(
    state: &TestHost,
    method: u32,
    payload: &serde_json::Value,
) -> Result<serde_json::Value, String> {
    match method {
        fr_wire::services::llm::METHOD_RESOLVE_MODEL_INFO => {
            if state.no_context_window.load(Ordering::Acquire) {
                return Ok(serde_json::json!({
                    "provider": "deepseek", "id": "m1", "name": "M1",
                    "defaultMaxTokens": 4_096,
                }));
            }
            Ok(serde_json::json!({
                "provider": "deepseek", "id": "m1", "name": "M1",
                "context": { "contextWindow": 262_144 },
                "defaultMaxTokens": 4_096,
            }))
        }
        fr_wire::services::llm::METHOD_BEGIN => {
            state
                .begin_log
                .lock()
                .expect("host begin lock")
                .push(payload.clone());
            Ok(serde_json::json!({ "generationId": "g1" }))
        }
        fr_wire::services::llm::METHOD_DRAIN => {
            let mut batches = state.llm_batches.lock().expect("host batches lock");
            let batch = if batches.is_empty() {
                serde_json::json!({ "generationId": "g1", "chunks": [], "done": true })
            } else {
                batches.remove(0)
            };
            if state.cancel_on_first_drain.load(Ordering::Acquire)
                && batch["done"] != serde_json::Value::Bool(true)
                && let Some(entry) = state.window.lock().expect("host window lock").as_mut()
            {
                entry.1 = true;
            }
            Ok(batch)
        }
        fr_wire::services::llm::METHOD_ABORT => {
            state
                .llm_aborts
                .lock()
                .expect("host aborts lock")
                .push(payload.clone());
            Ok(serde_json::json!({}))
        }
        fr_wire::services::llm::METHOD_IMAGE_REQUEST_PRICING => Ok(
            serde_json::json!({ "prices": [{ "visualTokens": 900, "text": "image handle text" }] }),
        ),
        fr_wire::services::llm::METHOD_FS_BACKEND => Ok(serde_json::json!({ "backend": "local" })),
        _ => Err(format!("unknown llm method {method}")),
    }
}

/// Routes one `'agent'` require to the scripted route facts.
fn serve_agent(state: &TestHost) -> serde_json::Value {
    let route = state.agent_route.lock().expect("host route lock").clone();
    let mut reply = serde_json::json!({ "status": "idle" });
    if let Some((provider, model)) = route {
        if let Some(provider) = provider {
            reply["provider"] = serde_json::Value::String(provider);
        }
        if let Some(model) = model {
            reply["model"] = serde_json::Value::String(model);
        }
    }
    reply
}

/// The agent-side window state machine (the loop shell's
/// BEGIN/POLL/END face, scripted): the busy refusal carries the
/// verbatim loop rejection, the abort flag arms through the two
/// cancel scripts.
fn serve_agent_method(state: &TestHost, method: u32) -> Result<serde_json::Value, String> {
    const BUSY: &str = "agent \"s1\" already has active work";
    match method {
        fr_wire::services::agent::METHOD_STATUS => Ok(serve_agent(state)),
        fr_wire::services::agent::METHOD_MAINTENANCE_BEGIN => {
            {
                let mut window = state.window.lock().expect("host window lock");
                if state.agent_busy.load(Ordering::Acquire) || window.is_some() {
                    return Err(BUSY.to_owned());
                }
                *window = Some((
                    "test-token".to_owned(),
                    state.cancel_at_entry.load(Ordering::Acquire),
                ));
            }
            Ok(serde_json::json!({ "token": "test-token" }))
        }
        fr_wire::services::agent::METHOD_MAINTENANCE_POLL => {
            let window = state.window.lock().expect("host window lock");
            match window.as_ref() {
                Some((token, aborted)) => {
                    Ok(serde_json::json!({ "aborted": aborted, "token": token }))
                }
                None => Err("no matching maintenance window".to_owned()),
            }
        }
        fr_wire::services::agent::METHOD_MAINTENANCE_END => {
            if state.end_fails.load(Ordering::Acquire) {
                return Err("window close refused by the scripted loop".to_owned());
            }
            let owned = {
                let window = state.window.lock().expect("host window lock");
                matches!(window.as_ref(), Some((token, _)) if token == "test-token")
            };
            if owned {
                *state.window.lock().expect("host window lock") = None;
                Ok(serde_json::json!({ "queued": true }))
            } else {
                Err("no matching maintenance window".to_owned())
            }
        }
        _ => Err(format!("unknown agent method {method}")),
    }
}

/// Prices the live session dynamically (every surface node at 60000)
/// so the measurement always matches the real surface.
fn serve_measure(state: &TestHost, session_id: &str) -> serde_json::Value {
    let sessions = state.sessions.lock().expect("host session lock");
    let session = sessions
        .store()
        .get(&fr_wire::ids::SessionId::new(session_id))
        .expect("live session");
    let event_count = session.events().len() as u64;
    let surface = fr_session::fold_surface(session.events()).expect("surface fold");
    let nodes: Vec<serde_json::Value> = surface
        .nodes
        .iter()
        .map(|seq| {
            serde_json::json!({
                "seq": seq.get(),
                "tokens": 60_000,
                "heuristicTokens": 60_000,
            })
        })
        .collect();
    let total = 60_000 * nodes.len() as u64;
    drop(sessions);
    serde_json::json!({
        "logRevision": event_count,
        "baseline": { "kind": "none", "tokens": 0 },
        "surfaceDeltaTokens": total,
        "totalTokens": total,
        "surfaceTokens": total,
        "nodes": nodes,
    })
}

/// One full-fidelity require router: session-persistence rides the
/// real service, the meter prices the live session, llm and agent
/// answer their scripts.
unsafe extern "C" fn host_require(
    host: *mut c_void,
    service: *const u8,
    service_len: usize,
    method: u32,
    in_data: *const u8,
    in_len: usize,
    out_buf: *mut u8,
    cap: usize,
    out_len: *mut usize,
) -> i32 {
    // SAFETY: `host` is the `TestHost` the harness installed.
    let state = unsafe { &*host.cast::<TestHost>() };
    // SAFETY: slice-validity per the vtable contract.
    let service =
        unsafe { String::from_utf8_lossy(fr_host_link::read_host_slice(service, service_len)) };
    let payload: serde_json::Value = if in_len == 0 {
        serde_json::Value::Null
    } else {
        // SAFETY: same contract.
        match serde_json::from_slice(unsafe { fr_host_link::read_host_slice(in_data, in_len) }) {
            Ok(value) => value,
            Err(error) => {
                let bytes = serde_json::json!({ "error": error.to_string() })
                    .to_string()
                    .into_bytes();
                // SAFETY: buffer protocol.
                let _ = unsafe { dougong_abi::write_out(&bytes, out_buf, cap, out_len) };
                return STATUS_FAILED;
            }
        }
    };
    let answer: Result<serde_json::Value, String> = match service.as_ref() {
        fr_wire::services::session_persistence::SERVICE_NAME => {
            serve_persistence(state, method, &payload)
        }
        fr_wire::services::token_meter::SERVICE_NAME => match method {
            fr_wire::services::token_meter::METHOD_MEASURE => {
                let id = payload
                    .get("id")
                    .and_then(serde_json::Value::as_str)
                    .unwrap_or("s1");
                Ok(serve_measure(state, id))
            }
            fr_wire::services::token_meter::METHOD_ESTIMATE_MESSAGE => {
                Ok(serde_json::json!({ "tokens": 20 }))
            }
            fr_wire::services::token_meter::METHOD_ESTIMATE_CONTENT => {
                let text = payload
                    .get("blocks")
                    .and_then(serde_json::Value::as_array)
                    .and_then(|blocks| blocks.first())
                    .and_then(|block| block.get("text"))
                    .and_then(serde_json::Value::as_str)
                    .unwrap_or_default();
                let scripted = state
                    .estimates
                    .lock()
                    .expect("host estimates lock")
                    .get(text)
                    .copied()
                    .unwrap_or_else(|| (text.chars().count() as u64).div_ceil(4) + 4);
                Ok(serde_json::json!({ "tokens": scripted }))
            }
            _ => Err(format!("unknown token-meter method {method}")),
        },
        fr_wire::services::tools::SERVICE_NAME => {
            state
                .tools_calls
                .lock()
                .expect("host tools lock")
                .push(payload);
            Ok(serde_json::json!({ "id": 1 }))
        }
        fr_wire::services::llm::SERVICE_NAME => serve_llm(state, method, &payload),
        fr_wire::services::agent::SERVICE_NAME => {
            if state.agent_fails.load(Ordering::Acquire) {
                return STATUS_FAILED;
            }
            serve_agent_method(state, method)
        }
        fr_wire::services::attachments::SERVICE_NAME => Ok(serde_json::json!({
            "path": "/host/shot.png",
        })),
        fr_wire::services::fs::SERVICE_NAME => {
            Err("the pure path mapping must not require fs".to_owned())
        }
        _ => Err(format!("unknown service {service}")),
    };
    match answer {
        Ok(reply) => {
            let bytes = reply.to_string().into_bytes();
            // SAFETY: buffer protocol.
            if unsafe { dougong_abi::write_out(&bytes, out_buf, cap, out_len) } {
                STATUS_OK
            } else {
                STATUS_CAPACITY
            }
        }
        Err(message) => {
            let bytes = serde_json::json!({ "error": message })
                .to_string()
                .into_bytes();
            // SAFETY: buffer protocol.
            let _ = unsafe { dougong_abi::write_out(&bytes, out_buf, cap, out_len) };
            STATUS_FAILED
        }
    }
}

/// The dispatch double: records every crossing and answers the
/// identity echo (an untouched chain — no summary-error listener).
unsafe extern "C" fn host_dispatch(
    host: *mut c_void,
    event: *const u8,
    event_len: usize,
    _mode: u32,
    payload: *const u8,
    payload_len: usize,
    out_buf: *mut u8,
    cap: usize,
    out_len: *mut usize,
) -> i32 {
    // SAFETY: `host` is the `TestHost` the harness installed.
    let state = unsafe { &*host.cast::<TestHost>() };
    // SAFETY: slice-validity per the vtable contract.
    let event = unsafe { String::from_utf8_lossy(fr_host_link::read_host_slice(event, event_len)) };
    // SAFETY: slice-validity per the vtable contract.
    let payload_bytes = unsafe { fr_host_link::read_host_slice(payload, payload_len) }.to_vec();
    state
        .dispatch_log
        .lock()
        .expect("host dispatch lock")
        .push((event.into_owned(), payload_bytes.clone()));
    // SAFETY: buffer protocol (the identity echo).
    if unsafe { dougong_abi::write_out(&payload_bytes, out_buf, cap, out_len) } {
        STATUS_OK
    } else {
        STATUS_CAPACITY
    }
}

unsafe extern "C" fn host_grant(
    host: *mut c_void,
    target: *const u8,
    target_len: usize,
    granted: *const u8,
    granted_len: usize,
) -> i32 {
    // SAFETY: `host` is the `TestHost` the harness installed.
    let state = unsafe { &*host.cast::<TestHost>() };
    // SAFETY: name buffers valid for their lengths per the contract.
    let target =
        unsafe { String::from_utf8_lossy(fr_host_link::read_host_slice(target, target_len)) };
    // SAFETY: name buffer valid for its length per the contract.
    let granted =
        unsafe { String::from_utf8_lossy(fr_host_link::read_host_slice(granted, granted_len)) };
    state
        .grants
        .lock()
        .expect("host grants lock")
        .push((target.into_owned(), granted.into_owned()));
    STATUS_OK
}

unsafe extern "C" fn host_emit(
    _host: *mut c_void,
    _event: *const u8,
    _event_len: usize,
    _payload: *const u8,
    _payload_len: usize,
) -> i32 {
    STATUS_OK
}

/// A scratch root that removes itself on drop — panic paths included
/// (temp-dir hygiene is the test's own duty; nothing outlives the run).
struct TempRoot(std::path::PathBuf);

impl std::ops::Deref for TempRoot {
    type Target = std::path::PathBuf;

    fn deref(&self) -> &std::path::PathBuf {
        &self.0
    }
}

impl AsRef<std::path::Path> for TempRoot {
    fn as_ref(&self) -> &std::path::Path {
        &self.0
    }
}

impl Drop for TempRoot {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn temp_root(name: &str) -> TempRoot {
    let dir = std::env::temp_dir().join(format!(
        "fr-compaction-shell-{name}-{}",
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .expect("clock")
            .as_nanos()
    ));
    std::fs::create_dir_all(&dir).expect("temp root");
    TempRoot(dir)
}

/// The harness shell over the real session store plus the scripted
/// meter/llm/agent faces: one created session with an open turn,
/// four priced messages, and a routed request header.
fn harness(
    name: &str,
    llm_batches: Vec<serde_json::Value>,
    auto: bool,
) -> (TempRoot, Box<ShellState>, Arc<TestHost>) {
    harness_seeded(name, llm_batches, auto, 4)
}

/// The harness over an explicit user-message seed count (the
/// compact-now null-range fixture seeds none).
fn harness_seeded(
    name: &str,
    llm_batches: Vec<serde_json::Value>,
    auto: bool,
    user_messages: usize,
) -> (TempRoot, Box<ShellState>, Arc<TestHost>) {
    let mut vocabulary = EventVocabulary::core();
    vocabulary
        .declare(&[
            "compaction/start".to_owned(),
            "compaction/summary".to_owned(),
            "compaction/end".to_owned(),
            "compaction/prune".to_owned(),
            "image/offload".to_owned(),
        ])
        .expect("compaction vocabulary declares");
    let sessions_root = temp_root(name);
    let mut sessions = {
        let clock: Arc<dyn Fn() -> i64 + Send + Sync> = Arc::new(|| 1_000);
        let warn: Arc<dyn Fn(String) + Send + Sync> = Arc::new(|_| {});
        SessionService::new(&sessions_root, vocabulary, clock, warn).expect("service")
    };
    session_dispatch(
        fr_wire::services::session_persistence::METHOD_SESSION_CREATE,
        br#"{"id":"s1","meta":{"cwd":"/repo"}}"#,
        &mut sessions,
    )
    .expect("create");
    let mut seed = |body: serde_json::Value| {
        session_dispatch(
            fr_wire::services::session_persistence::METHOD_SESSION_APPEND,
            body.to_string().as_bytes(),
            &mut sessions,
        )
        .expect("seed append");
    };
    seed(serde_json::json!({
        "id": "s1", "type": "turn/start", "data": { "turn": 1 }
    }));
    for index in 0..user_messages {
        seed(serde_json::json!({
            "id": "s1", "type": "user/message",
            "data": {
                "role": "user",
                "id": format!("usr-{index}"),
                "content": [{ "type": "text", "text": format!("turn {index}") }],
                "source": { "kind": "user" },
            },
            "surfaceOp": "append",
        }));
    }
    seed(serde_json::json!({
        "id": "s1", "type": "request/header",
        "data": {
            "header": {
                "config": {
                    "provider": "deepseek",
                    "model": "m1",
                    "maxTokens": 1_024,
                },
            },
            "reason": "initial",
        },
    }));

    let host = Arc::new(TestHost {
        sessions: Mutex::new(sessions),
        llm_batches: Mutex::new(llm_batches),
        agent_route: Mutex::new(Some((Some("deepseek".to_owned()), Some("m1".to_owned())))),
        agent_fails: AtomicBool::new(false),
        dispatch_log: Mutex::new(Vec::new()),
        begin_log: Mutex::new(Vec::new()),
        grants: Mutex::new(Vec::new()),
        tools_calls: Mutex::new(Vec::new()),
        estimates: Mutex::new(std::collections::HashMap::new()),
        window: Mutex::new(None),
        agent_busy: AtomicBool::new(false),
        no_context_window: AtomicBool::new(false),
        end_fails: AtomicBool::new(false),
        cancel_at_entry: AtomicBool::new(false),
        cancel_on_first_drain: AtomicBool::new(false),
        flush_log: Mutex::new(Vec::new()),
        flush_fails: AtomicBool::new(false),
        llm_aborts: Mutex::new(Vec::new()),
        declared: Mutex::new(Vec::new()),
    });
    let exports = HostExports {
        grant: host_grant,
        dispatch: host_dispatch,
        host_handle: Arc::into_raw(Arc::clone(&host)).cast::<c_void>().cast_mut(),
        require: host_require,
        emit: host_emit,
        realm_spawn: fr_wire::vtable::realm_stubs::spawn,
        realm_retire: fr_wire::vtable::realm_stubs::retire,
        realm_require: fr_wire::vtable::realm_stubs::require,
        ..fr_wire::vtable::inert_host_exports()
    };
    let gate = if auto {
        serde_json::json!({ "auto": true })
    } else {
        // The auto default resolves true (the 17d port's default
        // registration); the inert fixture turns it off explicitly.
        serde_json::json!({ "auto": false })
    };
    let config = resolve_config(&gate).expect("harness config resolves");
    let state = Box::new(ShellState::assembled(super::HostLink::new(exports), config));
    (sessions_root, state, host)
}

/// Drives one `on_event` crossing through the shell's FFI entry,
/// resolving a deferred continuation like the host does (the rest of
/// the chain is empty, so the identity echoes back through
/// `on_next`).
fn drive(state: &mut ShellState, event: u32, payload: &[u8]) -> (i32, Vec<u8>) {
    let mut out = vec![0_u8; 4096];
    let mut len = 0_usize;
    // SAFETY: the handle aliases the live harness shell; the buffer
    // contract holds for the out slice and len slot.
    let status = unsafe {
        super::on_event(
            std::ptr::from_mut(state).cast::<c_void>(),
            event,
            MODE_WATERFALL,
            payload.as_ptr(),
            payload.len(),
            1,
            out.as_mut_ptr(),
            out.len(),
            &raw mut len,
        )
    };
    out.truncate(len);
    if status != STATUS_DEFERRED {
        return (status, out);
    }
    let mut chain = vec![0_u8; 4096];
    let mut chain_len = 0_usize;
    // SAFETY: same handle and buffer contract as the on_event drive.
    let resolved = unsafe {
        super::on_next(
            std::ptr::from_mut(state).cast::<c_void>(),
            event,
            STATUS_OK,
            payload.as_ptr(),
            payload.len(),
            chain.as_mut_ptr(),
            chain.len(),
            &raw mut chain_len,
        )
    };
    chain.truncate(chain_len);
    (resolved, chain)
}

fn event_types(host: &TestHost) -> Vec<String> {
    let sessions = host.sessions.lock().expect("host session lock");
    let session = sessions
        .store()
        .get(&fr_wire::ids::SessionId::new("s1"))
        .expect("live session");
    let types: Vec<String> = session
        .events()
        .iter()
        .map(|event| event.event_type().to_owned())
        .collect();
    drop(sessions);
    types
}

/// The automatic pre-step listener compacts the over-threshold
/// session inside the open turn and defers like the rest of the
/// chain (the dsh always-`next()` listener).
#[test]
fn pre_step_compacts_and_defers() {
    let (_sessions_root, mut state, host) =
        harness("pressure", vec![checkpoint_batch("checkpoint body")], true);
    let pre_step_payload = br#"{"sessionId":"s1","messages":[],"turn":1,"step":1}"#.to_vec();
    let (status, reply) = drive(&mut state, EV_PRE_STEP, &pre_step_payload);
    assert_eq!(status, STATUS_OK, "the deferred crossing resolves");
    assert_eq!(
        reply, pre_step_payload,
        "the untouched chain echoes the payload (the identity continuation)"
    );
    // The trigger math pins at the decision's own numbers: with the
    // routed max-tokens reserved and the 64k headroom, the threshold
    // is floor(min(window × 0.8, budget − 65536)).
    let policy = crate::config::resolve_target_policy(&state.config, "deepseek", "m1");
    let spec = crate::config::resolve_compact_spec(&policy, 200_000, 8_192).expect("spec");
    assert_eq!(
        spec.threshold_tokens, 126_272,
        "floor(min(200000×0.8, (200000−8192)−65536))"
    );
    let types = event_types(&host);
    assert!(types.contains(&"compaction/start".to_owned()));
    assert!(types.contains(&"compaction/summary".to_owned()));
    assert!(types.contains(&"compaction/end".to_owned()));
    state.join_relay();
}

/// A disposed session (the `/clear` race) is skipped quietly by the
/// pressure listener instead of opening a dead session and logging a
/// failed compaction.
#[test]
fn pre_step_skips_a_disposed_session_quietly() {
    let (_sessions_root, mut state, host) = harness(
        "pressure-disposed",
        vec![checkpoint_batch("checkpoint body")],
        true,
    );
    {
        let mut sessions = host.sessions.lock().expect("host session lock");
        session_dispatch(
            fr_wire::services::session_persistence::METHOD_SESSION_DISPOSE,
            br#"{"id":"s1"}"#,
            &mut sessions,
        )
        .expect("dispose");
    }
    let pre_step_payload = br#"{"sessionId":"s1","messages":[],"turn":1,"step":1}"#.to_vec();
    let (status, reply) = drive(&mut state, EV_PRE_STEP, &pre_step_payload);
    assert_eq!(status, STATUS_OK, "the late pre-step defers normally");
    assert_eq!(reply, pre_step_payload, "the chain value stays untouched");
    assert!(
        host.begin_log.lock().expect("begin log").is_empty(),
        "no summarizer call runs for a disposed session"
    );
    assert_eq!(
        state.warned_pressure_target_count(),
        0,
        "the disposed-session skip is not a pressure failure"
    );
    state.join_relay();
}

/// `auto=false` keeps the listeners inert: the kernel may still
/// deliver, but the handler compacts nothing (the dsh plugin would
/// not have registered).
#[test]
fn auto_gate_keeps_the_listeners_inert() {
    let (_sessions_root, mut state, host) = harness("inert", vec![], false);
    let (status, _reply) = drive(
        &mut state,
        EV_PRE_STEP,
        br#"{"sessionId":"s1","messages":[],"turn":1,"step":1}"#,
    );
    assert_eq!(status, STATUS_OK);
    let types = event_types(&host);
    assert!(
        !types.iter().any(|name| name.starts_with("compaction/")),
        "the gate-off handler compacts nothing: {types:?}"
    );
    state.join_relay();
}

/// A capacity-less adapter skips the pressure compaction with one
/// warning per target: both crossings defer OK, nothing compacts,
/// and the second crossing adds no second warning (the dsh
/// `warnedPressureConfigTargets` discipline).
#[test]
fn missing_capacity_warns_once_and_defers() {
    let (_sessions_root, mut state, host) = harness("no-capacity", Vec::new(), true);
    host.no_context_window.store(true, Ordering::Release);
    let pre_step_payload = br#"{"sessionId":"s1","messages":[],"turn":1,"step":1}"#.to_vec();
    let (status, _reply) = drive(&mut state, EV_PRE_STEP, &pre_step_payload);
    assert_eq!(status, STATUS_OK, "the skip never errors the listener");
    let first = state.warned_pressure_target_count();
    assert_eq!(first, 1, "the first crossing warns once: {first}");
    let (status, _reply) = drive(&mut state, EV_PRE_STEP, &pre_step_payload);
    assert_eq!(status, STATUS_OK);
    assert_eq!(
        state.warned_pressure_target_count(),
        first,
        "the second crossing stays silent (the warned-once set)"
    );
    let types = event_types(&host);
    assert!(
        !types.iter().any(|name| name.starts_with("compaction/")),
        "the capacity-less target never compacts: {types:?}"
    );
    state.join_relay();
}

/// The summarization request composes the routed request's
/// cacheable prefix: the surface-node-0 system head, the shadowed
/// messages in surface order, the routed header's tool schemas, and
/// exactly one final user message carrying the compaction
/// instruction (the dsh `buildSummarizationInput` plus the appended
/// directive).
#[test]
fn summarize_request_composes_the_cacheable_prefix() {
    let gate = serde_json::json!({ "auto": true });
    let (_sessions_root, mut state, host) =
        harness_with_config("summarize-compose", vec![checkpoint_batch("body")], &gate);
    {
        let mut sessions = host.sessions.lock().expect("host session lock");
        let mut seed = |body: serde_json::Value| {
            session_dispatch(
                fr_wire::services::session_persistence::METHOD_SESSION_APPEND,
                body.to_string().as_bytes(),
                &mut sessions,
            )
            .expect("seed append");
        };
        seed(serde_json::json!({ "id": "s1", "type": "turn/start", "data": { "turn": 1 } }));
        seed(serde_json::json!({
            "id": "s1", "type": "system/message",
            "data": {
                "turn": 1, "step": 1,
                "message": { "role": "system", "id": "sys-head",
                    "content": [{ "type": "text", "text": "SYSTEM HEAD" }],
                    "source": { "kind": "system-prompt" } },
            },
            "surfaceOp": "append",
        }));
        for index in 0..4 {
            seed(serde_json::json!({
                "id": "s1", "type": "user/message",
                "data": {
                    "role": "user", "id": format!("usr-{index}"),
                    "content": [{ "type": "text", "text": format!("turn {index}") }],
                    "source": { "kind": "user" },
                },
                "surfaceOp": "append",
            }));
        }
        seed(serde_json::json!({
            "id": "s1", "type": "request/header",
            "data": {
                "header": {
                    "config": { "provider": "deepseek", "model": "m1", "maxTokens": 1_024 },
                    "tools": [{ "name": "grep", "description": "search",
                                "parameters": { "type": "object", "properties": {} } }],
                },
                "reason": "initial",
            },
        }));
    }
    let payload = br#"{"sessionId":"s1","messages":[],"turn":1,"step":1}"#.to_vec();
    let (status, _reply) = drive(&mut state, EV_PRE_STEP, &payload);
    assert_eq!(status, STATUS_OK);
    let begins = host.begin_log.lock().expect("begin log").clone();
    assert_eq!(begins.len(), 1, "one summarizer call");
    let request = &begins[0]["request"];
    assert_eq!(request["provider"], "deepseek");
    assert_eq!(request["model"], "m1");
    let messages = request["messages"].as_array().expect("messages");
    assert_eq!(
        messages.len(),
        5,
        "system head + the shadowed users + the directive"
    );
    let head = &messages[0];
    assert_eq!(head["kind"], "durable");
    assert_eq!(head["message"]["content"][0]["text"], "SYSTEM HEAD");
    for (index, message) in messages[1..4].iter().enumerate() {
        assert_eq!(message["kind"], "durable");
        assert_eq!(
            message["message"]["content"][0]["text"],
            format!("turn {index}"),
            "the shadowed messages ride in surface order"
        );
    }
    let directive = messages.last().expect("directive");
    assert_eq!(directive["kind"], "user-input");
    assert_eq!(
        directive["content"][0]["text"],
        crate::prompts::COMPACTION_INSTRUCTION,
        "exactly one final user message carries the instruction"
    );
    assert_eq!(
        request["tools"].as_array().map(Vec::len),
        Some(1),
        "the routed header's tool schemas ride the call: {request}"
    );
    assert_eq!(request["tools"][0]["name"], "grep");
    state.join_relay();
}

/// The overflow recovery arm: the first context overflow compacts
/// and rules the retry; the second spends the budget (the default
/// max-overflow-retries of one) into the preserved-error arm.
#[test]
fn request_error_recovery_rules_retry_then_budget_exhausts() {
    let (_sessions_root, mut state, _host) =
        harness("overflow", vec![checkpoint_batch("checkpoint body")], true);
    let failure =
        br#"{"sessionId":"s1","failure":{"message":"window","code":"CONTEXT_WINDOW_EXCEEDED"}}"#;
    let (status, reply) = drive(&mut state, EV_REQUEST_ERROR, failure);
    assert_eq!(status, STATUS_OK);
    assert_eq!(reply, RETRY_CHAIN_VALUE, "the recovery rules a retry");
    let (status, reply) = drive(&mut state, EV_REQUEST_ERROR, failure);
    assert_eq!(status, STATUS_OK);
    assert_eq!(
        reply, failure,
        "the second overflow preserves the original error (the identity continuation)"
    );
    state.join_relay();
}

/// The bookkeeping listeners: an idle status and an assistant
/// response reset the session's overflow sequence, so a later
/// overflow rules a retry again.
#[test]
fn bookkeeping_resets_the_overflow_sequence() {
    let (_sessions_root, mut state, host) = harness(
        "bookkeeping",
        vec![
            checkpoint_batch("first checkpoint"),
            checkpoint_batch("second checkpoint"),
        ],
        true,
    );
    let failure =
        br#"{"sessionId":"s1","failure":{"message":"window","code":"CONTEXT_WINDOW_EXCEEDED"}}"#;
    let (status, reply) = drive(&mut state, EV_REQUEST_ERROR, failure);
    assert_eq!(reply, RETRY_CHAIN_VALUE, "the first overflow rules a retry");
    let _ = status;
    // The retry rides a real forced compaction: the reduction
    // transacted before the ruling (the dsh overflow arm).
    let types = event_types(&host);
    assert!(types.contains(&"compaction/start".to_owned()), "{types:?}");
    assert!(types.contains(&"compaction/end".to_owned()), "{types:?}");
    // The assistant response resets the fresh sequence (the dsh
    // session/event arm) and the idle flip clears the counter.
    let (status, _reply) = drive(
        &mut state,
        EV_SESSION_EVENT,
        br#"{"sessionId":"s1","event":{"type":"assistant/message"}}"#,
    );
    assert_eq!(status, STATUS_OK);
    let (status, _reply) = drive(
        &mut state,
        EV_STATUS,
        br#"{"sessionId":"s1","status":"idle"}"#,
    );
    assert_eq!(status, STATUS_OK);
    let (status, reply) = drive(&mut state, EV_REQUEST_ERROR, failure);
    assert_eq!(status, STATUS_OK);
    assert_eq!(
        reply, RETRY_CHAIN_VALUE,
        "the reset sequence rules a retry again"
    );
    state.join_relay();
}

/// The session's terminal edge reclaims both per-session rows: a
/// disposed session leaves no overflow counter and no overflow mark,
/// so an id reuse starts from a clean sequence (the dsh `WeakMap`
/// reclamation).
#[test]
fn session_disposed_reclaims_the_overflow_rows() {
    let (_sessions_root, mut state, _host) = harness(
        "disposed",
        vec![
            checkpoint_batch("first checkpoint"),
            checkpoint_batch("second checkpoint"),
        ],
        true,
    );
    let failure =
        br#"{"sessionId":"s1","failure":{"message":"window","code":"CONTEXT_WINDOW_EXCEEDED"}}"#;
    let (status, reply) = drive(&mut state, EV_REQUEST_ERROR, failure);
    assert_eq!(status, STATUS_OK);
    assert_eq!(reply, RETRY_CHAIN_VALUE, "the overflow marks the session");
    assert!(
        state.overflow_sessions.contains("s1"),
        "the overflow mark lands on the session row"
    );
    assert!(
        state.overflow_retries.contains_key("s1"),
        "the retry counter lands on the session row"
    );

    let (status, _reply) = drive(&mut state, EV_DISPOSED, br#"{"sessionId":"s1"}"#);
    assert_eq!(status, STATUS_OK);
    assert!(
        !state.overflow_sessions.contains("s1"),
        "the disposed session leaves no overflow mark"
    );
    assert!(
        !state.overflow_retries.contains_key("s1"),
        "the disposed session leaves no retry counter"
    );

    // A same-id session starts from a clean sequence: the first
    // overflow rules a retry again instead of reading a stale budget.
    let (status, reply) = drive(&mut state, EV_REQUEST_ERROR, failure);
    assert_eq!(status, STATUS_OK);
    assert_eq!(
        reply, RETRY_CHAIN_VALUE,
        "the fresh session rules a retry on its first overflow"
    );
    state.join_relay();
}

/// The pre-step listener with no resolvable summarization target
/// fails inside the transaction: the paired failed close leaves
/// start+end and no summary (the frozen-facts capture preserves the
/// dsh in-transaction trace).
#[test]
fn capture_failure_leaves_the_paired_failed_close() {
    let (_sessions_root, mut state, host) = harness("capture-fail", vec![], true);
    host.agent_fails.store(true, Ordering::Release);
    let (status, _reply) = drive(
        &mut state,
        EV_PRE_STEP,
        br#"{"sessionId":"s1","messages":[],"turn":1,"step":1}"#,
    );
    assert_eq!(status, STATUS_OK, "the always-defer listener resolves");
    let types = event_types(&host);
    assert!(types.contains(&"compaction/start".to_owned()));
    assert!(types.contains(&"compaction/end".to_owned()));
    assert!(
        !types.contains(&"compaction/summary".to_owned()),
        "the failed capture spends no summarization: {types:?}"
    );
    state.join_relay();
}

/// Builds one user/message event body carrying `count` image
/// attachments (the decision writer's target shape).
fn image_user_body(id: &str, count: usize) -> serde_json::Value {
    serde_json::json!({
        "role": "user",
        "id": id,
        "content": (0..count)
            .map(|index| serde_json::json!({
                "type": "image",
                "attachment": {
                    "attachmentId": format!("a-{id}-{index}"),
                    "mediaType": "image/png",
                    "bytes": 10,
                    "width": 1,
                    "height": 1,
                },
            }))
            .collect::<Vec<_>>(),
        "source": { "kind": "user" },
    })
}

/// Appends one plain text user message to the live session.
fn seed_plain_user(host: &TestHost) {
    let mut sessions = host.sessions.lock().expect("host session lock");
    session_dispatch(
        fr_wire::services::session_persistence::METHOD_SESSION_APPEND,
        serde_json::json!({
            "id": "s1", "type": "user/message",
            "data": {
                "role": "user",
                "id": "usr-trailer",
                "content": [{ "type": "text", "text": "after" }],
                "source": { "kind": "user" },
            },
            "surfaceOp": "append",
        })
        .to_string()
        .as_bytes(),
        &mut sessions,
    )
    .expect("seed plain user");
}

/// Appends one image-carrying user message to the live session.
fn seed_image_user(host: &TestHost, id: &str, count: usize) {
    let mut sessions = host.sessions.lock().expect("host session lock");
    session_dispatch(
        fr_wire::services::session_persistence::METHOD_SESSION_APPEND,
        serde_json::json!({
            "id": "s1", "type": "user/message", "data": image_user_body(id, count),
            "surfaceOp": "append",
        })
        .to_string()
        .as_bytes(),
        &mut sessions,
    )
    .expect("seed image user");
}

/// The failing summary batch: a terminal error finish carrying the
/// `IMAGE_OFFLOAD_REQUIRED` failure facts.
fn offload_fail_batch(count: u64) -> serde_json::Value {
    serde_json::json!({
        "generationId": "g1",
        "chunks": [
            { "type": "finish", "reason": { "kind": "error", "failure": {
                "message": "offload", "code": "IMAGE_OFFLOAD_REQUIRED",
                "offloadImages": count,
            } } },
        ],
        "done": true,
    })
}

/// The overflow recovery rides the pruner and the summary-error
/// offload arm: the failing summary reports one offload, the
/// built-in consumer lands the decision in the transaction view,
/// the re-prepared input carries the offloaded mark, and the retry
/// completes the compaction into a ruled retry.
#[test]
fn overflow_offload_recovery_completes_with_marks() {
    let (_sessions_root, mut state, host) = harness(
        "offload-recover",
        vec![offload_fail_batch(1), checkpoint_batch("recovered body")],
        true,
    );
    seed_image_user(&host, "u-img", 1);
    // A trailing plain node keeps the image inside the shadowed
    // region (the selection retains the newest surface node).
    seed_plain_user(&host);

    let failure =
        br#"{"sessionId":"s1","failure":{"message":"window","code":"CONTEXT_WINDOW_EXCEEDED"}}"#;
    let (status, reply) = drive(&mut state, EV_REQUEST_ERROR, failure);
    assert_eq!(status, STATUS_OK);
    assert_eq!(reply, RETRY_CHAIN_VALUE, "the recovery rules a retry");

    // The durable decision landed before the compaction close.
    let types = event_types(&host);
    assert!(
        types.contains(&"image/offload".to_owned()),
        "the decision event lands: {types:?}"
    );
    assert!(types.contains(&"compaction/end".to_owned()), "{types:?}");

    // The re-prepared summarizer input carries the projected mark.
    let begins = host.begin_log.lock().expect("begin log").clone();
    assert!(begins.len() >= 2, "two summarizer calls: {}", begins.len());
    let second = &begins[1];
    let messages = second["request"]["messages"].as_array().expect("messages");
    let offloaded = serde_json::to_string(&messages).expect("json");
    assert!(
        offloaded.contains("\"offloaded\":true"),
        "the re-prepared input sees the offloaded mark: {offloaded}"
    );
    // A summary failure under a DIFFERENT code never offloads: the
    // waterfall arm matches the offload code only (the dsh default
    // false), and the recovery preserves the original error.
    let (_sessions_root, mut state2, host2) = harness(
        "offload-recover-other-code",
        vec![serde_json::json!({
            "generationId": "g1",
            "chunks": [{ "type": "finish", "reason": { "kind": "error", "failure": {
                "message": "nope", "code": "PROVIDER_ERROR",
            } } }],
            "done": true,
        })],
        true,
    );
    seed_image_user(&host2, "u-other", 1);
    seed_plain_user(&host2);
    let failure =
        br#"{"sessionId":"s1","failure":{"message":"window","code":"CONTEXT_WINDOW_EXCEEDED"}}"#;
    let (status, reply) = drive(&mut state2, EV_REQUEST_ERROR, failure);
    assert_eq!(status, STATUS_OK);
    assert_eq!(reply, failure, "the unmatched code never recovers");
    let types = event_types(&host2);
    assert!(
        !types.contains(&"image/offload".to_owned()),
        "no decision lands under a foreign code: {types:?}"
    );
    state2.join_relay();
    state.join_relay();
}

/// The request-error image-offload arm: the offload count selects
/// the oldest un-offloaded occurrences in surface order and rules
/// the retry without spending overflow budget.
#[test]
fn request_error_offload_arm_rules_retry() {
    let (_sessions_root, mut state, host) = harness("offload-req", vec![], true);
    seed_image_user(&host, "u-a", 1);
    seed_image_user(&host, "u-b", 2);

    let failure = br#"{"sessionId":"s1","failure":{"message":"budget","code":"IMAGE_OFFLOAD_REQUIRED","offloadImages":2}}"#;
    let (status, reply) = drive(&mut state, EV_REQUEST_ERROR, failure);
    assert_eq!(status, STATUS_OK);
    assert_eq!(reply, RETRY_CHAIN_VALUE, "the landed offload rules a retry");

    let types = event_types(&host);
    assert!(
        types.iter().filter(|t| *t == "image/offload").count() == 1,
        "one decision event: {types:?}"
    );
    // The decision selects the oldest two occurrences across the
    // two messages in surface order.
    let sessions = host.sessions.lock().expect("host session lock");
    let session = sessions
        .store()
        .get(&fr_wire::ids::SessionId::new("s1"))
        .expect("live session");
    let decision = session
        .events()
        .iter()
        .rev()
        .find(|event| event.event_type() == "image/offload")
        .expect("decision event");
    let fr_wire::event::SessionEventData::Unknown(unknown) = &decision.data else {
        panic!("unknown carrier");
    };
    let data = serde_json::Value::Object(unknown.data.clone());
    let targets = data["targets"].as_array().expect("targets");
    assert_eq!(targets.len(), 2);
    // The harness seeds four plain users first, so the image
    // messages occupy surface nodes 6 and 7; the oldest two
    // occurrences spread across both in surface order.
    assert_eq!(targets[0]["seq"], serde_json::json!(6));
    assert_eq!(targets[0]["imageIndexes"], serde_json::json!([0]));
    assert_eq!(targets[1]["seq"], serde_json::json!(7));
    assert_eq!(targets[1]["imageIndexes"], serde_json::json!([0]));
    drop(sessions);
    // The durable repair never compacts and never spends overflow
    // budget: a later context overflow still runs its own
    // forced-compaction attempt (the dsh discipline).
    assert!(
        !types.iter().any(|name| name.starts_with("compaction/")),
        "the offload arm never compacts: {types:?}"
    );
    let overflow =
        br#"{"sessionId":"s1","failure":{"message":"window","code":"CONTEXT_WINDOW_EXCEEDED"}}"#;
    let (status, reply) = drive(&mut state, EV_REQUEST_ERROR, overflow);
    assert_eq!(status, STATUS_OK);
    let types = event_types(&host);
    assert!(
        types.contains(&"compaction/start".to_owned()),
        "the fresh overflow spends its own fresh budget (the attempt ran): {types:?}"
    );
    assert_eq!(
        reply, overflow,
        "the batch-less attempt preserves the original error"
    );
    state.join_relay();
}

/// Nothing to offload keeps the chain untouched (the dsh `next()`
/// arm): no decision event and the identity echo.
#[test]
fn request_error_offload_arm_defers_without_targets() {
    let (_sessions_root, mut state, _host) = harness("offload-defer", vec![], true);
    let failure = br#"{"sessionId":"s1","failure":{"message":"budget","code":"IMAGE_OFFLOAD_REQUIRED","offloadImages":1}}"#;
    let (status, reply) = drive(&mut state, EV_REQUEST_ERROR, failure);
    assert_eq!(status, STATUS_OK);
    assert_eq!(reply, failure, "the untouched chain echoes the payload");
    state.join_relay();
}

/// The pruner lands over-budget tool results as shadow-priced
/// replacements inside the overflow recovery, and the pass runs
/// before the range selection (the dsh overflow arm).
#[test]
fn overflow_prune_lands_shadow_priced_replacements() {
    let (_sessions_root, mut state, host) = harness(
        "prune-recover",
        vec![checkpoint_batch("checkpoint body")],
        true,
    );
    // A tool result whose text far exceeds the 8192 default.
    let long_text = "x".repeat(9_000);
    let mut sessions = host.sessions.lock().expect("host session lock");
    session_dispatch(
        fr_wire::services::session_persistence::METHOD_SESSION_APPEND,
        serde_json::json!({
            "id": "s1", "type": "tool/result",
            "data": {
                "turn": 1, "step": 1,
                "message": {
                    "role": "tool", "id": "t-1",
                    "content": [{ "type": "text", "text": long_text }],
                    "source": { "kind": "tool", "callId": "c-1" },
                    "toolCallId": "c-1",
                },
            },
            "surfaceOp": "append",
        })
        .to_string()
        .as_bytes(),
        &mut sessions,
    )
    .expect("seed tool result");
    drop(sessions);
    // A trailing plain node keeps the tool result inside the shadowed
    // region (the selection retains the newest surface node).
    {
        let mut sessions = host.sessions.lock().expect("host session lock");
        session_dispatch(
            fr_wire::services::session_persistence::METHOD_SESSION_APPEND,
            serde_json::json!({
                "id": "s1", "type": "user/message",
                "data": {
                    "role": "user",
                    "id": "usr-trailer",
                    "content": [{ "type": "text", "text": "after" }],
                    "source": { "kind": "user" },
                },
                "surfaceOp": "append",
            })
            .to_string()
            .as_bytes(),
            &mut sessions,
        )
        .expect("seed trailer");
    }

    let failure =
        br#"{"sessionId":"s1","failure":{"message":"window","code":"CONTEXT_WINDOW_EXCEEDED"}}"#;
    let (status, reply) = drive(&mut state, EV_REQUEST_ERROR, failure);
    assert_eq!(status, STATUS_OK);
    assert_eq!(reply, RETRY_CHAIN_VALUE, "the prune progress rules a retry");

    let types = event_types(&host);
    assert!(
        types.contains(&"compaction/prune".to_owned()),
        "the shadow price lands: {types:?}"
    );
    // The replacement rides the shadow-priced surfaceOp replace with
    // exactly the pruned event's seq cited (the decision's landing
    // shape).
    let sessions = host.sessions.lock().expect("host session lock");
    let session = sessions
        .store()
        .get(&fr_wire::ids::SessionId::new("s1"))
        .expect("live session");
    let original = session
        .events()
        .iter()
        .find(|event| event.event_type() == "tool/result")
        .expect("the pruned tool result")
        .seq;
    let replace = session
        .events()
        .iter()
        .rev()
        .find(|event| event.event_type() == "tool/result" && event.surface_op.is_some())
        .expect("the replace lands");
    assert!(
        matches!(replace.surface_op, Some(fr_wire::SurfaceOp::Replace(_))),
        "the replacement is a surface replace: {:?}",
        replace.surface_op
    );
    assert_eq!(
        replace.source_event_seqs.as_deref().expect("cited"),
        &[original],
        "the replacement cites exactly the pruned seq"
    );
    drop(sessions);
    state.join_relay();
}

/// The summary-error recovery decodes the chain value: the identity
/// echo means no listener answered (recover false), and the
/// dispatched payload pins (session, source seqs, coded error, and
/// the provider failure facts the offload consumer reads).
#[test]
fn summary_error_payload_pins_and_identity_means_no_recovery() {
    let (_sessions_root, mut state, host) = harness("recover", vec![], true);
    // A failing capture inside the transaction routes the failure
    // through the recovery hook: the identity echo answers false,
    // and the dispatched summary-error payload pins.
    host.agent_fails.store(true, Ordering::Release);
    let _ = drive(
        &mut state,
        EV_PRE_STEP,
        br#"{"sessionId":"s1","messages":[],"turn":1,"step":1}"#,
    );
    let log = host.dispatch_log.lock().expect("dispatch log").clone();
    assert_eq!(log.len(), 1, "one summary-error crossing");
    assert_eq!(log[0].0, "compaction/summary-error");
    let payload: serde_json::Value = serde_json::from_slice(&log[0].1).expect("payload json");
    assert_eq!(payload["sessionId"], "s1");
    assert_eq!(
        payload["error"]["code"],
        serde_json::Value::Null,
        "a capture failure carries no code"
    );
    // A ruled recovery re-prepares the summarizer input from the
    // current surface: the retry is a fresh begin with re-derived
    // messages (the dsh re-prepare-on-retry semantics).
    let (_sessions_root, mut state2, host2) = harness(
        "recover-reprepare",
        vec![offload_fail_batch(1), checkpoint_batch("re-prepared body")],
        true,
    );
    seed_image_user(&host2, "u-reprepare", 1);
    seed_plain_user(&host2);
    let failure =
        br#"{"sessionId":"s1","failure":{"message":"window","code":"CONTEXT_WINDOW_EXCEEDED"}}"#;
    let (status, reply) = drive(&mut state2, EV_REQUEST_ERROR, failure);
    assert_eq!(status, STATUS_OK);
    assert_eq!(reply, RETRY_CHAIN_VALUE, "the recovery rules the retry");
    let begins = host2.begin_log.lock().expect("begin log").clone();
    assert!(begins.len() >= 2, "the retry re-prepares: {}", begins.len());
    let second = serde_json::to_string(&begins[1]["request"]["messages"]).expect("json");
    assert!(
        second.contains("\"offloaded\":true"),
        "the re-prepared input reflects the current surface: {second}"
    );
    state2.join_relay();
    state.join_relay();
}

/// The spill harness: the standard seed plus the cap, the temp
/// spill root, and a disabled sweep (the sweep runs on its own
/// tests).
fn spill_harness(name: &str) -> (TempRoot, TempRoot, Box<ShellState>, Arc<TestHost>) {
    let root = temp_root(name);
    let gate = serde_json::json!({
            "auto": false,
            // The cap sits between the reserved notice (the temp
            // locator lengthens it) and the 104-token content.
            "max-inline-tokens": 90,
            "spill-root": root.display().to_string(),
            "cleanup-period-days": 0,
    });
    let (sessions_root, state, host) = harness_with_config(name, Vec::new(), &gate);
    (root, sessions_root, state, host)
}

/// Builds the harness over an explicit config gate.
fn harness_with_config(
    name: &str,
    llm_batches: Vec<serde_json::Value>,
    gate: &serde_json::Value,
) -> (TempRoot, Box<ShellState>, Arc<TestHost>) {
    let mut vocabulary = EventVocabulary::core();
    vocabulary
        .declare(&[
            "compaction/start".to_owned(),
            "compaction/summary".to_owned(),
            "compaction/end".to_owned(),
            "compaction/prune".to_owned(),
            "image/offload".to_owned(),
        ])
        .expect("compaction vocabulary declares");
    let sessions_root = temp_root(name);
    let mut sessions = {
        let clock: Arc<dyn Fn() -> i64 + Send + Sync> = Arc::new(|| 1_000);
        let warn: Arc<dyn Fn(String) + Send + Sync> = Arc::new(|_| {});
        SessionService::new(&sessions_root, vocabulary, clock, warn).expect("service")
    };
    session_dispatch(
        fr_wire::services::session_persistence::METHOD_SESSION_CREATE,
        br#"{"id":"s1","meta":{"cwd":"/repo"}}"#,
        &mut sessions,
    )
    .expect("create");
    session_dispatch(
        fr_wire::services::session_persistence::METHOD_SESSION_APPEND,
        br#"{"id":"s1","type":"request/header","data":{"header":{"config":{"provider":"deepseek","model":"m1","maxTokens":1024}},"reason":"initial"}}"#,
        &mut sessions,
    )
    .expect("seed header");
    let host = Arc::new(TestHost {
        sessions: Mutex::new(sessions),
        llm_batches: Mutex::new(llm_batches),
        agent_route: Mutex::new(Some((Some("deepseek".to_owned()), Some("m1".to_owned())))),
        agent_fails: AtomicBool::new(false),
        dispatch_log: Mutex::new(Vec::new()),
        begin_log: Mutex::new(Vec::new()),
        grants: Mutex::new(Vec::new()),
        tools_calls: Mutex::new(Vec::new()),
        estimates: Mutex::new(std::collections::HashMap::new()),
        window: Mutex::new(None),
        agent_busy: AtomicBool::new(false),
        no_context_window: AtomicBool::new(false),
        end_fails: AtomicBool::new(false),
        cancel_at_entry: AtomicBool::new(false),
        cancel_on_first_drain: AtomicBool::new(false),
        flush_log: Mutex::new(Vec::new()),
        flush_fails: AtomicBool::new(false),
        llm_aborts: Mutex::new(Vec::new()),
        declared: Mutex::new(Vec::new()),
    });
    let exports = HostExports {
        grant: host_grant,
        dispatch: host_dispatch,
        host_handle: Arc::into_raw(Arc::clone(&host)).cast::<c_void>().cast_mut(),
        require: host_require,
        emit: host_emit,
        realm_spawn: fr_wire::vtable::realm_stubs::spawn,
        realm_retire: fr_wire::vtable::realm_stubs::retire,
        realm_require: fr_wire::vtable::realm_stubs::require,
        ..fr_wire::vtable::inert_host_exports()
    };
    let config = resolve_config(gate).expect("harness config resolves");
    let state = Box::new(ShellState::assembled(super::HostLink::new(exports), config));
    (sessions_root, state, host)
}

/// The oversized plain-text dispatch-stage result the spill arms
/// consume.
fn oversized_result() -> serde_json::Value {
    serde_json::json!({
        "kind": "success",
        "content": [{ "type": "text", "text": "a".repeat(400) }],
        "additionalContexts": [],
    })
}

/// Serves the two spill legs through the public dispatch face.
fn spill_frame(
    state: &mut ShellState,
    method: u32,
    frame: &serde_json::Value,
) -> serde_json::Value {
    let reply = super::dispatch(method, frame.to_string().as_bytes(), state).expect("spill frame");
    serde_json::from_slice(&reply).expect("spill reply")
}

/// Drives one post-execute enter/exit conversation over an
/// oversized accepted result (the spill arms' transport).
fn spill_post_execute_round(
    state: &mut ShellState,
    token: u64,
    call: &serde_json::Value,
) -> serde_json::Value {
    let enter = serde_json::json!({
        "stage": "post-execute",
        "leg": "enter",
        "token": token,
        "call": call,
        "result": oversized_result(),
    });
    let reply = spill_frame(
        state,
        fr_wire::services::compaction::METHOD_SPILL_POST_EXECUTE,
        &enter,
    );
    assert_eq!(reply["kind"], "delegate");
    spill_frame(
        state,
        fr_wire::services::compaction::METHOD_SPILL_POST_EXECUTE,
        &serde_json::json!({
            "stage": "post-execute",
            "leg": "exit",
            "token": token,
            "decision": { "kind": "accept", "additionalContexts": [] },
        }),
    )
}

/// The post-execute arm bounds an over-cap accepted result: the
/// decision composes the bounded copy and the artifact lands in the
/// configured root.
#[test]
fn spill_post_execute_bounds_the_accepted_result() {
    let (root, _sessions_root, mut state, _host) = spill_harness("spill-post");
    let enter = serde_json::json!({
        "stage": "post-execute",
        "leg": "enter",
        "token": 5,
        "call": { "callId": "c1", "name": "huge_read", "agent": "s1" },
        "result": oversized_result(),
    });
    let reply = spill_frame(
        &mut state,
        fr_wire::services::compaction::METHOD_SPILL_POST_EXECUTE,
        &enter,
    );
    assert_eq!(reply["kind"], "delegate", "the listener calls next first");

    let exit = serde_json::json!({
        "stage": "post-execute",
        "leg": "exit",
        "token": 5,
        "decision": { "kind": "accept", "additionalContexts": [] },
    });
    let reply = spill_frame(
        &mut state,
        fr_wire::services::compaction::METHOD_SPILL_POST_EXECUTE,
        &exit,
    );
    assert_eq!(reply["kind"], "final");
    let decision = &reply["decision"];
    assert_eq!(decision["kind"], "accept");
    let content = decision["content"].as_array().expect("content");
    let inline = content
        .iter()
        .filter_map(|block| block.get("text").and_then(serde_json::Value::as_str))
        .collect::<Vec<_>>()
        .join("");
    assert!(inline.contains(crate::spill_policy::GAP_TEXT), "{inline}");
    assert!(
        inline.contains("Full formatted result stored at: "),
        "the locator rides the footer: {inline}"
    );
    // The artifact landed under the configured root with the full
    // text and the dsh retrieval hint.
    let session_dirs: Vec<_> = std::fs::read_dir(&root)
        .expect("root reads")
        .filter_map(std::result::Result::ok)
        .collect();
    assert_eq!(session_dirs.len(), 1, "one session directory");
    // The artifact holds the FULL text verbatim, and the footer pins
    // the whole dsh skeleton with the real locator and counts.
    let artifact = std::fs::read_dir(session_dirs[0].path())
        .expect("dir reads")
        .next()
        .expect("one entry")
        .expect("entry reads")
        .path();
    let full = std::fs::read_to_string(&artifact).expect("artifact reads");
    assert_eq!(full, "a".repeat(400), "the full text spills");
    let head = inline
        .find(crate::spill_policy::GAP_TEXT)
        .expect("the gap splits the ends");
    let after_gap = &inline[head + crate::spill_policy::GAP_TEXT.len()..];
    let tail = after_gap
        .find("\n\n(Omitted")
        .expect("the footer follows the tail");
    let omitted = 400 - head - tail;
    assert_eq!(
        &inline[head + crate::spill_policy::GAP_TEXT.len() + tail + 2..],
        format!(
            "(Omitted {omitted} bytes. Full formatted result stored at: {}. \
             Use read with offset/limit, or grep this path to search within it.)",
            artifact.display()
        ),
        "the footer pins the dsh skeleton with the real locator"
    );
    // The read tool never spills (the read->spill->read loop) and a
    // text-only PTC subcall rides the dispatch-log path untouched.
    let reply = spill_post_execute_round(
        &mut state,
        21,
        &serde_json::json!({ "callId": "c-read", "name": "read", "agent": "s1" }),
    );
    assert_eq!(
        reply["decision"],
        serde_json::json!({ "kind": "accept", "additionalContexts": [] }),
        "the read result stays inline"
    );
    let reply = spill_post_execute_round(
        &mut state,
        22,
        &serde_json::json!({ "callId": "c-ptc", "name": "huge_read", "agent": "s1", "parent": 1 }),
    );
    assert_eq!(
        reply["decision"]["content"],
        serde_json::Value::Null,
        "the text-only PTC parent is untouched"
    );
}

/// A bound refusal keeps the inline content verbatim: the decision
/// rides the original blocks, nothing saves, and the warning
/// skeleton composes the dsh template.
#[test]
fn spill_refusal_keeps_the_inline_content() {
    let root = temp_root("spill-refusal");
    let gate = serde_json::json!({
        "auto": false,
        "max-inline-tokens": 6,
        "spill-root": root.display().to_string(),
        "cleanup-period-days": 0,
    });
    let (_sessions_root, mut state, _host) =
        harness_with_config("spill-refusal", Vec::new(), &gate);
    let enter = serde_json::json!({
        "stage": "post-execute", "leg": "enter", "token": 5,
        "call": { "callId": "c1", "name": "huge_read", "agent": "s1" },
        "result": oversized_result(),
    });
    let reply = spill_frame(
        &mut state,
        fr_wire::services::compaction::METHOD_SPILL_POST_EXECUTE,
        &enter,
    );
    assert_eq!(reply["kind"], "delegate");
    let exit = serde_json::json!({
        "stage": "post-execute", "leg": "exit", "token": 5,
        "decision": { "kind": "accept", "additionalContexts": [] },
    });
    let reply = spill_frame(
        &mut state,
        fr_wire::services::compaction::METHOD_SPILL_POST_EXECUTE,
        &exit,
    );
    assert_eq!(reply["kind"], "final");
    assert_eq!(
        reply["decision"],
        serde_json::json!({ "kind": "accept", "additionalContexts": [] }),
        "the untouched decision keeps the inline result verbatim"
    );
    // The save precedes the notice refusal (the dsh order): the full
    // text still landed on disk; the inline copy stays verbatim.
    let session_dir = std::fs::read_dir(&root)
        .expect("root reads")
        .next()
        .expect("one session directory")
        .expect("entry reads")
        .path();
    let artifact = std::fs::read_dir(&session_dir)
        .expect("dir reads")
        .next()
        .expect("one entry")
        .expect("entry reads")
        .path();
    assert_eq!(
        std::fs::read_to_string(&artifact).expect("artifact reads"),
        "a".repeat(400),
        "the save landed before the refusal (the dsh order)"
    );
    // The warning skeleton pins (the serve catch-all composes it).
    assert_eq!(
        super::spill_failure_notice("boom"),
        "spill-policy: boom; keeping the inline content"
    );
}

/// The post-execute gates pass the untouched decision through: the
/// read tool, value replacements, blocks, and text-only PTC parents.
#[test]
fn spill_post_execute_gates_pass_through() {
    let (_root, _sessions_root, mut state, _host) = spill_harness("spill-gates");
    let run = |state: &mut ShellState,
               token: u64,
               call: serde_json::Value,
               decision: serde_json::Value| {
        let enter = serde_json::json!({
            "stage": "post-execute",
            "leg": "enter",
            "token": token,
            "call": call,
            "result": oversized_result(),
        });
        let reply = spill_frame(
            state,
            fr_wire::services::compaction::METHOD_SPILL_POST_EXECUTE,
            &enter,
        );
        assert_eq!(reply["kind"], "delegate");
        spill_frame(
            state,
            fr_wire::services::compaction::METHOD_SPILL_POST_EXECUTE,
            &serde_json::json!({
                "stage": "post-execute",
                "leg": "exit",
                "token": token,
                "decision": decision,
            }),
        )
    };
    // The read tool never spills (the read->spill->read loop).
    let reply = run(
        &mut state,
        1,
        serde_json::json!({ "callId": "c1", "name": "read", "agent": "s1" }),
        serde_json::json!({ "kind": "accept", "additionalContexts": [] }),
    );
    assert_eq!(
        reply["decision"],
        serde_json::json!({ "kind": "accept", "additionalContexts": [] })
    );
    // A block decision passes untouched.
    let reply = run(
        &mut state,
        2,
        serde_json::json!({ "callId": "c1", "name": "huge_read", "agent": "s1" }),
        serde_json::json!({ "kind": "block", "feedback": [{ "type": "text", "text": "no" }], "additionalContexts": [] }),
    );
    assert_eq!(reply["decision"]["kind"], "block");
    // A value replacement passes untouched.
    let reply = run(
        &mut state,
        3,
        serde_json::json!({ "callId": "c1", "name": "huge_read", "agent": "s1" }),
        serde_json::json!({ "kind": "accept", "value": "replaced", "additionalContexts": [] }),
    );
    assert_eq!(reply["decision"]["value"], "replaced");
    // A text-only PTC parent rides the dispatch-log path.
    let reply = run(
        &mut state,
        4,
        serde_json::json!({ "callId": "c1", "name": "huge_read", "agent": "s1", "parent": "t1" }),
        serde_json::json!({ "kind": "accept", "additionalContexts": [] }),
    );
    assert_eq!(reply["decision"]["content"], serde_json::Value::Null);
}

/// The dispatch-log arm bounds only the logged copy: text bounds,
/// non-text declines, and within-cap logs stay untouched.
#[test]
fn spill_dispatch_log_bounds_only_the_log_copy() {
    let (_root, _sessions_root, mut state, _host) = spill_harness("spill-log");
    let enter = serde_json::json!({
        "stage": "dispatch-log",
        "leg": "enter",
        "token": 7,
        "dispatch": {
            "exec": { "callId": "parent-1", "name": "run_code", "agent": "s1" },
            "subCallId": "parent-1:ptc:1",
            "name": "huge_read",
            "isError": false,
            "content": oversized_result()["content"],
        },
    });
    let reply = spill_frame(
        &mut state,
        fr_wire::services::compaction::METHOD_SPILL_DISPATCH_LOG,
        &enter,
    );
    assert_eq!(reply["kind"], "delegate");
    let exit = serde_json::json!({
        "stage": "dispatch-log",
        "leg": "exit",
        "token": 7,
        "content": [{ "type": "text", "text": "a".repeat(400) }],
    });
    let reply = spill_frame(
        &mut state,
        fr_wire::services::compaction::METHOD_SPILL_DISPATCH_LOG,
        &exit,
    );
    assert_eq!(reply["kind"], "final");
    let logged = reply["content"].as_array().expect("content");
    let text = logged
        .iter()
        .filter_map(|block| block.get("text").and_then(serde_json::Value::as_str))
        .collect::<Vec<_>>()
        .join("");
    assert!(
        text.contains("Full formatted result stored at: "),
        "the logged copy carries the locator: {text}"
    );
    assert!(text.chars().count() < 400, "the copy is bounded: {text}");

    // Non-text content declines and rides through verbatim.
    let enter = serde_json::json!({
        "stage": "dispatch-log",
        "leg": "enter",
        "token": 8,
        "dispatch": {
            "exec": { "callId": "parent-1", "name": "run_code", "agent": "s1" },
            "subCallId": "parent-1:ptc:2",
            "name": "mixed",
            "isError": false,
            "content": [{ "type": "reasoning", "text": "why" }],
        },
    });
    let reply = spill_frame(
        &mut state,
        fr_wire::services::compaction::METHOD_SPILL_DISPATCH_LOG,
        &enter,
    );
    assert_eq!(reply["kind"], "delegate");
    let exit = serde_json::json!({
        "stage": "dispatch-log",
        "leg": "exit",
        "token": 8,
        "content": [{ "type": "reasoning", "text": "why" }],
    });
    let reply = spill_frame(
        &mut state,
        fr_wire::services::compaction::METHOD_SPILL_DISPATCH_LOG,
        &exit,
    );
    assert_eq!(
        reply["content"],
        serde_json::json!([{ "type": "reasoning", "text": "why" }]),
        "the flatten declines"
    );
}

/// The two spill arms are separate `tools` listeners, so fr-tools'
/// per-endpoint token counters both start at 1: the same token can be
/// in flight on both arms at once. The parked facts must stay paired
/// per arm — otherwise one arm's exit consumes the other arm's facts
/// (misattributed spill artifact + a refused exit on the loser).
#[test]
fn spill_arms_pair_their_own_conversations_on_a_shared_token() {
    let (root, _sessions_root, mut state, _host) = spill_harness("spill-arm-pairing");
    // Both arms' first conversation: token 1 on each counter.
    let post_enter = serde_json::json!({
        "stage": "post-execute",
        "leg": "enter",
        "token": 1,
        "call": { "callId": "post-call", "name": "huge_read", "agent": "post-session" },
        "result": oversized_result(),
    });
    let log_enter = serde_json::json!({
        "stage": "dispatch-log",
        "leg": "enter",
        "token": 1,
        "dispatch": {
            "exec": { "callId": "log-call", "name": "run_code", "agent": "log-session", "parent": 1 },
            "subCallId": "log-sub-call",
            "name": "huge_read",
            "isError": false,
            "content": oversized_result()["content"],
        },
    });
    let reply = spill_frame(
        &mut state,
        fr_wire::services::compaction::METHOD_SPILL_POST_EXECUTE,
        &post_enter,
    );
    assert_eq!(reply["kind"], "delegate");
    let reply = spill_frame(
        &mut state,
        fr_wire::services::compaction::METHOD_SPILL_DISPATCH_LOG,
        &log_enter,
    );
    assert_eq!(reply["kind"], "delegate");

    // Both exits must find their own enter leg.
    let reply = spill_frame(
        &mut state,
        fr_wire::services::compaction::METHOD_SPILL_POST_EXECUTE,
        &serde_json::json!({
            "stage": "post-execute",
            "leg": "exit",
            "token": 1,
            "decision": { "kind": "accept", "additionalContexts": [] },
        }),
    );
    assert_eq!(reply["kind"], "final");
    let reply = spill_frame(
        &mut state,
        fr_wire::services::compaction::METHOD_SPILL_DISPATCH_LOG,
        &serde_json::json!({
            "stage": "dispatch-log",
            "leg": "exit",
            "token": 1,
            "content": [{ "type": "text", "text": "a".repeat(400) }],
        }),
    );
    assert_eq!(reply["kind"], "final");

    // Each artifact landed under its own arm's session directory.
    let dirs: Vec<_> = std::fs::read_dir(&root)
        .expect("root reads")
        .filter_map(std::result::Result::ok)
        .collect();
    assert_eq!(dirs.len(), 2, "one directory per owning session");
    let post_dir = crate::spill_local::session_dir(&root, "post-session");
    let log_dir = crate::spill_local::session_dir(&root, "log-session");
    assert!(post_dir.is_dir(), "the post-execute artifact owner");
    assert!(log_dir.is_dir(), "the dispatch-log artifact owner");
}

/// The spill-store face persists through the local backend and
/// answers the dsh `SpillRef` wire shape.
#[test]
fn spill_store_face_saves_and_answers_the_reference() {
    let (root, _sessions_root, mut state, _host) = spill_harness("spill-store-face");
    let reply = super::dispatch(
        fr_wire::services::spill_store::METHOD_SAVE_TEXT,
        br#"{"owner":{"sessionId":"s1"},"source":{"kind":"tool","toolName":"grep","callId":"c9","label":"result"},"suggestedName":"grep.txt","content":"hello spill"}"#,
        &mut state,
    )
    .expect("saves");
    let reference: serde_json::Value = serde_json::from_slice(&reply).expect("json");
    assert_eq!(reference["bytes"], 11);
    assert_eq!(
        reference["retrievalHint"],
        "Use read with offset/limit, or grep this path to search within it."
    );
    let locator = reference["locator"].as_str().expect("locator");
    assert!(
        locator.starts_with(root.display().to_string().as_str()),
        "{locator}"
    );
    let saved = std::fs::read_to_string(locator).expect("the artifact reads back");
    assert_eq!(saved, "hello spill");
}

/// The activation declares the four compaction event types (D21): a log
/// carrying `compaction/*` must read back, so the session vocabulary gate
/// must know them. Without the declare, a stored compaction event makes
/// the whole session unreadable.
#[test]
fn activation_declares_the_compaction_event_types() {
    let (_sessions_root, _state, host) = harness("declare-events", Vec::new(), false);
    let link = super::HostLink::new(HostExports {
        grant: host_grant,
        dispatch: host_dispatch,
        host_handle: Arc::into_raw(Arc::clone(&host)).cast::<c_void>().cast_mut(),
        require: host_require,
        emit: host_emit,
        realm_spawn: fr_wire::vtable::realm_stubs::spawn,
        realm_retire: fr_wire::vtable::realm_stubs::retire,
        realm_require: fr_wire::vtable::realm_stubs::require,
        ..fr_wire::vtable::inert_host_exports()
    });
    super::declare_events(&link).expect("the declaration lands");
    let declared = host.declared.lock().expect("declared lock").clone();
    for expected in [
        "compaction/start",
        "compaction/summary",
        "compaction/end",
        "compaction/prune",
    ] {
        assert!(
            declared.iter().any(|name| name == expected),
            "the activation declares {expected} (got {declared:?})"
        );
    }
}

/// The endpoint registration: the grants plus the two tools calls in
/// the dsh order, gated on the configured cap.
#[test]
fn spill_endpoints_register_into_the_tools_face() {
    let (_root, _sessions_root, mut state, host) = spill_harness("spill-register");
    state.wire_spill_services().expect("registers");
    let grants = host.grants.lock().expect("grants").clone();
    assert_eq!(
        grants,
        vec![
            ("builtin-tools".to_owned(), "spill-store".to_owned()),
            ("tools".to_owned(), "compaction".to_owned()),
        ],
        "the search spill face and the tools callback face are both authorized"
    );
    let calls = host.tools_calls.lock().expect("tools").clone();
    assert_eq!(calls.len(), 2);
    assert_eq!(calls[0]["stage"], "post-execute");
    assert_eq!(calls[0]["endpoint"]["service"], "compaction");
    assert_eq!(
        calls[0]["endpoint"]["method"],
        fr_wire::services::compaction::METHOD_SPILL_POST_EXECUTE
    );
    assert_eq!(calls[1]["stage"], "dispatch-log");
    assert_eq!(
        calls[1]["endpoint"]["method"],
        fr_wire::services::compaction::METHOD_SPILL_DISPATCH_LOG
    );

    // The policy omitted: registration is a no-op (the dsh apply's
    // early return).
    let inert_gate = serde_json::json!({ "auto": false, "cleanup-period-days": 0 });
    let (_sessions_root, mut inert, inert_host) =
        harness_with_config("spill-inert", Vec::new(), &inert_gate);
    inert.wire_spill_services().expect("no-op");
    assert!(inert_host.tools_calls.lock().expect("tools").is_empty());
    assert_eq!(
        inert_host.grants.lock().expect("grants").as_slice(),
        [("builtin-tools".to_owned(), "spill-store".to_owned())],
        "the spill-store grant is independent of the inline cap"
    );
}

/// The shipped descriptor pins the two provided services, the five
/// injected faces, and the four listened events.
#[test]
fn descriptor_pins_provide_inject_and_listen() {
    let parsed: serde_json::Value = serde_json::from_slice(super::DESCRIPTOR).expect("json");
    assert_eq!(parsed["name"], super::PLUGIN_NAME);
    assert_eq!(parsed["version"], env!("CARGO_PKG_VERSION"));
    assert_eq!(
        parsed["provide"],
        serde_json::json!(["compaction", "spill-store"])
    );
    assert_eq!(
        parsed["inject"],
        serde_json::json!([
            "llm",
            "token-meter",
            "session-persistence",
            "agent",
            "tools"
        ])
    );
    assert_eq!(
        parsed["listen"],
        serde_json::json!({
            "agent/pre-step": 1,
            "agent/status": 2,
            "session/event-assistant": 3,
            "agent/request-error": 4,
            "session/disposed": 5,
        })
    );
}

/// The startup sweep thread joins at teardown and the disabled
/// sweep spawns nothing (the join discipline).
#[test]
fn the_startup_sweep_joins_at_teardown() {
    let root = temp_root("spill-sweep");
    let sweep_gate = serde_json::json!({
        "auto": false,
        "spill-root": root.display().to_string(),
        "cleanup-period-days": 1,
    });
    let (_sessions_root, mut state, _host) =
        harness_with_config("spill-sweep", Vec::new(), &sweep_gate);
    state.join_threads();
    // A second join is a no-op (the handle is taken).
    state.join_threads();
    // The disabled sweep: nothing to join, the call still converges.
    let off_gate = serde_json::json!({ "auto": false, "cleanup-period-days": 0 });
    let (_sessions_root, mut inert, _host) =
        harness_with_config("spill-sweep-off", Vec::new(), &off_gate);
    inert.join_threads();
}

/// The full multimodal path rides the wire: the routed header picks
/// the pricing face, the access pair renders the readonly path into
/// the artifact, and the footer counts the omitted image.
#[test]
fn spill_images_price_and_render_through_the_wire() {
    let (root, _sessions_root, mut state, _host) = spill_harness("spill-image-wire");
    let image = serde_json::json!({
        "type": "image",
        "attachment": {
            "attachmentId": "sha256:shot",
            "mediaType": "image/png",
            "bytes": 8,
            "width": 4,
            "height": 3,
        },
    });
    let enter = serde_json::json!({
        "stage": "post-execute",
        "leg": "enter",
        "token": 9,
        "call": { "callId": "c-img", "name": "shot", "agent": "s1" },
        "result": { "kind": "success", "content": [image], "additionalContexts": [] },
    });
    let reply = spill_frame(
        &mut state,
        fr_wire::services::compaction::METHOD_SPILL_POST_EXECUTE,
        &enter,
    );
    assert_eq!(reply["kind"], "delegate", "the listener defers first");
    let exit = serde_json::json!({
        "stage": "post-execute",
        "leg": "exit",
        "token": 9,
        "decision": { "kind": "accept", "additionalContexts": [] },
    });
    let reply = spill_frame(
        &mut state,
        fr_wire::services::compaction::METHOD_SPILL_POST_EXECUTE,
        &exit,
    );
    assert_eq!(reply["kind"], "final");
    let decision = &reply["decision"];
    let content = decision["content"].as_array().expect("content");
    let inline = content
        .iter()
        .filter_map(|block| block.get("text").and_then(serde_json::Value::as_str))
        .collect::<Vec<_>>()
        .join("");
    // The rendered image line rides the artifact, not the inline copy.
    let first_entry = |dir: &std::path::Path| -> std::path::PathBuf {
        dir.read_dir()
            .expect("dir reads")
            .next()
            .expect("one entry")
            .expect("entry reads")
            .path()
    };
    let artifact = first_entry(&first_entry(&root));
    let full = std::fs::read_to_string(artifact).expect("artifact reads");
    let expected = "[Image: \"/host/shot.png\"; \"image/png\"; 4x3.";
    assert!(
        full.contains(expected),
        "the artifact renders the execution-world path: {full}"
    );
    assert!(
        inline.contains("Omitted 1 images."),
        "the whole image is omitted: {inline}"
    );
}

const MANUAL_COMPACT_NOW: u32 = fr_wire::services::compaction::METHOD_COMPACT_NOW;

/// Closes the fixture's open turn (the dsh manual face runs between
/// turns; the open-turn entry assertion is the busy class).
fn close_turn(host: &TestHost) {
    let mut sessions = host.sessions.lock().expect("host session lock");
    session_dispatch(
        fr_wire::services::session_persistence::METHOD_SESSION_APPEND,
        serde_json::json!({
            "id": "s1", "type": "turn/end",
            "data": { "turn": 1, "reason": { "kind": "completed" } },
        })
        .to_string()
        .as_bytes(),
        &mut sessions,
    )
    .expect("close turn");
}

fn compact_now(
    state: &mut ShellState,
    body: &serde_json::Value,
) -> Result<serde_json::Value, String> {
    super::dispatch(MANUAL_COMPACT_NOW, body.to_string().as_bytes(), state)
        .map(|bytes| serde_json::from_slice(&bytes).expect("compact-now reply decodes"))
}

/// Parses the classified failure document out of the failed-status
/// detail (the llmError face precedent).
fn manual_error(detail: &str) -> serde_json::Value {
    let value: serde_json::Value =
        serde_json::from_str(detail).expect("the failure detail is the document");
    value["manualCompactionError"].clone()
}

/// The successful arm pins the full wire shape (the dsh
/// `CompactionResult`, field for field), the standalone bracket, the
/// durability flush, and the window convergence.
#[test]
fn manual_compaction_lands_the_full_face() {
    let (_sessions_root, mut state, host) = harness(
        "compact-now-success",
        vec![checkpoint_batch("a summary that frames small")],
        false,
    );
    close_turn(&host);
    let reply = compact_now(
        &mut state,
        &serde_json::json!({ "sessionId": "s1", "sourceCommandId": "cmd-1" }),
    )
    .expect("manual compaction lands");
    let result = &reply["result"];
    assert!(result["compactionId"].is_string());
    assert_eq!(result["sourceCommandId"], "cmd-1");
    assert!(result["startSeq"].is_u64());
    assert!(result["summarySeq"].is_u64());
    assert!(result["endSeq"].is_u64());
    assert_eq!(
        result["shadowedSeqs"].as_array().expect("seqs").len(),
        3,
        "the selection keeps the newest surface node (the dsh retain-0 walk)"
    );
    assert_eq!(result["shadowedTokenCount"], 180_000);
    assert!(result["shadowedRange"]["start"].is_u64());
    assert!(result["shadowedRange"]["end"].is_u64());
    let summary = result["summary"].as_array().expect("summary blocks");
    assert!(
        summary
            .iter()
            .any(|block| block["text"].as_str().is_some_and(|text| !text.is_empty()))
    );
    // The standalone bracket rode the log: start → summary → the
    // replacement user/message → end, in one contiguous run.
    let types = event_types(&host);
    let start_idx = types
        .iter()
        .position(|kind| kind == "compaction/start")
        .expect("start event");
    assert_eq!(
        &types[start_idx..start_idx + 4],
        [
            "compaction/start",
            "compaction/summary",
            "user/message",
            "compaction/end"
        ]
    );
    // The durability flush ran inside the transaction; the window
    // converged (closed and ended) before the reply resolved.
    assert_eq!(
        host.flush_log.lock().expect("flush lock").as_slice(),
        ["s1"]
    );
    assert!(host.window.lock().expect("window lock").is_none());
    assert!(
        host.llm_aborts.lock().expect("aborts lock").is_empty(),
        "a successful run never aborts the generation"
    );
    // The presentation text composes from the served counts (the
    // dsh `Compacted ${n} history items (~${m} tokens).` template).
    assert_eq!(
        crate::command_face::success_text(
            result["shadowedSeqs"].as_array().expect("seqs").len() as u64,
            result["shadowedTokenCount"].as_u64().expect("tokens"),
        ),
        "Compacted 3 history items (~180000 tokens)."
    );
    // The busy admission re-rules under a running agent (the idle
    // gate rides the agent face, not a shell flag).
    host.agent_busy.store(true, Ordering::Release);
    let error = compact_now(&mut state, &serde_json::json!({ "sessionId": "s1" }))
        .expect_err("busy refusal");
    let failure = manual_error(&error);
    assert_eq!(failure["code"], "busy");
    assert_eq!(
        failure["message"],
        "manual compaction requires an idle agent with no waking queued work"
    );
    host.agent_busy.store(false, Ordering::Release);
    // The exhausted surface resolves null (the presentation falls to
    // the no-history text).
    let (_sessions_root, mut state2, host2) =
        harness_seeded("compact-now-success-null", Vec::new(), false, 0);
    let reply = compact_now(&mut state2, &serde_json::json!({ "sessionId": "s1" }))
        .expect("the null outcome is a success");
    assert!(
        reply["result"].is_null(),
        "no useful range resolves null: {reply}"
    );
    assert_eq!(
        crate::command_face::NO_COMPACTABLE,
        "No compactable history yet."
    );
    assert!(host2.window.lock().expect("window lock").is_none());
}

#[test]
fn manual_compaction_reports_busy_verbatim() {
    let (_sessions_root, mut state, host) = harness("compact-now-busy", Vec::new(), false);
    host.agent_busy.store(true, Ordering::Release);
    let error = compact_now(&mut state, &serde_json::json!({ "sessionId": "s1" }))
        .expect_err("busy refusal");
    let failure = manual_error(&error);
    assert_eq!(failure["code"], "busy");
    assert_eq!(
        failure["message"],
        "manual compaction requires an idle agent with no waking queued work"
    );
    assert!(host.window.lock().expect("window lock").is_none());
    assert!(host.flush_log.lock().expect("flush lock").is_empty());
}

#[test]
fn manual_compaction_reports_no_compactable_history() {
    let (_sessions_root, mut state, host) =
        harness_seeded("compact-now-null", Vec::new(), false, 0);
    let reply = compact_now(&mut state, &serde_json::json!({ "sessionId": "s1" }))
        .expect("the null outcome is a success");
    assert!(
        reply["result"].is_null(),
        "no useful range resolves null: {reply}"
    );
    assert!(
        host.flush_log.lock().expect("flush lock").is_empty(),
        "the null outcome never flushes"
    );
    assert!(host.window.lock().expect("window lock").is_none());
}

/// The window's close obligation is structural, not a call-site
/// ordering fact: the explicit `close` and the guard's `Drop` both
/// end the window on the loop face. The dsh `runMaintenance` `finally`
/// is the reference; the Drop leg covers any future early return or
/// unwind between BEGIN and the explicit close.
#[test]
fn the_window_guard_closes_on_close_and_on_drop() {
    let (_sessions_root, _state, host) = harness("compact-now-guard", Vec::new(), false);
    let link = super::HostLink::new(HostExports {
        grant: host_grant,
        dispatch: host_dispatch,
        host_handle: Arc::into_raw(Arc::clone(&host)).cast::<c_void>().cast_mut(),
        require: host_require,
        emit: host_emit,
        realm_spawn: fr_wire::vtable::realm_stubs::spawn,
        realm_retire: fr_wire::vtable::realm_stubs::retire,
        realm_require: fr_wire::vtable::realm_stubs::require,
        ..fr_wire::vtable::inert_host_exports()
    });
    // The explicit close (the normal path) ends the window.
    let token = maintenance_begin(&link, "s1").expect("the window opens");
    assert!(host.window.lock().expect("window lock").is_some());
    WindowGuard::open(&link, "s1".to_owned(), token)
        .close()
        .expect("the explicit close lands");
    assert!(
        host.window.lock().expect("window lock").is_none(),
        "the explicit close ends the window"
    );
    // The Drop leg (the unwind / early-return path) ends it too.
    let token = maintenance_begin(&link, "s1").expect("the window reopens");
    assert!(host.window.lock().expect("window lock").is_some());
    drop(WindowGuard::open(&link, "s1".to_owned(), token));
    assert!(
        host.window.lock().expect("window lock").is_none(),
        "dropping the guard ends the window"
    );
    // A fresh BEGIN succeeds afterwards, which is the actual damage
    // the leak caused: the loop answers busy until the window closes.
    maintenance_begin(&link, "s1").expect("the admission is free again");
}

/// A window-close refusal lands after the transaction settled, so it
/// must not replace the committed result with a close error: the
/// caller still reads the compaction result, and the refusal only
/// reaches the warn sink (P2-6).
#[test]
fn a_window_close_refusal_preserves_the_committed_result() {
    let (_sessions_root, mut state, host) = harness(
        "compact-now-close-fails",
        vec![checkpoint_batch("a summary that frames small")],
        false,
    );
    close_turn(&host);
    host.end_fails.store(true, Ordering::Release);
    let reply = compact_now(&mut state, &serde_json::json!({ "sessionId": "s1" }))
        .expect("the settled transaction answers despite the close refusal");
    assert!(
        reply["result"]["compactionId"].is_string(),
        "the committed summary survives: {reply}"
    );
    // The transaction still landed its bracket; the close is the only
    // leg the scripted loop refused.
    assert!(
        event_types(&host)
            .iter()
            .any(|kind| kind == "compaction/end")
    );
}

/// The classified failure keeps its own code: a close refusal on the
/// failure path is reported to the warn sink only, so the real
/// classification (here the busy admission) is never shadowed by
/// "maintenance window close failed" (P2-6).
#[test]
fn a_window_close_refusal_never_shadows_the_failure_class() {
    let (_sessions_root, mut state, host) = harness("compact-now-close-fails-busy", vec![], false);
    host.end_fails.store(true, Ordering::Release);
    host.agent_busy.store(true, Ordering::Release);
    let error = compact_now(&mut state, &serde_json::json!({ "sessionId": "s1" }))
        .expect_err("busy refusal");
    let failure = manual_error(&error);
    assert_eq!(failure["code"], "busy");
    assert_eq!(
        failure["message"],
        "manual compaction requires an idle agent with no waking queued work"
    );
}

/// A cancel landing mid-summarization aborts the generation, the
/// aborted finish closes the bracket as a failure, and the final
/// poll classifies the whole attempt cancelled (the dsh catch's
/// `agentSignal.aborted` arbitration).
#[test]
fn manual_compaction_cancelled_mid_summary_maps_to_cancelled() {
    let (_sessions_root, mut state, host) = harness(
        "compact-now-cancel-mid",
        vec![
            serde_json::json!({
                "generationId": "g1",
                "chunks": [{ "type": "text-delta", "index": 0, "text": "half" }],
                "done": false,
            }),
            serde_json::json!({
                "generationId": "g1",
                "chunks": [{ "type": "finish", "reason": { "kind": "aborted",
                    "failure": { "message": "cancelled by caller", "code": "ABORTED" } } }],
                "done": true,
            }),
        ],
        false,
    );
    host.cancel_on_first_drain.store(true, Ordering::Release);
    close_turn(&host);
    let replacements_before = event_types(&host)
        .iter()
        .filter(|kind| kind.as_str() == "user/message")
        .count();
    let error = compact_now(&mut state, &serde_json::json!({ "sessionId": "s1" }))
        .expect_err("the cancelled attempt");
    let failure = manual_error(&error);
    assert_eq!(failure["code"], "cancelled");
    assert_eq!(failure["message"], "manual compaction was cancelled");
    // The abort face fired exactly once; the failed close left the
    // paired bracket without a replacement.
    assert_eq!(host.llm_aborts.lock().expect("aborts lock").len(), 1);
    let types = event_types(&host);
    assert!(types.contains(&"compaction/start".to_owned()));
    assert!(types.contains(&"compaction/end".to_owned()));
    let replacements_after = types
        .iter()
        .filter(|kind| kind.as_str() == "user/message")
        .count();
    assert_eq!(
        replacements_after, replacements_before,
        "no replacement checkpoint landed: {types:?}"
    );
    assert_eq!(
        host.flush_log.lock().expect("flush lock").as_slice(),
        ["s1"],
        "every closed bracket flushes (the dsh `closed && flush` ordering); \
         the flush outcome stays shadowed by the failure classification"
    );
    assert!(host.window.lock().expect("window lock").is_none());
}

#[test]
fn manual_compaction_cancelled_before_work_skips_the_transaction() {
    let (_sessions_root, mut state, host) = harness("compact-now-cancel-entry", Vec::new(), false);
    host.cancel_at_entry.store(true, Ordering::Release);
    let error = compact_now(&mut state, &serde_json::json!({ "sessionId": "s1" }))
        .expect_err("the entry-cancelled attempt");
    let failure = manual_error(&error);
    assert_eq!(failure["code"], "cancelled");
    assert_eq!(failure["message"], "manual compaction was cancelled");
    let types = event_types(&host);
    assert!(
        !types.contains(&"compaction/start".to_owned()),
        "no transaction started: {types:?}"
    );
    assert!(
        host.begin_log.lock().expect("begin lock").is_empty(),
        "no summarization ran"
    );
    assert!(host.window.lock().expect("window lock").is_none());
}

#[test]
fn manual_compaction_persistence_failure_classifies() {
    let (_sessions_root, mut state, host) = harness(
        "compact-now-persistence",
        vec![checkpoint_batch("a summary that frames small")],
        false,
    );
    host.flush_fails.store(true, Ordering::Release);
    close_turn(&host);
    let error = compact_now(&mut state, &serde_json::json!({ "sessionId": "s1" }))
        .expect_err("the flush refusal");
    let failure = manual_error(&error);
    assert_eq!(failure["code"], "persistence");
    assert_eq!(
        failure["message"],
        "manual compaction durability checkpoint failed"
    );
    // The bracket itself committed durably; only the checkpoint
    // failed (the dsh persistence classification).
    let types = event_types(&host);
    assert!(types.contains(&"compaction/end".to_owned()));
    assert!(types.contains(&"user/message".to_owned()));
}

#[test]
fn manual_compaction_summary_failure_classifies() {
    let (_sessions_root, mut state, host) =
        harness("compact-now-summary", vec![checkpoint_batch("   ")], false);
    close_turn(&host);
    let replacements_before = event_types(&host)
        .iter()
        .filter(|kind| kind.as_str() == "user/message")
        .count();
    let error = compact_now(&mut state, &serde_json::json!({ "sessionId": "s1" }))
        .expect_err("the empty summary");
    let failure = manual_error(&error);
    assert_eq!(failure["code"], "summary");
    assert_eq!(
        failure["message"],
        "manual compaction could not produce a smaller summary"
    );
    let types = event_types(&host);
    let replacements_after = types
        .iter()
        .filter(|kind| kind.as_str() == "user/message")
        .count();
    assert_eq!(
        replacements_after, replacements_before,
        "no replacement checkpoint landed: {types:?}"
    );
}

#[test]
fn compact_now_rejects_malformed_payload() {
    let (_sessions_root, mut state, _host) = harness("compact-now-bad", Vec::new(), false);
    let error = super::dispatch(MANUAL_COMPACT_NOW, br#"{"session_id": 42}"#, &mut state)
        .expect_err("malformed payload");
    assert!(
        error.contains("compact-now payload is invalid"),
        "the transport refusal names the face: {error}"
    );
}
