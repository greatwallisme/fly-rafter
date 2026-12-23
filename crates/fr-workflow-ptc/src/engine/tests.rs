// Rust guideline compliant 2026-12-23
//! Workflow engine unit tests.

use super::run::{finalize, job_outcome, send_ptc_cancel};
use super::*;
use fr_workflow::WorkflowStopReason;

fn test_engine() -> Arc<Engine> {
    Arc::new(Engine::new(
        ResolvedConfig::from(RowConfig::default()),
        Outbound::new(fr_wire::vtable::inert_host_exports()),
    ))
}

fn test_run(id: &str) -> Run {
    Run {
        id: id.to_owned(),
        info: json!({
            "id": id,
            "meta": {"name": "flow", "description": "test flow"},
        }),
        meta: WorkflowMeta {
            name: "flow".to_owned(),
            description: "test flow".to_owned(),
            when_to_use: None,
            phases: None,
        },
        body: "return 1".to_owned(),
        args: Some(json!({"items": [1, 2]})),
        parent: "parent-1".to_owned(),
        provider: "spawn".to_owned(),
        limits: WorkerLimits {
            max_concurrent_agents: 2,
            max_total_agents: 10,
            max_items_per_call: 32,
            sync_timeout_ms: 5_000,
        },
        policy_mode: "workspace-write".to_owned(),
        policy_workspace_root: "/ws".to_owned(),
        policy_session_id: Some("parent-1".to_owned()),
        program_format: "function-body".to_owned(),
        sandbox_mode: Some("workspace-write".to_owned()),
        cwd: Mutex::new(None),
        cancel_reason: Mutex::new(None),
        cancelled: AtomicBool::new(false),
        ptc_run_id: Mutex::new(None),
        ptc_cancel_sent: AtomicBool::new(false),
        ptc_cancel_reported: AtomicBool::new(false),
        children: Mutex::new(BTreeMap::new()),
        calls: Mutex::new(BTreeMap::new()),
        retired_children: Mutex::new(Vec::new()),
        attempts: Mutex::new(BTreeMap::new()),
        paused: Mutex::new(false),
        pause_cv: Condvar::new(),
        progress_gate: Mutex::new(()),
        pending_progress: Mutex::new(Vec::new()),
        live_agents: Mutex::new(BTreeMap::new()),
        started: AtomicU64::new(0),
        record: None,
        background: None,
        callbacks: Mutex::new(CallbackGate::default()),
        callbacks_idle: Condvar::new(),
        release_on_settle: AtomicBool::new(false),
        outcome: Mutex::new(None),
    }
}

#[test]
fn early_dispose_releases_the_run_when_it_finally_settles() {
    let engine = test_engine();
    let run = Arc::new(test_run("run-early"));
    engine
        .runs
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .insert("run-early".to_owned(), Arc::clone(&run));
    engine
        .dispose_run(&json!({"runId": "run-early"}))
        .expect("early dispose");
    assert!(
        engine
            .runs
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .contains_key("run-early"),
        "a running run stays addressable until it settles"
    );
    finalize(
        &engine,
        &run,
        WorkflowResult {
            value: Value::Null,
            stop_reason: WorkflowStopReason::Cancelled,
            error: Some("workflow run cancelled: workflow disposed".to_owned()),
            agents_started: 0,
        },
    );
    assert!(
        engine
            .runs
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .is_empty(),
        "the early dispose request releases the run after settlement"
    );
}

#[test]
fn start_rejects_closed_and_malformed_requests_before_outbound_calls() {
    let engine = test_engine();
    assert!(
        engine
            .start(&json!({"script": "return 1", "meta": {"name": "a", "description": "b"}}))
            .unwrap_err()
            .starts_with("workflow script does not parse:")
    );
    // The inert host refuses the ptcRuntime parse call, which proves the
    // request crossed the early validation ladder; the closed arm and
    // shape/meta refusals stay synchronous.
    let closed = test_engine();
    closed.closed.store(true, Ordering::Release);
    assert_eq!(
        closed
            .start(&json!({"script": "return 1", "meta": {"name": "a", "description": "b"}}))
            .unwrap_err(),
        "workflow engine is closing"
    );
    assert_eq!(
        engine.start(&json!({})).unwrap_err(),
        "workflow script must be a string"
    );
    assert!(
        engine
            .start(&json!({"script": "return 1", "meta": {"name": ""}}))
            .unwrap_err()
            .contains("meta.name must be a non-empty string")
    );
    assert_eq!(
        engine
            .start(&json!({
                "script": "export const meta = {}",
                "meta": {"name": "a", "description": "b"},
                "parent": "p",
            }))
            .unwrap_err(),
        "workflow meta rides the `meta` request field, not the script: remove the `export const meta = {...}` statement from the body"
    );
}

#[test]
fn describe_reports_provider_and_cap() {
    let engine = test_engine();
    let reply: Value = serde_json::from_slice(
        &engine
            .serve(workflow_wire::METHOD_DESCRIBE, &[])
            .expect("describe"),
    )
    .expect("json");
    assert_eq!(reply["service"], "workflowEngine");
    assert_eq!(reply["provider"], "spawn");
    assert_eq!(reply["maxTotalAgents"], 1_000);
}

#[test]
fn guest_begin_and_progress_expose_state_and_validate_events() {
    let engine = test_engine();
    let run = Arc::new(test_run("run-1"));
    engine
        .runs
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .insert("run-1".to_owned(), Arc::clone(&run));
    let init = engine
        .guest_begin(&json!({"runTag": "run-1", "args": {}}))
        .expect("begin");
    assert_eq!(init["meta"]["name"], "flow");
    assert_eq!(init["body"], "return 1");
    assert_eq!(init["args"], json!({"items": [1, 2]}));
    assert_eq!(init["limits"]["maxTotalAgents"], 10);
    engine
            .guest_progress(&json!({
                "runTag": "run-1",
                "args": [
                    {"type": "phase", "title": "Scan"},
                    {"type": "log", "message": "working"},
                    {"type": "agent-start", "info": {"seq": 1, "label": "one", "childId": "c1"}},
                    {"type": "agent-end", "info": {"seq": 1, "label": "one", "childId": "c1", "outcome": "completed"}},
                ],
            }))
            .expect("progress");
    assert!(
        run.live_agents
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .is_empty()
    );
    assert_eq!(
        engine
            .guest_progress(&json!({"runTag": "run-1", "args": [{"type": "bogus"}]}))
            .unwrap_err(),
        "invalid workflow progress event"
    );
}

#[test]
fn cancel_uses_first_reason_and_dispose_removes_settled_runs() {
    let engine = test_engine();
    let run = Arc::new(test_run("run-1"));
    engine
        .runs
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .insert("run-1".to_owned(), run);
    engine
        .cancel(&json!({"runId": "run-1", "reason": "first"}))
        .expect("cancel");
    engine
        .cancel(&json!({"runId": "run-2"}))
        .expect("unknown cancel is idempotent");
    {
        let run = engine
            .runs
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .get("run-1")
            .cloned()
            .expect("run");
        assert_eq!(run.cancel_reason().as_deref(), Some("first"));
        assert!(run.is_cancelled());
        *run.outcome
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = Some(WorkflowResult {
            value: Value::Null,
            stop_reason: WorkflowStopReason::Cancelled,
            error: Some("workflow run cancelled: first".to_owned()),
            agents_started: 0,
        });
    }
    engine
        .dispose_run(&json!({"runId": "run-1"}))
        .expect("dispose");
    engine
        .dispose_run(&json!({"runId": "run-1"}))
        .expect("idempotent dispose");
    assert!(
        engine
            .runs
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .is_empty()
    );
}

#[test]
fn record_append_failure_disables_further_records() {
    let engine = test_engine();
    let mut run = test_run("run-1");
    run.record = Some(RecordState {
        session_id: "parent-1".to_owned(),
        enabled: AtomicBool::new(true),
    });
    run.append_record(&engine, workflow_wire::RECORD_RUN_START, &json!({}));
    assert!(
        !run.record
            .as_ref()
            .expect("record")
            .enabled
            .load(Ordering::Acquire)
    );
}

#[test]
fn cancellation_wins_over_runtime_errors() {
    let engine = test_engine();
    let run = Arc::new(test_run("run-cancelled"));
    cancel_run(&engine, &run, "stop requested");
    drive(&engine, &run);
    let outcome = run
        .outcome
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .clone()
        .expect("drive settles the run");
    assert_eq!(outcome.stop_reason, WorkflowStopReason::Cancelled);
    assert_eq!(
        outcome.error.as_deref(),
        Some("workflow run cancelled: stop requested")
    );
}

#[test]
fn finalize_waits_for_inflight_guest_callbacks_and_rejects_new_ones() {
    let engine = test_engine();
    let run = Arc::new(test_run("run-callbacks"));
    let guard = run.enter_callback().expect("callback admitted");
    let worker_engine = Arc::clone(&engine);
    let worker_run = Arc::clone(&run);
    let worker = std::thread::spawn(move || {
        finalize(
            &worker_engine,
            &worker_run,
            WorkflowResult {
                value: json!("ok"),
                stop_reason: WorkflowStopReason::Completed,
                error: None,
                agents_started: 0,
            },
        );
    });
    while !run.is_settling() {
        std::thread::yield_now();
    }
    assert!(
        run.outcome
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .is_none(),
        "finalize waits for the admitted callback"
    );
    assert!(
        run.enter_callback().is_err(),
        "new guest callbacks are rejected during settling"
    );
    drop(guard);
    worker.join().expect("finalize worker joins");
    assert!(
        run.outcome
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .is_some(),
        "finalize completes after the callback returns"
    );
}

#[test]
fn guest_dispose_failure_is_contained_and_removes_child() {
    let engine = test_engine();
    let run = Arc::new(test_run("run-dispose"));
    run.children
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .insert(7, "child-1".to_owned());
    engine
        .runs
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .insert("run-dispose".to_owned(), Arc::clone(&run));
    let reply = engine
        .guest_dispose_child(&json!({"runTag": "run-dispose", "args": {"callId": 7}}))
        .expect("child dispose failure is logged, not propagated");
    assert_eq!(reply, Value::Null);
    assert!(
        run.children
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .is_empty()
    );
}

#[test]
fn failed_ptc_cancel_is_retried_on_the_next_loop() {
    let engine = test_engine();
    let run = test_run("run-cancel-retry");
    send_ptc_cancel(&engine, &run, "ptc-1", "stop");
    assert!(
        !run.ptc_cancel_sent.load(Ordering::Acquire),
        "a failed cancel stays eligible for retry"
    );
    assert!(
        run.ptc_cancel_reported.load(Ordering::Acquire),
        "the failure is reported once"
    );
    send_ptc_cancel(&engine, &run, "ptc-1", "stop");
    assert!(!run.ptc_cancel_sent.load(Ordering::Acquire));
}

#[test]
fn job_outcomes_map_the_three_stop_reasons() {
    let completed = WorkflowResult {
        value: json!({"ok": true}),
        stop_reason: WorkflowStopReason::Completed,
        error: None,
        agents_started: 1,
    };
    let outcome = job_outcome(&completed, "flow", 50_000);
    assert_eq!(outcome["status"], json!("completed"));
    assert_eq!(outcome["detail"], json!("1 agent"));
    assert!(
        outcome["result"]
            .as_str()
            .unwrap()
            .contains("workflow \"flow\" completed (1 agent)")
    );
    let cancelled = WorkflowResult {
        value: Value::Null,
        stop_reason: WorkflowStopReason::Cancelled,
        error: Some("why".to_owned()),
        agents_started: 0,
    };
    assert_eq!(
        job_outcome(&cancelled, "flow", 50_000),
        json!({"status":"killed"})
    );
    let failed = WorkflowResult {
        value: Value::Null,
        stop_reason: WorkflowStopReason::Error,
        error: Some("boom".to_owned()),
        agents_started: 0,
    };
    assert_eq!(
        job_outcome(&failed, "flow", 50_000),
        json!({"status":"failed","detail":"boom"})
    );
}

fn insert_run(engine: &Arc<Engine>, run: &Arc<Run>) {
    engine
        .runs
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .insert(run.id.clone(), Arc::clone(run));
}

#[test]
fn pause_resume_toggles_state_and_refuses_settled_runs() {
    let engine = test_engine();
    let run = Arc::new(test_run("run-pause"));
    insert_run(&engine, &run);
    let paused = engine
        .pause_run(&json!({"runId": "run-pause"}))
        .expect("pause");
    assert_eq!(paused, json!({"paused": true}));
    assert!(run.is_paused());
    let resumed = engine
        .resume_run(&json!({"runId": "run-pause"}))
        .expect("resume");
    assert_eq!(resumed, json!({"paused": false}));
    assert!(!run.is_paused());
    run.callbacks
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .settling = true;
    assert_eq!(
        engine
            .pause_run(&json!({"runId": "run-pause"}))
            .unwrap_err(),
        "workflow run has settled"
    );
}

#[test]
fn pause_parks_start_child_and_cancel_wakes_the_waiter() {
    let engine = test_engine();
    let run = Arc::new(test_run("run-park"));
    run.set_paused(true);
    *run.cwd
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner) = Some("/ws".to_owned());
    insert_run(&engine, &run);
    let worker_engine = Arc::clone(&engine);
    let (tx, rx) = std::sync::mpsc::channel();
    let worker = std::thread::spawn(move || {
        let outcome = worker_engine.guest_start_child(&json!({
            "runTag": "run-park",
            "args": {"prompt": "hello"},
        }));
        let _ = tx.send(outcome.is_err());
    });
    let mut entered = false;
    for _ in 0..10_000 {
        if run
            .callbacks
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .active
            > 0
        {
            entered = true;
            break;
        }
        std::thread::yield_now();
    }
    assert!(entered, "the guest callback enters before parking");
    assert!(
        rx.try_recv().is_err(),
        "paused start-child waits instead of failing or running"
    );
    engine
        .cancel(&json!({"runId": "run-park", "reason": "operator stop"}))
        .expect("cancel");
    assert!(
        rx.recv_timeout(std::time::Duration::from_secs(2))
            .expect("wake")
    );
    worker.join().expect("worker joins");
    assert!(run.is_cancelled());
}

#[test]
fn restart_and_stop_validate_pause_and_sequence_against_the_call_table() {
    let engine = test_engine();
    let run = Arc::new(test_run("run-control"));
    run.calls
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .insert(
            1,
            AgentCall {
                label: "flow child 1".to_owned(),
                child_id: "child-1".to_owned(),
                start_request: json!({"parentId": "parent-1", "prompt": [], "cwd": "/ws"}),
                seq: Some(1),
                attempt: 1,
                result_delivered: false,
                stopped: false,
            },
        );
    insert_run(&engine, &run);
    run.set_paused(true);
    assert_eq!(
        engine
            .restart_agent(&json!({"runId": "run-control", "seq": 1}))
            .unwrap_err(),
        "workflow run is paused; resume before restarting an agent"
    );
    run.set_paused(false);
    assert_eq!(
        engine
            .restart_agent(&json!({"runId": "run-control", "seq": 9}))
            .unwrap_err(),
        "workflow agent #9 is not active"
    );
    assert_eq!(
        engine
            .stop_agent(&json!({"runId": "run-control", "seq": 9}))
            .unwrap_err(),
        "workflow agent #9 is not active"
    );
}

#[test]
fn progress_validation_matches_host_messages() {
    assert_eq!(
        validate_progress(&json!(null)).err().unwrap(),
        "workflow binding requires an object"
    );
    assert_eq!(
        validate_progress(&json!({"type":"unknown"})).err().unwrap(),
        "invalid workflow progress event"
    );
    assert_eq!(
        validate_progress(&json!({"type":"agent-start","info":{"seq":0}}))
            .err()
            .unwrap(),
        "workflow agent sequence must be a positive integer"
    );
    assert_eq!(
        validate_progress(
            &json!({"type":"agent-end","info":{"seq":1,"label":"x","childId":"c","outcome":"bad"}})
        )
        .err()
        .unwrap(),
        "invalid workflow agent outcome"
    );
}

#[test]
fn settlement_wakes_a_paused_start_child_waiter() {
    let engine = test_engine();
    let run = Arc::new(test_run("run-paused-settle"));
    run.set_paused(true);
    *run.cwd
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner) = Some("/ws".to_owned());
    insert_run(&engine, &run);
    let worker_engine = Arc::clone(&engine);
    let (tx, rx) = std::sync::mpsc::channel();
    let worker = std::thread::spawn(move || {
        let reply = worker_engine.guest_start_child(&json!({
            "runTag": "run-paused-settle",
            "args": {"prompt": "hello"},
        }));
        let _ = tx.send(reply.is_err());
    });
    let mut entered = false;
    for _ in 0..10_000 {
        if run
            .callbacks
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .active
            > 0
        {
            entered = true;
            break;
        }
        std::thread::yield_now();
    }
    assert!(entered, "the guest callback enters before parking");
    let finalizer = {
        let engine = Arc::clone(&engine);
        let run = Arc::clone(&run);
        std::thread::spawn(move || {
            finalize(
                &engine,
                &run,
                WorkflowResult {
                    value: Value::Null,
                    stop_reason: WorkflowStopReason::Cancelled,
                    error: Some("workflow run cancelled".to_owned()),
                    agents_started: 0,
                },
            );
        })
    };
    while !run.is_settling() {
        std::thread::yield_now();
    }
    assert!(
        rx.recv_timeout(std::time::Duration::from_secs(2))
            .expect("wake on settlement"),
        "the parked callback returns an error"
    );
    worker.join().expect("worker joins");
    finalizer.join().expect("finalizer joins");
    assert!(
        run.outcome
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .is_some()
    );
}

#[test]
fn resume_applies_buffered_progress_and_caps_the_pending_buffer() {
    let engine = test_engine();
    let run = Arc::new(test_run("run-paused-progress"));
    engine
        .runs
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .insert("run-paused-progress".to_owned(), Arc::clone(&run));
    engine
        .pause_run(&json!({"runId": "run-paused-progress"}))
        .expect("pause");
    engine
        .guest_progress(&json!({
            "runTag": "run-paused-progress",
            "args": [
                {"type": "phase", "title": "First"},
                {"type": "agent-start", "info": {"seq": 1, "label": "one", "childId": "c1"}},
            ],
        }))
        .expect("buffered progress");
    assert_eq!(
        run.pending_progress
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .len(),
        2
    );
    assert!(
        run.live_agents
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .is_empty()
    );
    engine
        .resume_run(&json!({"runId": "run-paused-progress"}))
        .expect("resume");
    assert!(
        run.pending_progress
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .is_empty()
    );
    assert!(
        run.live_agents
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .contains_key(&1)
    );
    engine
        .pause_run(&json!({"runId": "run-paused-progress"}))
        .expect("pause again");
    let logs: Vec<Value> = (0..(MAX_PENDING_PROGRESS_EVENTS + 128))
        .map(|_| json!({"type": "log", "message": "x"}))
        .collect();
    engine
        .guest_progress(&json!({"runTag": "run-paused-progress", "args": logs}))
        .expect("capped progress");
    assert!(
        run.pending_progress
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .len()
            <= MAX_PENDING_PROGRESS_EVENTS
    );
}

#[derive(Debug, Default)]
struct RestartHost {
    calls: Mutex<Vec<u32>>,
}

unsafe extern "C" fn restart_require(
    host: *mut std::ffi::c_void,
    service: *const u8,
    service_len: usize,
    method: u32,
    _in_data: *const u8,
    _in_len: usize,
    out: *mut u8,
    cap: usize,
    out_len: *mut usize,
) -> i32 {
    // SAFETY: the host handle points at the RestartHost owned by the test.
    let host = unsafe { &*host.cast::<RestartHost>() };
    // SAFETY: the caller supplies a valid service-name slice.
    let service =
        String::from_utf8_lossy(unsafe { fr_host_link::read_host_slice(service, service_len) })
            .into_owned();
    host.calls.lock().expect("calls").push(method);
    let (status, body) = if service == "subagents" && method == 1 {
        (
            dougong_abi::STATUS_OK,
            br#"{"childId":"child-new"}"#.to_vec(),
        )
    } else if service == "subagents" && (method == 2 || method == 24) {
        (
            dougong_abi::STATUS_FAILED,
            br#"{"message":"fake refusal"}"#.to_vec(),
        )
    } else {
        (dougong_abi::STATUS_OK, b"{}".to_vec())
    };
    if body.len() > cap {
        return dougong_abi::STATUS_CAPACITY;
    }
    // SAFETY: the out buffer is caller-owned and cap-sized.
    unsafe {
        std::ptr::copy_nonoverlapping(body.as_ptr(), out, body.len());
        *out_len = body.len();
    }
    status
}

#[test]
fn restart_failure_retires_the_new_child_for_settlement_cleanup() {
    let host = Box::new(RestartHost::default());
    let mut exports = fr_wire::vtable::inert_host_exports();
    exports.host_handle = Box::into_raw(host).cast();
    exports.require = restart_require;
    let engine = Arc::new(Engine::new(
        ResolvedConfig::from(RowConfig::default()),
        Outbound::new(exports),
    ));
    let run = Arc::new(test_run("run-restart-failure"));
    run.calls
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .insert(
            1,
            AgentCall {
                label: "flow child 1".to_owned(),
                child_id: "child-1".to_owned(),
                start_request: json!({"parentId": "parent-1", "prompt": [], "cwd": "/ws"}),
                seq: Some(1),
                attempt: 1,
                result_delivered: false,
                stopped: false,
            },
        );
    insert_run(&engine, &run);
    let error = engine
        .restart_agent(&json!({"runId": "run-restart-failure", "seq": 1}))
        .expect_err("interrupt failure propagates");
    assert!(error.contains("fake refusal"), "{error}");
    assert_eq!(
        run.calls
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .get(&1)
            .map(|call| call.child_id.as_str()),
        Some("child-1"),
        "the original child stays assigned after a failed restart"
    );
    assert_eq!(
        run.retired_children
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .as_slice(),
        ["child-new"],
        "the failed-cleanup child is tracked for finalize"
    );
    finalize(
        &engine,
        &run,
        WorkflowResult {
            value: Value::Null,
            stop_reason: WorkflowStopReason::Cancelled,
            error: Some("workflow run cancelled".to_owned()),
            agents_started: 1,
        },
    );
    assert!(
        run.retired_children
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .is_empty(),
        "finalize drains the retired-child list"
    );
}
