use super::{
    Args, Ask, AskKind, BusEvent, CommandReply, CompletionHints, CompletionReply, DESCRIPTOR,
    ExitOutput, FRAME, HostLink, INTERACTION_METHOD_APPROVAL, INTERACTION_METHOD_QUESTION,
    INTERACTION_WAIT_SLICE, LOCAL_COMMANDS, ShellState, UiCore, WorkerReply, adopt_session,
    apply_tui_mode, apply_worker_reply, attach_path, attach_terminal, base64_encode, clear_session,
    close_terminal, coalesce_bus, collect_project_paths, command_completion_items,
    command_completion_items_with_hints, completion_hints, create_session_with_preset,
    create_terminal, cycle_preset, decode_event, decorate_command_descriptions, effort_picker,
    export_session, fetch_changes_total, fetch_jobs_list, fetch_schedule_snapshot,
    fetch_terminal_count, file_completion_items, fold_bus_pop, fork_picker, fork_session,
    frame_spacing, interrupt_subagent, interrupt_turn, kill_job_with_session, lifecycle_rows,
    lifecycle_subscribe, local_command_row, map_poll_event, message_preview_lines, model_picker,
    open_files_picker, open_job_follow, open_session_preview, open_subagent_preview, open_terminal,
    parse_args, parse_utc_instant_ms, path_completion_items, permission_catalog,
    persist_tui_setting, poll_job_follow, poll_terminal, preset_roster, queue_notice, queue_picker,
    read_default_model, read_file_preview, refresh_after_mode_switch, rename_session,
    rename_session_for, rename_terminal, resolve_alternate_screen,
    resolve_autocomplete_max_visible, resolve_default_agent_preset, resolve_editor_padding_x,
    resolve_exit_output, resolve_exit_transcript, resolve_output_pad, resolve_show_hardware_cursor,
    resolve_show_reasoning, resolve_terminal_scrollback, resolve_theme, restore_queue,
    restore_queue_item, resume_picker, run_changes, run_config, run_files_command,
    run_jobs_command, run_key, schedule_notice, schedule_picker, select_agent_preset, select_model,
    send_subagent_message, send_terminal_deposit, serve_interaction, session_references,
    set_session_archive, set_session_pin, setup, show_changes_diff, show_changes_summary,
    show_config_namespace, show_mcp, show_plugins, status_notice, store_credential, submit_prompt,
    switch_session, sync_queue_from_inbox, teardown, terminal_picker, tree_picker,
    user_content_blocks,
};
use crate::bus::Pop;
use crate::details::{CommandDisposition, settle_command_line};
use crate::export::export_path_segment;
use crate::keys::{ApprovalChoice, KeyAction};
use crate::model::{
    Block, CompletionKind, CompletionQuery, JobOutputPreview, JobRow, Level, Model, QueueMode,
};
use crate::theme::Theme;
use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use dougong_abi::HostExports;
use fr_wire::content::RawObject;
use fr_wire::event::{SessionEvent, SessionEventData, ToolCallData, UnknownEventData};
use fr_wire::ids::{SessionSeq, ToolCallId};
use serde_json::{Value, json};
use std::collections::VecDeque;
use std::sync::Mutex;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::channel;

#[test]
fn frame_spacing_bounds_expensive_frames_and_keeps_normal_ones_at_budget() {
    assert_eq!(
        frame_spacing(std::time::Duration::from_millis(1)),
        FRAME,
        "a cheap frame keeps the normal 100ms stream budget"
    );
    assert_eq!(
        frame_spacing(std::time::Duration::from_millis(20)),
        std::time::Duration::from_millis(300),
        "an expensive frame gets fifteen times its cost as quiet time"
    );
    assert_eq!(
        frame_spacing(std::time::Duration::from_millis(200)),
        std::time::Duration::from_millis(500),
        "the repaint gap is capped at 500ms so output keeps refreshing"
    );
}

#[test]
fn descriptor_declares_the_entry_and_interaction_faces() {
    let parsed: Value = serde_json::from_slice(DESCRIPTOR).expect("descriptor json");
    assert_eq!(parsed["name"], serde_json::json!("fr-tui"));
    assert_eq!(
        parsed["provide"],
        serde_json::json!(["tui-startup", "tui-interaction"])
    );
    assert_eq!(parsed["listen"]["agent/status"], serde_json::json!(1));
    assert_eq!(parsed["listen"]["command/executed"], serde_json::json!(7));
    assert_eq!(parsed["listen"]["subagent/start"], serde_json::json!(9));
    assert_eq!(parsed["listen"]["subagent/end"], serde_json::json!(10));
    // The preset registry is a descriptor static inject: the create
    // arm's resolve and the `/preset` face both require it (the
    // assembler parks this activation until the registry commits).
    assert!(
        parsed["inject"]
            .as_array()
            .is_some_and(|rows| rows.iter().any(|row| row == "agentPresets")),
        "the TUI injects agentPresets"
    );
    for service in [
        "settings",
        "pluginInventory",
        "mcp-resources",
        "credentials",
        "terminals",
        "workspaceChanges",
    ] {
        assert!(
            parsed["inject"]
                .as_array()
                .is_some_and(|rows| rows.iter().any(|row| row == service)),
            "the TUI injects {service}"
        );
    }
}

#[test]
fn decodes_the_subagent_lifecycle_edges() {
    let start = decode_event(9, br#"{"id":"c1","parent":"p1","local":true}"#)
        .expect("the start edge decodes");
    assert!(
        matches!(start, BusEvent::SubagentStart(payload) if payload["id"] == serde_json::json!("c1"))
    );
    let end =
        decode_event(10, br#"{"id":"c1","stopReason":"completed"}"#).expect("the end edge decodes");
    assert!(
        matches!(end, BusEvent::SubagentEnd(payload) if payload["stopReason"] == serde_json::json!("completed"))
    );
}

#[test]
fn parses_the_tui_cli_surface() {
    let argv = [
        "task".to_owned(),
        "--session-id".to_owned(),
        "s1".to_owned(),
    ];
    assert_eq!(
        parse_args(&argv).expect("args"),
        Args {
            task: Some("task".to_owned()),
            session_id: Some("s1".to_owned()),
            help: false,
        }
    );
    parse_args(&["--bogus".to_owned()]).expect_err("unknown flag");
    parse_args(&["--session-id".to_owned(), " ".to_owned()]).expect_err("blank id");
}

/// One recorded fake host: the calls, grants, and emissions the shell
/// makes, plus a per-method script queue for the responses.
#[derive(Debug, Default)]
struct FakeLink {
    calls: Mutex<Vec<(String, u32, Value)>>,
    grants: Mutex<Vec<(String, String)>>,
    emits: Mutex<Vec<(String, Value)>>,
    scripts: Mutex<VecDeque<((String, u32), Value)>>,
    failures: Mutex<Vec<(String, u32)>>,
    failure_messages: Mutex<Vec<((String, u32), String)>>,
    tokens: AtomicU64,
}

impl FakeLink {
    fn script(&self, service: &str, method: u32, reply: Value) {
        self.scripts
            .lock()
            .expect("scripts")
            .push_back(((service.to_owned(), method), reply));
    }

    fn fail_with(&self, service: &str, method: u32, message: &str) {
        self.failure_messages
            .lock()
            .expect("failure messages")
            .push(((service.to_owned(), method), message.to_owned()));
    }

    fn calls(&self) -> Vec<(String, u32, Value)> {
        self.calls.lock().expect("calls").clone()
    }
}

fn write_reply(value: &Value, out: *mut u8, cap: usize, out_len: *mut usize) -> i32 {
    let bytes = serde_json::to_vec(value).unwrap_or_default();
    // SAFETY: the host supplied the caller-owned out buffer per the
    // export-table contract.
    if unsafe { dougong_abi::write_out(&bytes, out, cap, out_len) } {
        dougong_abi::STATUS_OK
    } else {
        dougong_abi::STATUS_CAPACITY
    }
}

fn default_reply(link: &FakeLink, service: &str, method: u32, payload: &Value) -> Value {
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

unsafe extern "C" fn fake_require(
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
        String::from_utf8_lossy(unsafe { std::slice::from_raw_parts(service, service_len) })
            .into_owned()
    };
    let payload: Value = if in_len == 0 || in_data.is_null() {
        Value::Null
    } else {
        // SAFETY: the caller passes a payload byte slice.
        serde_json::from_slice(unsafe { std::slice::from_raw_parts(in_data, in_len) })
            .unwrap_or(Value::Null)
    };
    link.calls
        .lock()
        .expect("calls")
        .push((service.clone(), method, payload.clone()));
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

unsafe extern "C" fn fake_emit(
    host: *mut std::ffi::c_void,
    event: *const u8,
    event_len: usize,
    payload: *const u8,
    payload_len: usize,
) -> i32 {
    // SAFETY: the host handle follows the export contract.
    let link = unsafe { &*host.cast::<FakeLink>() };
    // SAFETY: the event-name slice follows the export contract.
    let name = String::from_utf8_lossy(unsafe { std::slice::from_raw_parts(event, event_len) })
        .into_owned();
    // SAFETY: the payload slice follows the export contract.
    let value: Value =
        serde_json::from_slice(unsafe { std::slice::from_raw_parts(payload, payload_len) })
            .unwrap_or(Value::Null);
    link.emits.lock().expect("emits").push((name, value));
    dougong_abi::STATUS_OK
}

unsafe extern "C" fn fake_grant(
    host: *mut std::ffi::c_void,
    target: *const u8,
    target_len: usize,
    granted: *const u8,
    granted_len: usize,
) -> i32 {
    // SAFETY: the host handle follows the export contract.
    let link = unsafe { &*host.cast::<FakeLink>() };
    // SAFETY: the target-name slice follows the export contract.
    let target = String::from_utf8_lossy(unsafe { std::slice::from_raw_parts(target, target_len) })
        .into_owned();
    // SAFETY: the granted-name slice follows the export contract.
    let granted =
        String::from_utf8_lossy(unsafe { std::slice::from_raw_parts(granted, granted_len) })
            .into_owned();
    link.grants.lock().expect("grants").push((target, granted));
    dougong_abi::STATUS_OK
}

const unsafe extern "C" fn noop_dispatch(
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

fn host_exports(link: &FakeLink) -> HostExports {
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

fn key(code: KeyCode) -> KeyEvent {
    KeyEvent::new(code, KeyModifiers::NONE)
}

fn ctrl(ch: char) -> KeyEvent {
    KeyEvent::new(KeyCode::Char(ch), KeyModifiers::CONTROL)
}

fn unknown(seq: u64, type_name: &str, data: Value) -> SessionEvent {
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

#[test]
fn setup_registers_and_teardown_unregisters_the_answerers() {
    let link = FakeLink::default();
    let host = host_exports(&link);
    // SAFETY: the fake vtable stays alive for the activation.
    let handle = unsafe { setup(std::ptr::from_ref(&host), std::ptr::null(), 0) };
    assert!(!handle.is_null(), "activation commits");
    let grants = link.grants.lock().expect("grants").clone();
    assert_eq!(
        grants,
        vec![
            ("approval".to_owned(), "tui-interaction".to_owned()),
            ("user-questions".to_owned(), "tui-interaction".to_owned()),
        ]
    );
    let registers: Vec<(String, u32, Value)> = link
        .calls()
        .into_iter()
        .filter(|(service, method, _)| {
            (service == "approval" && *method == 4)
                || (service == "user-questions" && *method == 1202)
        })
        .collect();
    assert_eq!(registers.len(), 2);
    assert_eq!(
        registers[0].2["endpoint"],
        json!({"service": "tui-interaction", "method": 11})
    );
    assert_eq!(
        registers[1].2["endpoint"],
        json!({"service": "tui-interaction", "method": 12})
    );
    // SAFETY: one activation, one teardown.
    unsafe { teardown(handle) };
    let unregisters: Vec<(String, u32, Value)> = link
        .calls()
        .into_iter()
        .filter(|(service, method, _)| {
            (service == "approval" && *method == 5)
                || (service == "user-questions" && *method == 1203)
        })
        .collect();
    assert_eq!(unregisters.len(), 2);
    assert_eq!(unregisters[0].2["token"], json!(1));
    assert_eq!(unregisters[1].2["token"], json!(2));
}

#[test]
fn serve_interaction_round_trips_an_approval_answer() {
    let link = FakeLink::default();
    let state = ShellState::new(HostLink::new(host_exports(&link)));
    let mut ask_rx = state
        .ask_rx
        .lock()
        .expect("ask rx")
        .take()
        .expect("ui lane");
    let responder = std::thread::spawn(move || {
        let ask = ask_rx.blocking_recv().expect("approval ask");
        let AskKind::Approval {
            agent,
            tool,
            kind,
            call_id,
            subject,
            ..
        } = ask.kind
        else {
            panic!("approval ask kind");
        };
        assert_eq!(agent, "s1");
        assert_eq!(tool, "bash");
        assert_eq!(kind, "command");
        assert_eq!(call_id.as_deref(), Some("c1"));
        assert_eq!(subject.as_deref(), Some("cargo test"));
        ask.reply
            .send(json!({"answer": "allowed-once"}))
            .expect("reply lane");
    });
    let payload = br#"{"agent":"s1","tool_name":"bash","call_id":"c1","subject":"cargo test"}"#;
    let reply = serve_interaction(&state, INTERACTION_METHOD_APPROVAL, payload).expect("serve");
    let value: Value = serde_json::from_slice(&reply).expect("json");
    assert_eq!(value, json!({"answer": "allowed-once"}));
    responder.join().expect("responder joins");
    assert_eq!(
        link.calls(),
        Vec::new(),
        "the serve arm never requires itself"
    );
}

#[test]
fn serve_interaction_round_trips_a_question_batch() {
    let link = FakeLink::default();
    let state = ShellState::new(HostLink::new(host_exports(&link)));
    let mut ask_rx = state
        .ask_rx
        .lock()
        .expect("ask rx")
        .take()
        .expect("ui lane");
    let responder = std::thread::spawn(move || {
        let ask = ask_rx.blocking_recv().expect("question ask");
        let AskKind::Question { questions, .. } = ask.kind else {
            panic!("question ask kind");
        };
        assert_eq!(questions.len(), 1);
        assert_eq!(questions[0].id, "q1");
        assert_eq!(questions[0].options.len(), 2);
        ask.reply
            .send(json!({"answers": [{"id": "q1", "selected": ["Red"]}]}))
            .expect("reply lane");
    });
    let payload = br#"{"questions":[{"id":"q1","question":"Pick","options":[{"label":"Red"},{"label":"Blue"}]}]}"#;
    let reply = serve_interaction(&state, INTERACTION_METHOD_QUESTION, payload).expect("serve");
    let value: Value = serde_json::from_slice(&reply).expect("json");
    assert_eq!(
        value,
        json!({"answers": [{"id": "q1", "selected": ["Red"]}]})
    );
    responder.join().expect("responder joins");
}

#[test]
fn serve_interaction_delegates_when_the_ui_lane_is_closed() {
    let link = FakeLink::default();
    let state = ShellState::new(HostLink::new(host_exports(&link)));
    drop(state.ask_rx.lock().expect("ask rx").take());
    let reply = serve_interaction(&state, INTERACTION_METHOD_APPROVAL, b"{}").expect("serve");
    assert_eq!(
        serde_json::from_slice::<Value>(&reply).expect("json"),
        json!({"answer": "delegate"})
    );
    let reply = serve_interaction(&state, INTERACTION_METHOD_QUESTION, b"{}").expect("serve");
    assert_eq!(
        serde_json::from_slice::<Value>(&reply).expect("json"),
        json!({"delegate": true})
    );
}

#[test]
fn a_stopped_ui_answers_the_approval_delegate_within_a_bounded_time() {
    let link = FakeLink::default();
    let state = ShellState::new(HostLink::new(host_exports(&link)));
    // The UI lane stays open, mirroring the exit race: the ask is still
    // deliverable, but the UI loop has already left, so nobody will
    // apply it. Only the stop gate can end the wait. A short budget
    // makes the bound meaningful without sleeping out the ceiling.
    let budget = 3 * INTERACTION_WAIT_SLICE;
    state.set_interaction_budget(budget);
    state.stop.store(true, Ordering::SeqCst);
    let started = std::time::Instant::now();
    let reply = serve_interaction(&state, INTERACTION_METHOD_APPROVAL, b"{}").expect("serve");
    assert_eq!(
        serde_json::from_slice::<Value>(&reply).expect("json"),
        json!({"answer": "delegate"})
    );
    assert!(
        started.elapsed() < budget,
        "a preset stop must break the wait without parking to the budget"
    );
}

#[test]
fn a_stopped_ui_answers_the_question_delegate_within_a_bounded_time() {
    let link = FakeLink::default();
    let state = ShellState::new(HostLink::new(host_exports(&link)));
    let budget = 3 * INTERACTION_WAIT_SLICE;
    state.set_interaction_budget(budget);
    state.stop.store(true, Ordering::SeqCst);
    let started = std::time::Instant::now();
    let reply = serve_interaction(&state, INTERACTION_METHOD_QUESTION, b"{}").expect("serve");
    assert_eq!(
        serde_json::from_slice::<Value>(&reply).expect("json"),
        json!({"delegate": true})
    );
    assert!(
        started.elapsed() < budget,
        "a preset stop must break the wait without parking to the budget"
    );
}

#[test]
fn an_elapsed_wait_budget_answers_the_fail_closed_delegate() {
    let link = FakeLink::default();
    let state = ShellState::new(HostLink::new(host_exports(&link)));
    // The ask stays deliverable and the stop flag stays clear: this is
    // the wedged-UI shape, where only the budget can end the wait. A
    // short budget is injected so the proof does not sleep out the
    // production ceiling.
    let budget = 3 * INTERACTION_WAIT_SLICE;
    state.set_interaction_budget(budget);
    let ask_rx = state
        .ask_rx
        .lock()
        .expect("ask rx")
        .take()
        .expect("ui lane");
    let started = std::time::Instant::now();
    let approval =
        serve_interaction(&state, INTERACTION_METHOD_APPROVAL, b"{}").expect("approval serve");
    let question =
        serve_interaction(&state, INTERACTION_METHOD_QUESTION, b"{}").expect("question serve");
    assert_eq!(
        serde_json::from_slice::<Value>(&approval).expect("json"),
        json!({"answer": "delegate"}),
        "the budget must end the approval wait with the fail-closed answer"
    );
    assert_eq!(
        serde_json::from_slice::<Value>(&question).expect("json"),
        json!({"delegate": true}),
        "the budget must end the question wait with the fail-closed answer"
    );
    let elapsed = started.elapsed();
    assert!(
        elapsed >= 2 * INTERACTION_WAIT_SLICE,
        "the wait must actually park on the lane, not return instantly"
    );
    // Both arms park to their own budget (~600 ms each); the sum bound
    // carries one slice of scheduling slack (F1-5's per-arm shape would
    // flake under the documented load family, so the sum is the pin).
    assert!(
        elapsed < 2 * budget + INTERACTION_WAIT_SLICE,
        "the budget must end the wait near its value, not park toward infinity"
    );
    // The two asks are still queued for the (slow) UI; drain them so
    // the senders do not dangle into the next assertion.
    drop(ask_rx);
}

#[test]
fn ui_core_merges_every_source_through_the_loop_channels() {
    let mut core = UiCore::new("s1", "/work", Some("m".to_owned()), Some("p".to_owned()));
    core.apply_bus(BusEvent::Status {
        session_id: "s1".to_owned(),
        status: "running".to_owned(),
    });
    assert!(core.model.running);
    core.apply_bus(BusEvent::SessionEvent {
        session_id: "s1".to_owned(),
        event: unknown(
            1,
            "command/run",
            json!({"commandId": "c1", "name": "compact"}),
        ),
    });
    assert!(matches!(
        core.model.blocks.last(),
        Some(Block::Command { .. })
    ));
    core.apply_bus(BusEvent::SessionEvent {
        session_id: "s1".to_owned(),
        event: unknown(
            2,
            "command/done",
            json!({"commandId": "c1", "kind": "success", "text": "ok"}),
        ),
    });
    // The done text folds into the command row (the dsh command node
    // outcome), not a trailing notice.
    assert!(matches!(
        core.model.blocks.last(),
        Some(Block::Command { done: Some(notice), .. }) if notice.text == "ok"
    ));
    core.model.input = "/compact".to_owned();
    core.model.caret = 8;
    core.apply_command_reply(CommandReply {
        line: "/compact".to_owned(),
        reply: Ok(json!({"matched": true, "commandId": "c1", "result": {"kind": "success", "text": "ok"}})),
    });
    assert_eq!(core.model.input, "");
    assert_eq!(core.model.history, vec!["/compact".to_owned()]);
    core.apply_bus(BusEvent::Status {
        session_id: "s1".to_owned(),
        status: "idle".to_owned(),
    });
    assert!(!core.model.running);

    let (tx, rx) = channel();
    core.apply_ask(Ask {
        kind: AskKind::Approval {
            agent: "s1".to_owned(),
            tool: "bash".to_owned(),
            kind: "command".to_owned(),
            call_id: None,
            subject: None,
            reason: None,
        },
        reply: tx,
    });
    assert!(core.model.approval.is_some());
    assert_eq!(
        core.apply_key(key(KeyCode::Char('y')), 1_000),
        KeyAction::AnswerApproval(ApprovalChoice::AllowedOnce)
    );
    assert_eq!(
        rx.recv().expect("approval reply"),
        json!({"answer": "allowed-once"})
    );

    assert_eq!(core.apply_key(ctrl('c'), 2_000), KeyAction::ArmExit);
    assert_eq!(core.apply_key(ctrl('c'), 2_000), KeyAction::Exit(0));
    core.tick(2_001);
    assert!(core.model.exit_armed);
}

#[test]
fn approval_allowlist_short_circuits_the_modal() {
    let mut core = UiCore::new("s1", "/work", None, None);
    core.model.blocks.push(Block::Tool(crate::model::ToolCard {
        call_id: "c1".to_owned(),
        name: "bash".to_owned(),
        arguments: json!({"command": "cargo test"}).to_string(),
        created_ms: 0,
        started_ms: None,
        finished_ms: None,
        error: None,
        result: None,
        expanded: false,
    }));
    core.model.allow_session = vec!["cargo test".to_owned()];

    let (tx, rx) = channel();
    core.apply_ask(Ask {
        kind: AskKind::Approval {
            agent: "s1".to_owned(),
            tool: "bash".to_owned(),
            kind: "command".to_owned(),
            call_id: Some("c1".to_owned()),
            subject: None,
            reason: None,
        },
        reply: tx,
    });
    assert!(
        core.model.approval.is_none(),
        "no modal on an allowlist hit"
    );
    assert_eq!(rx.recv().expect("reply"), json!({"answer": "allowed-once"}));

    core.model.allow_session.clear();
    let (tx, rx) = channel();
    core.apply_ask(Ask {
        kind: AskKind::Approval {
            agent: "s1".to_owned(),
            tool: "bash".to_owned(),
            kind: "command".to_owned(),
            call_id: Some("c1".to_owned()),
            subject: None,
            reason: None,
        },
        reply: tx,
    });
    let dialog = core.model.approval.as_ref().expect("modal on a miss");
    assert_eq!(dialog.command, "cargo test");
    assert_eq!(
        core.apply_key(key(KeyCode::Char('n')), 0),
        KeyAction::AnswerApproval(ApprovalChoice::Rejected)
    );
    assert_eq!(rx.recv().expect("reply"), json!({"answer": "rejected"}));
}

#[test]
fn double_ctrl_c_within_the_window_exits_and_expiry_rearms() {
    let mut core = UiCore::new("s1", "/work", None, None);
    assert_eq!(core.apply_key(ctrl('c'), 1_000), KeyAction::ArmExit);
    assert!(core.model.exit_armed);
    core.tick(4_001);
    assert!(!core.model.exit_armed, "the three-second window lapses");
    assert_eq!(core.apply_key(ctrl('c'), 4_002), KeyAction::ArmExit);
    assert_eq!(core.apply_key(ctrl('c'), 4_003), KeyAction::Exit(0));
}

#[test]
fn subagent_preview_includes_tool_calls_results_and_compaction() {
    let events: Vec<SessionEvent> = serde_json::from_value(json!([
        {
            "seq": 1,
            "time": 0,
            "type": "tool/call",
            "data": {
                "turn": 1,
                "step": 1,
                "callId": "c1",
                "name": "bash",
                "arguments": "{\"command\":\"ls\"}"
            }
        },
        {
            "seq": 2,
            "time": 0,
            "type": "tool/result",
            "data": {
                "turn": 1,
                "step": 1,
                "message": {
                    "role": "tool",
                    "id": "r1",
                    "toolCallId": "c1",
                    "content": [{"type": "text", "text": "file-a\nfile-b"}],
                    "source": {"kind": "tool", "callId": "c1"}
                }
            }
        },
        {
            "seq": 3,
            "time": 0,
            "type": "compaction/summary",
            "data": {"summary": "compacted earlier"}
        }
    ]))
    .expect("preview fixture events");
    let lines = message_preview_lines(&events);
    let joined = lines.join("\n");
    assert!(joined.contains("tool: bash"), "{joined}");
    assert!(joined.contains("result: file-a"), "{joined}");
    assert!(joined.contains("compacted: compacted earlier"), "{joined}");
}

#[test]
fn tui_mode_switch_writes_alt_screen_sequences_and_persists() {
    let link = FakeLink::default();
    let host = HostLink::new(host_exports(&link));
    for value in ["regular", "fullscreen"] {
        link.script(
            fr_wire::services::settings::SERVICE_NAME,
            fr_wire::services::settings::METHOD_MUTATE,
            json!({"value": {"tui-mode": value}}),
        );
    }
    let mut model = Model::new("s1", "/work");
    model.tui_mode = "fullscreen".to_owned();
    let mut alternate = true;
    let mut output: Vec<u8> = Vec::new();
    apply_tui_mode(
        &host,
        &mut model,
        "regular",
        &mut alternate,
        &mut output,
        None,
    )
    .expect("switch to regular");
    assert!(!alternate);
    assert_eq!(model.tui_mode, "regular");
    let written = String::from_utf8_lossy(&output);
    assert!(
        written.contains("\x1b[?1049l"),
        "leaves the alternate screen: {written:?}"
    );
    let calls = link.calls();
    let (_, method, payload) = calls.last().expect("settings call");
    assert_eq!(*method, fr_wire::services::settings::METHOD_MUTATE);
    assert_eq!(payload["ops"][0]["path"], json!(["tui-mode"]));
    let mut output: Vec<u8> = Vec::new();
    apply_tui_mode(
        &host,
        &mut model,
        "fullscreen",
        &mut alternate,
        &mut output,
        None,
    )
    .expect("switch back");
    assert!(alternate);
    assert_eq!(model.tui_mode, "fullscreen");
    let written = String::from_utf8_lossy(&output);
    assert!(
        written.contains("\x1b[?1049h"),
        "enters the alternate screen: {written:?}"
    );
}

#[test]
fn persist_tui_setting_writes_the_tui_entry_namespace_patch() {
    let link = FakeLink::default();
    let host = HostLink::new(host_exports(&link));
    link.script(
        fr_wire::services::settings::SERVICE_NAME,
        fr_wire::services::settings::METHOD_MUTATE,
        json!({"value": {"theme": "dark"}}),
    );
    persist_tui_setting(&host, "theme", &json!("dark")).expect("saved");
    let calls = link.calls();
    let (_, method, payload) = calls.last().expect("settings call");
    assert_eq!(*method, fr_wire::services::settings::METHOD_MUTATE);
    assert_eq!(payload["ns"], json!("tui-entry"));
    assert_eq!(payload["ops"][0]["op"], json!("set"));
    assert_eq!(payload["ops"][0]["path"], json!(["theme"]));
    assert_eq!(payload["ops"][0]["value"], json!("dark"));
}

#[test]
fn submit_targets_followup_when_idle_and_steer_when_running() {
    let link = FakeLink::default();
    let host = HostLink::new(host_exports(&link));
    let mut model = Model::new("s1", "/work");
    submit_prompt(&host, &mut model, "first", true).expect("followup");
    let calls = link.calls();
    assert_eq!(calls[0].1, fr_wire::services::agent::METHOD_FOLLOWUP);
    assert_eq!(model.queue.len(), 1);
    assert_eq!(model.input, "");
    // The submitted message id is the preview row's join key.
    let sent: Value = calls[0].2.clone();
    assert_eq!(model.queue[0].id, sent["message"]["id"]);

    model.running = true;
    submit_prompt(&host, &mut model, "second", true).expect("steer");
    let calls = link.calls();
    assert_eq!(calls[1].1, fr_wire::services::agent::METHOD_STEER);
    assert_eq!(model.queue.len(), 2);
}

#[test]
fn command_results_render_once_from_the_done_event() {
    let mut core = UiCore::new("s1", "/work", None, None);
    core.model.input = "/nope".to_owned();
    core.model.caret = 5;
    // An unmatched `/name` is plain text in dsh's enter decision table
    // (`machine.ts:174-176`), so the reply hands the line back for a
    // prompt submit instead of rendering an "Unknown command" notice.
    let unmatched = core.apply_command_reply(CommandReply {
        line: "/nope".to_owned(),
        reply: Ok(json!({"matched": false})),
    });
    assert_eq!(
        unmatched.as_deref(),
        Some("/nope"),
        "an unmatched line falls through to the prompt submit"
    );
    assert!(
        core.model.blocks.is_empty(),
        "an unmatched line is not an error notice"
    );
    assert_eq!(core.model.input, "/nope", "the draft is untouched here");

    // A failed execute restores the line the forward cleared, so the
    // operator can fix and retry instead of retyping it.
    core.model.input.clear();
    core.model.caret = 0;
    let restored = core.apply_command_reply(CommandReply {
        line: "/compact".to_owned(),
        reply: Err("compaction service is unavailable".to_owned()),
    });
    assert_eq!(restored, None);
    assert_eq!(
        core.model.input, "/compact",
        "an execute failure restores the line"
    );
    assert_eq!(core.model.caret, "/compact".len());
    assert!(
        core.model.blocks.iter().any(
            |block| matches!(block, Block::Notice(notice) if notice.text.contains("unavailable"))
        ),
        "the failure surfaces as a notice"
    );
    core.model.blocks.clear();

    core.apply_bus(BusEvent::CommandExecuted {
        session_id: "s1".to_owned(),
        name: "compact".to_owned(),
        result: json!({"kind": "success", "text": "No compactable history yet."}),
    });
    assert!(core.model.blocks.is_empty(), "the ack renders nothing");
    core.apply_bus(BusEvent::SessionEvent {
        session_id: "s1".to_owned(),
        event: unknown(
            9,
            "command/done",
            json!({"commandId": "c1", "kind": "success", "text": "No compactable history yet."}),
        ),
    });
    // With no matching `command/run` in the window, the lone done event
    // surfaces exactly once as a notice.
    let rendered = core
        .model
        .blocks
        .iter()
        .filter(|block| matches!(block, Block::Notice(_)))
        .count();
    assert_eq!(rendered, 1, "the durable done event renders once");
}

#[test]
fn a_stale_completion_result_is_dropped_and_a_live_one_installs() {
    let mut core = UiCore::new("s1", "/work", None, None);
    let query = |text: &str| CompletionQuery {
        kind: CompletionKind::Command,
        query: text.to_owned(),
        start: 0,
        end: text.len() + 1,
    };
    core.model.input = "/co".to_owned();
    core.model.caret = core.model.input.len();
    core.model.completion_query = Some(query("co"));
    // A result for a query the operator has already left behind is
    // dropped, so a slow universe never splices stale rows.
    core.apply_completion_reply(
        CompletionReply {
            query: query("old"),
            items: vec![crate::complete::CompletionItem {
                label: "/old".to_owned(),
                description: String::new(),
            }],
            diagnostic: None,
        },
        1_000,
    );
    assert!(core.model.completion.is_none(), "a stale reply is dropped");
    // The live query's answer installs.
    core.apply_completion_reply(
        CompletionReply {
            query: query("co"),
            items: vec![
                crate::complete::CompletionItem {
                    label: "/compact".to_owned(),
                    description: "Compact".to_owned(),
                },
                crate::complete::CompletionItem {
                    label: "/config".to_owned(),
                    description: "Config".to_owned(),
                },
            ],
            diagnostic: None,
        },
        1_000,
    );
    let menu = core
        .model
        .completion
        .as_ref()
        .expect("live answer installs");
    assert_eq!(menu.items.len(), 2);
}

#[test]
fn adopt_session_preflight_rejections() {
    let link = FakeLink::default();
    let host = HostLink::new(host_exports(&link));

    link.script(
        fr_wire::services::agent::SERVICE_NAME,
        fr_wire::services::agent::METHOD_LIVE,
        json!({"live": true}),
    );
    let error = adopt_session(&host, "s1", "/work", None, None, None).expect_err("live");
    assert!(error.contains("live in this process"), "{error}");

    let error = adopt_session(&host, "s1", "/work", None, None, None).expect_err("missing");
    assert!(error.contains("does not exist"), "{error}");

    let header = |extra: Value| {
        let mut value = json!({
            "version": 4,
            "id": "s1",
            "createdAt": 0,
            "cwd": "/work",
            "isSeeded": false,
        });
        value
            .as_object_mut()
            .expect("object")
            .extend(extra.as_object().expect("object").clone());
        value
    };
    let observe = (
        fr_wire::services::session_persistence::SERVICE_NAME,
        fr_wire::services::session_persistence::METHOD_SESSION_READ,
    );
    link.script(
        observe.0,
        observe.1,
        json!({"header": header(json!({"agentPreset": "custom"}))}),
    );
    // A preset-carrying header adopts (Phase 9f): the registry row
    // ships in every entry bundle and the driver mount re-applies the
    // recorded preset's faces on attach, so the former "the TUI runner
    // does not compose" refusal guarded a fact that no longer holds.
    // The header's preset rides back out so the footer names it from
    // the first frame (Phase 9h).
    let preset = adopt_session(&host, "s1", "/work", None, None, None).expect("preset adopts");
    assert_eq!(preset.as_deref(), Some("custom"));
    assert!(link.calls().iter().any(|(service, method, _)| {
        service == fr_wire::services::agent::SERVICE_NAME
            && *method == fr_wire::services::agent::METHOD_RESUME
    }));

    link.script(
        observe.0,
        observe.1,
        json!({"header": header(json!({"origin": "subagent"}))}),
    );
    let error = adopt_session(&host, "s1", "/work", None, None, None).expect_err("subagent");
    assert!(error.contains("subagent session"), "{error}");

    // A seeded fork is a user-visible conversation, not a subagent
    // child: the web `session.fork` opens it for prompting, so the TUI
    // preflight must admit it too (only a subagent origin is refused).
    link.script(
        observe.0,
        observe.1,
        json!({"header": header(json!({"parentSession": "s0", "isSeeded": true}))}),
    );
    adopt_session(&host, "s1", "/work", None, None, None).expect("fork adopts");

    let mut no_cwd = header(json!({}));
    no_cwd.as_object_mut().expect("object").remove("cwd");
    link.script(observe.0, observe.1, json!({"header": no_cwd}));
    let error = adopt_session(&host, "s1", "/work", None, None, None).expect_err("cwd missing");
    assert!(error.contains("recorded no working directory"), "{error}");

    link.script(
        observe.0,
        observe.1,
        json!({"header": header(json!({"cwd": "/other"}))}),
    );
    let error = adopt_session(&host, "s1", "/work", None, None, None).expect_err("cwd mismatch");
    assert!(error.contains(r#"was recorded in "/other""#), "{error}");

    link.script(observe.0, observe.1, json!({"header": header(json!({}))}));
    adopt_session(&host, "s1", "/work", None, None, None).expect("adopted");
    assert!(link.calls().iter().any(|(service, method, _)| {
        service == fr_wire::services::agent::SERVICE_NAME
            && *method == fr_wire::services::agent::METHOD_RESUME
    }));
}

/// The adopted-session resume carries the configured route — the dsh
/// resumer obligation: the driver seeds its first request from
/// `AgentOptions` only, so a route-less resume fails the first turn
/// with `has no provider/model` before any request is made (the TUI
/// followup that never started a turn). Pins the resume payload
/// fields against the headless runner's shape.
#[test]
fn adopt_session_resumes_with_the_configured_route() {
    let link = FakeLink::default();
    let host = HostLink::new(host_exports(&link));
    link.script(
        fr_wire::services::session_persistence::SERVICE_NAME,
        fr_wire::services::session_persistence::METHOD_SESSION_READ,
        json!({"header": {
            "version": 4,
            "id": "s1",
            "createdAt": 0,
            "cwd": "/work",
            "isSeeded": false,
        }}),
    );
    adopt_session(
        &host,
        "s1",
        "/work",
        Some("deepseek-official"),
        Some("deepseek-flash"),
        Some("high"),
    )
    .expect("adopted");
    let resume = link
        .calls()
        .into_iter()
        .find(|(service, method, _)| {
            service == fr_wire::services::agent::SERVICE_NAME
                && *method == fr_wire::services::agent::METHOD_RESUME
        })
        .expect("the resume call");
    assert_eq!(resume.2["provider"], "deepseek-official");
    assert_eq!(resume.2["model"], "deepseek-flash");
    assert_eq!(resume.2["reasoningEffort"], "high");
}

/// The TUI reads the default model selection through the
/// `agent-default-model` service (the dsh `agentDefaultModel`), so a
/// fresh session's create carries the row's route rather than no route at
/// all (the W6-f defect).
#[test]
fn create_session_carries_the_default_model_selection() {
    let link = FakeLink::default();
    let host = HostLink::new(host_exports(&link));
    link.script(
        fr_wire::services::agent_default_model::SERVICE_NAME,
        fr_wire::services::agent_default_model::METHOD_CURRENT_SELECTION,
        json!({"provider": "deepseek-official", "model": "deepseek-flash", "reasoningEffort": "high"}),
    );
    link.script(
        fr_wire::services::agent::SERVICE_NAME,
        fr_wire::services::agent::METHOD_CREATE,
        json!({"sessionId": "s-new"}),
    );
    let selection = read_default_model(&host);
    let provider = selection.get("provider").and_then(Value::as_str);
    let model_name = selection.get("model").and_then(Value::as_str);
    let effort = selection
        .get("reasoningEffort")
        .and_then(Value::as_str)
        .map(str::to_owned);
    create_session_with_preset(
        &host,
        "s-new",
        "/work",
        provider,
        model_name,
        effort.as_deref(),
        None,
    )
    .expect("created");
    let create = link
        .calls()
        .into_iter()
        .find(|(service, method, _)| {
            service == fr_wire::services::agent::SERVICE_NAME
                && *method == fr_wire::services::agent::METHOD_CREATE
        })
        .expect("the create call");
    assert_eq!(create.2["provider"], "deepseek-official");
    assert_eq!(create.2["model"], "deepseek-flash");
    assert_eq!(create.2["reasoningEffort"], "high");
}

/// A fresh session carries the resolved default Agent preset in
/// `meta.agentPreset` (the dsh `createAgent` meta arm), and the
/// resolve call reads the registry's default with no id.
#[test]
fn create_session_carries_the_resolved_default_preset() {
    let link = FakeLink::default();
    let host = HostLink::new(host_exports(&link));
    link.script(
        fr_wire::services::agent_presets::SERVICE_NAME,
        fr_wire::services::agent_presets::METHOD_RESOLVE,
        json!({ "agentPreset": "standard" }),
    );
    link.script(
        fr_wire::services::agent::SERVICE_NAME,
        fr_wire::services::agent::METHOD_CREATE,
        json!({ "sessionId": "s-new" }),
    );
    let preset = resolve_default_agent_preset(&host).expect("resolved");
    assert_eq!(preset, "standard");
    create_session_with_preset(&host, "s-new", "/work", None, None, None, Some(&preset))
        .expect("created");
    let calls = link.calls();
    let resolve = calls
        .iter()
        .find(|(service, method, _)| {
            service == fr_wire::services::agent_presets::SERVICE_NAME
                && *method == fr_wire::services::agent_presets::METHOD_RESOLVE
        })
        .expect("the resolve call");
    assert_eq!(resolve.2, json!({}), "the default arm names no id");
    let create = calls
        .iter()
        .find(|(service, method, _)| {
            service == fr_wire::services::agent::SERVICE_NAME
                && *method == fr_wire::services::agent::METHOD_CREATE
        })
        .expect("the create call");
    assert_eq!(create.2["meta"]["agentPreset"], "standard");
    assert_eq!(create.2["meta"]["cwd"], "/work");
}

/// A refused resolve leaves the session plain native: the create
/// payload names no preset at all.
#[test]
fn create_session_without_a_preset_omits_the_meta_key() {
    let link = FakeLink::default();
    let host = HostLink::new(host_exports(&link));
    link.failures.lock().expect("failures").push((
        fr_wire::services::agent_presets::SERVICE_NAME.to_owned(),
        fr_wire::services::agent_presets::METHOD_RESOLVE,
    ));
    link.script(
        fr_wire::services::agent::SERVICE_NAME,
        fr_wire::services::agent::METHOD_CREATE,
        json!({ "sessionId": "s-new" }),
    );
    assert!(resolve_default_agent_preset(&host).is_none());
    create_session_with_preset(&host, "s-new", "/work", None, None, None, None).expect("created");
    let create = link
        .calls()
        .into_iter()
        .find(|(service, method, _)| {
            service == fr_wire::services::agent::SERVICE_NAME
                && *method == fr_wire::services::agent::METHOD_CREATE
        })
        .expect("the create call");
    assert!(
        create.2["meta"].get("agentPreset").is_none(),
        "a plain session carries no preset key"
    );
}

/// A `/preset <id>` selection rides the registry write chain and
/// answers the committed id; a refusal rides the error text verbatim
/// so the loop's notice names the real cause.
#[test]
fn select_agent_preset_forwards_the_request_and_returns_the_committed_id() {
    let link = FakeLink::default();
    let host = HostLink::new(host_exports(&link));
    link.script(
        fr_wire::services::agent_presets::SERVICE_NAME,
        fr_wire::services::agent_presets::METHOD_SELECT,
        json!({ "agentPreset": "minimal" }),
    );
    let committed = select_agent_preset(&host, "s1", "minimal").expect("the selection commits");
    assert_eq!(committed, "minimal");
    let select = link
        .calls()
        .into_iter()
        .find(|(service, method, _)| {
            service == fr_wire::services::agent_presets::SERVICE_NAME
                && *method == fr_wire::services::agent_presets::METHOD_SELECT
        })
        .expect("the select call");
    assert_eq!(select.2["agentId"], "s1");
    assert_eq!(select.2["agentPreset"], "minimal");
    // A refused selection surfaces the registry text verbatim.
    link.failures.lock().expect("failures").push((
        fr_wire::services::agent_presets::SERVICE_NAME.to_owned(),
        fr_wire::services::agent_presets::METHOD_SELECT,
    ));
    select_agent_preset(&host, "s1", "ptc").expect_err("the refusal surfaces");
}

/// `/clear` keeps the active route facts on the fresh view, so the
/// composer border and footer do not fall back to the colourless
/// `reasoning_effort = None` state.
#[test]
fn clear_session_keeps_the_active_route_and_effort() {
    let link = FakeLink::default();
    let host = HostLink::new(host_exports(&link));
    link.script(
        fr_wire::services::agent_presets::SERVICE_NAME,
        fr_wire::services::agent_presets::METHOD_RESOLVE,
        json!({ "agentPreset": "standard" }),
    );
    let mut model = Model::new("old", "/work");
    let mut session_id = "old".to_owned();
    clear_session(
        &host,
        &mut model,
        "/work",
        Some("deepseek-official"),
        Some("deepseek-flash"),
        Some("high"),
        &mut session_id,
    )
    .expect("cleared");
    assert_eq!(model.provider.as_deref(), Some("deepseek-official"));
    assert_eq!(model.model.as_deref(), Some("deepseek-flash"));
    assert_eq!(model.reasoning_effort.as_deref(), Some("high"));
}

/// `/clear` starts the same kind of session the boot create does: it
/// re-resolves the default preset and carries it, rather than
/// silently dropping to plain native.
#[test]
fn clear_session_carries_the_resolved_default_preset() {
    let link = FakeLink::default();
    let host = HostLink::new(host_exports(&link));
    link.script(
        fr_wire::services::agent_presets::SERVICE_NAME,
        fr_wire::services::agent_presets::METHOD_RESOLVE,
        json!({ "agentPreset": "standard" }),
    );
    // The create reply also rides the default echo (the freshly
    // minted id), so only the resolve is scripted.
    let mut model = Model::new("old", "/work");
    let mut session_id = "old".to_owned();
    clear_session(
        &host,
        &mut model,
        "/work",
        None,
        None,
        None,
        &mut session_id,
    )
    .expect("cleared");
    assert_ne!(session_id, "old", "a fresh session id");
    assert_eq!(model.agent_preset.as_deref(), Some("standard"));
    let calls = link.calls();
    let create = calls
        .iter()
        .find(|(service, method, _)| {
            service == fr_wire::services::agent::SERVICE_NAME
                && *method == fr_wire::services::agent::METHOD_CREATE
        })
        .expect("the create call");
    assert_eq!(create.2["meta"]["agentPreset"], "standard");
    assert!(
        calls.iter().any(|(service, method, body)| {
            service == fr_wire::services::agent::SERVICE_NAME
                && *method == fr_wire::services::agent::METHOD_DISPOSE
                && body["sessionId"] == "old"
        }),
        "the abandoned agent scope is disposed"
    );
    assert!(
        calls.iter().any(|(service, method, body)| {
            service == fr_wire::services::session_persistence::SERVICE_NAME
                && *method == fr_wire::services::session_persistence::METHOD_SESSION_DISPOSE
                && body["id"] == "old"
        }),
        "the abandoned session handle is disposed"
    );
}

/// The roster read renders `(id, label)` rows in registry order, and a
/// missing name falls back to the id.
#[test]
fn preset_roster_renders_id_and_label_rows() {
    let link = FakeLink::default();
    let host = HostLink::new(host_exports(&link));
    link.script(
        fr_wire::services::agent_presets::SERVICE_NAME,
        fr_wire::services::agent_presets::METHOD_ROSTER,
        json!({ "presets": [
            { "id": "standard", "name": "Standard", "isDefault": true },
            { "id": "ptc", "isDefault": false },
        ]}),
    );
    let rows = preset_roster(&host).expect("the roster reads");
    assert_eq!(
        rows,
        vec![
            ("standard".to_owned(), "Standard".to_owned()),
            ("ptc".to_owned(), "ptc".to_owned()),
        ]
    );
}

/// Absent route facts stay absent in the resume payload: the driver
/// then fails the first request with the dsh error text instead of a
/// fabricated route.
#[test]
fn adopt_session_omits_an_absent_route() {
    let link = FakeLink::default();
    let host = HostLink::new(host_exports(&link));
    link.script(
        fr_wire::services::session_persistence::SERVICE_NAME,
        fr_wire::services::session_persistence::METHOD_SESSION_READ,
        json!({"header": {
            "version": 4,
            "id": "s1",
            "createdAt": 0,
            "cwd": "/work",
            "isSeeded": false,
        }}),
    );
    adopt_session(&host, "s1", "/work", None, None, None).expect("adopted");
    let resume = link
        .calls()
        .into_iter()
        .find(|(service, method, _)| {
            service == fr_wire::services::agent::SERVICE_NAME
                && *method == fr_wire::services::agent::METHOD_RESUME
        })
        .expect("the resume call");
    assert!(resume.2.get("provider").is_none());
    assert!(resume.2.get("model").is_none());
    assert!(resume.2.get("reasoningEffort").is_none());
}

/// One persisted log slice with the timeline surfaces this slice
/// exercises: a user prompt, an assistant text with one tool call, and
/// the paired tool result.
#[expect(
    dead_code,
    reason = "the adopted-timeline scenario exercises this slice through the tmux smoke chain; the unit arms use lighter fixtures"
)]
fn persisted_log_slice() -> Vec<Value> {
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

#[test]
fn backfill_pages_a_long_live_log() {
    let link = FakeLink::default();
    let host = HostLink::new(host_exports(&link));
    let event = json!({
        "type": "user/message",
        "seq": 0,
        "time": 0,
        "data": {
            "id": "m1",
            "role": "user",
            "content": [{"type": "text", "text": "paged"}],
            "source": {"kind": "user"},
        },
        "surfaceOp": "append",
    });
    link.script(
        fr_wire::services::session_persistence::SERVICE_NAME,
        fr_wire::services::session_persistence::METHOD_SESSION_READ,
        json!({
            "header": {"id": "s1"},
            "inheritedEventCount": 0,
            "total": 1,
            "events": [],
        }),
    );
    link.script(
        fr_wire::services::session_persistence::SERVICE_NAME,
        fr_wire::services::session_persistence::METHOD_SESSION_READ,
        json!({"events": [event], "total": 1}),
    );
    let events = crate::backfill::read_session_log(&host, "s1").expect("paged log read");
    assert_eq!(events.len(), 1);
    let reads: Vec<Value> = link
        .calls()
        .into_iter()
        .filter_map(|(service, method, payload)| {
            (service == fr_wire::services::session_persistence::SERVICE_NAME
                && method == fr_wire::services::session_persistence::METHOD_SESSION_READ)
                .then_some(payload)
        })
        .collect();
    assert_eq!(reads.len(), 2, "probe plus one event page");
    assert_eq!(reads[0]["includeEvents"], json!(false));
    assert_eq!(reads[0]["includeSurface"], json!(false));
    assert_eq!(reads[1]["from"], json!(0));
    assert_eq!(reads[1]["to"], json!(1));
}

#[test]
fn backfill_read_failure_fails_the_launch() {
    let link = FakeLink::default();
    let host = HostLink::new(host_exports(&link));
    link.failures.lock().expect("failures").push((
        fr_wire::services::session_persistence::SERVICE_NAME.to_owned(),
        fr_wire::services::session_persistence::METHOD_SESSION_READ,
    ));
    let mut model = Model::new("s1", "/work");
    let error = crate::backfill::boot_backfill(&host, &mut model, Some("s1"))
        .expect_err("read failure must fail closed");
    assert!(error.contains("session cannot be loaded"), "{error}");
}

#[test]
fn backfill_non_liveness_read_failure_does_not_fall_back_to_cold_read() {
    let link = FakeLink::default();
    let host = HostLink::new(host_exports(&link));
    link.fail_with(
        fr_wire::services::session_persistence::SERVICE_NAME,
        fr_wire::services::session_persistence::METHOD_SESSION_READ,
        "session store busy",
    );
    let mut model = Model::new("s1", "/work");
    let error = crate::backfill::boot_backfill(&host, &mut model, Some("s1"))
        .expect_err("non-liveness read failure must fail closed");
    assert!(error.contains("session cannot be loaded"), "{error}");
    assert!(link.calls().iter().all(|(service, method, _)| !(service
        == fr_wire::services::session_persistence::SERVICE_NAME
        && *method == fr_wire::services::session_persistence::METHOD_PERSISTED_COLD_READ)));
}

#[test]
fn fresh_session_boot_skips_the_backfill_read() {
    let link = FakeLink::default();
    let host = HostLink::new(host_exports(&link));
    let mut model = Model::new("s1", "/work");
    crate::backfill::boot_backfill(&host, &mut model, None).expect("no read for a fresh boot");
    assert!(
        link.calls().iter().all(|(service, method, _)| !(service
            == fr_wire::services::session_persistence::SERVICE_NAME
            && *method == fr_wire::services::session_persistence::METHOD_SESSION_READ)),
        "a fresh boot must not touch the persistence read face"
    );
}

#[test]
fn empty_adopted_log_boots_an_empty_timeline() {
    let link = FakeLink::default();
    let host = HostLink::new(host_exports(&link));
    link.script(
        fr_wire::services::session_persistence::SERVICE_NAME,
        fr_wire::services::session_persistence::METHOD_SESSION_READ,
        json!({"events": [], "total": 0}),
    );
    let mut model = Model::new("s1", "/work");
    crate::backfill::boot_backfill(&host, &mut model, Some("s1"))
        .expect("an empty log boots cleanly");
    assert_eq!(model.blocks.len(), 0);
}

#[test]
fn route_preflight_rejects_unknown_provider() {
    let link = FakeLink::default();
    let host = HostLink::new(host_exports(&link));
    link.script(
        fr_wire::services::session_persistence::SERVICE_NAME,
        fr_wire::services::session_persistence::METHOD_SESSION_READ,
        json!({"events": [
            {
                "type": "request/header",
                "seq": 1,
                "time": 0,
                "data": {
                    "header": {
                        "config": {
                            "provider": "ghost-official",
                            "model": "ghost-model",
                        },
                    },
                    "reason": "initial",
                },
            },
        ]}),
    );
    link.script(
        fr_wire::services::llm::SERVICE_NAME,
        fr_wire::services::llm::METHOD_LIST_PROVIDERS,
        json!({"providers": [{"id": "deepseek-official", "name": "DeepSeek"}]}),
    );
    let mut model = Model::new("s1", "/work");
    let error = crate::backfill::boot_backfill(&host, &mut model, Some("s1"))
        .expect_err("unregistered route must fail the launch");
    assert!(
        error.contains(
            "session is complete, but route is currently unavailable (ghost-official/ghost-model)"
        ),
        "{error}"
    );
}

#[test]
fn route_preflight_skips_without_a_recorded_route() {
    let link = FakeLink::default();
    let host = HostLink::new(host_exports(&link));
    link.script(
        fr_wire::services::session_persistence::SERVICE_NAME,
        fr_wire::services::session_persistence::METHOD_SESSION_READ,
        json!({"events": [{
            "type": "user/message",
            "seq": 1,
            "time": 0,
            "data": {
                "id": "m1",
                "role": "user",
                "content": [{"type": "text", "text": "hi"}],
                "source": {"kind": "user"},
            },
            "surfaceOp": "append",
        }]}),
    );
    let mut model = Model::new("s1", "/work");
    crate::backfill::boot_backfill(&host, &mut model, Some("s1"))
        .expect("no recorded route skips the preflight");
    assert!(
        !link.calls().iter().any(|(service, method, _)| {
            service == fr_wire::services::llm::SERVICE_NAME
                && *method == fr_wire::services::llm::METHOD_LIST_PROVIDERS
        }),
        "no route must not query the provider registry"
    );
}

#[test]
fn header_shows_the_title_when_present() {
    let link = FakeLink::default();
    let host = HostLink::new(host_exports(&link));
    link.fail_with(
        fr_wire::services::session_persistence::SERVICE_NAME,
        fr_wire::services::session_persistence::METHOD_SESSION_READ,
        "dylib call(method=9) failed: {\"error\":\"session \\\"s2\\\" is not live in this store\"}",
    );
    link.script(
        fr_wire::services::session_persistence::SERVICE_NAME,
        fr_wire::services::session_persistence::METHOD_PERSISTED_COLD_READ,
        json!({"log": {"header": {"id": "s2"}, "inheritedEventCount": 0, "events": []}}),
    );
    link.script(
        fr_wire::services::session_title::SERVICE_NAME,
        fr_wire::services::session_title::METHOD_GET,
        json!({"snapshot": {"title": "my session", "messageSeqs": [1], "eventSeq": 2}}),
    );
    let mut model = Model::new("s1", "/work");
    crate::backfill::boot_backfill(&host, &mut model, Some("s1")).expect("title backfill");
    assert_eq!(model.title.as_deref(), Some("my session"));
}

#[test]
fn header_stays_two_lines_without_a_title() {
    let link = FakeLink::default();
    let host = HostLink::new(host_exports(&link));
    link.fail_with(
        fr_wire::services::session_persistence::SERVICE_NAME,
        fr_wire::services::session_persistence::METHOD_SESSION_READ,
        "dylib call(method=9) failed: {\"error\":\"session \\\"s2\\\" is not live in this store\"}",
    );
    link.script(
        fr_wire::services::session_persistence::SERVICE_NAME,
        fr_wire::services::session_persistence::METHOD_PERSISTED_COLD_READ,
        json!({"log": {"header": {"id": "s2"}, "inheritedEventCount": 0, "events": []}}),
    );
    link.script(
        fr_wire::services::session_title::SERVICE_NAME,
        fr_wire::services::session_title::METHOD_GET,
        json!({}),
    );
    let mut model = Model::new("s1", "/work");
    crate::backfill::boot_backfill(&host, &mut model, Some("s1")).expect("empty title");
    assert!(model.title.is_none());
}

#[test]
fn shift_tab_cycles_through_the_three_presets() {
    let link = FakeLink::default();
    let host = HostLink::new(host_exports(&link));
    let mut model = Model::new("s1", "/work");
    model.preset = "workspace-write".to_owned();
    for expected in ["danger-full-access", "read-only", "workspace-write"] {
        link.script(
            fr_wire::services::permission_presets::SERVICE_NAME,
            fr_wire::services::permission_presets::METHOD_COMMAND,
            json!({"kind": "success", "text": format!("preset {expected}")}),
        );
        assert_eq!(
            cycle_preset(&host, &mut model, "s1").as_deref(),
            Some(expected)
        );
        assert_eq!(model.preset, expected);
    }
    link.script(
        fr_wire::services::permission_presets::SERVICE_NAME,
        fr_wire::services::permission_presets::METHOD_COMMAND,
        json!({"kind": "error", "text": "refused"}),
    );
    assert_eq!(cycle_preset(&host, &mut model, "s1"), None);
    assert_eq!(
        model.preset, "workspace-write",
        "a refusal keeps the preset"
    );
}

#[test]
fn approval_answers_ride_the_endpoint_replies() {
    for (code, expected) in [
        (KeyCode::Char('y'), json!({"answer": "allowed-once"})),
        (KeyCode::Char('a'), json!({"answer": "allowed-once"})),
        (KeyCode::Char('n'), json!({"answer": "rejected"})),
        (KeyCode::Esc, json!({"answer": "rejected"})),
    ] {
        let mut core = UiCore::new("s1", "/work", None, None);
        let (tx, rx) = channel();
        core.apply_ask(Ask {
            kind: AskKind::Approval {
                agent: "s1".to_owned(),
                tool: "bash".to_owned(),
                kind: "command".to_owned(),
                call_id: None,
                subject: Some("cargo test".to_owned()),
                reason: None,
            },
            reply: tx,
        });
        let _action = core.apply_key(key(code), 0);
        assert_eq!(rx.recv().expect("reply"), expected, "key {code:?}");
        assert!(core.model.approval.is_none());
        if code == KeyCode::Char('a') {
            assert_eq!(core.model.allow_session, vec!["cargo test".to_owned()]);
        }
    }

    // Up/Down + Enter selects the highlighted option.
    let mut core = UiCore::new("s1", "/work", None, None);
    let (tx, rx) = channel();
    core.apply_ask(Ask {
        kind: AskKind::Approval {
            agent: "s1".to_owned(),
            tool: "bash".to_owned(),
            kind: "command".to_owned(),
            call_id: None,
            subject: Some("cargo test".to_owned()),
            reason: None,
        },
        reply: tx,
    });
    core.apply_key(key(KeyCode::Down), 0);
    let _action = core.apply_key(key(KeyCode::Enter), 0);
    assert_eq!(rx.recv().expect("reply"), json!({"answer": "allowed-once"}));
    assert_eq!(core.model.allow_session, vec!["cargo test".to_owned()]);
}

#[test]
fn ctrl_c_withdraws_the_ask_with_the_cancelled_word() {
    // The card footer promises "ctrl+c cancel request", and the tool
    // pipeline maps the `cancelled` word to a cancellation (not a
    // denial). Pinning the wire word — not merely the modal closing —
    // keeps the endpoint from regressing to `rejected`, which would
    // record a refusal the user never made.
    let mut core = UiCore::new("s1", "/work", None, None);
    let (tx, rx) = channel();
    core.apply_ask(Ask {
        kind: AskKind::Approval {
            agent: "s1".to_owned(),
            tool: "bash".to_owned(),
            kind: "command".to_owned(),
            call_id: None,
            subject: Some("cargo test".to_owned()),
            reason: None,
        },
        reply: tx,
    });
    assert!(core.model.approval.is_some(), "the card parks");
    core.apply_key(ctrl('c'), 0);
    assert!(core.model.approval.is_none(), "the card closes");
    assert_eq!(rx.recv().expect("reply"), json!({"answer": "cancelled"}));
    assert!(
        core.model.allow_session.is_empty(),
        "a withdrawal grants nothing"
    );
}

#[test]
fn a_voided_ask_answers_into_a_notice_instead_of_silently_dying() {
    let mut core = UiCore::new("s1", "/work", None, None);
    // The modal parks; the waiter side then leaves (the budget fired)
    // and drops its receiver, so the reply lane is closed.
    let (tx, rx) = channel();
    core.apply_ask(Ask {
        kind: AskKind::Approval {
            agent: "s1".to_owned(),
            tool: "bash".to_owned(),
            kind: "command".to_owned(),
            call_id: None,
            subject: Some("cargo test".to_owned()),
            reason: None,
        },
        reply: tx,
    });
    assert!(core.model.approval.is_some());
    drop(rx);
    let _action = core.apply_key(key(KeyCode::Char('y')), 0);
    assert!(core.model.approval.is_none(), "the modal still closes");
    assert!(
        core.model.blocks.iter().any(|block| matches!(
            block,
            Block::Notice(notice) if notice.text.contains("voided")
        )),
        "the dropped decision must surface as a notice, not vanish"
    );

    // The question path surfaces the same way.
    let (tx, rx) = channel();
    core.apply_ask(Ask {
        kind: AskKind::Question {
            agent: Some("s1".to_owned()),
            call_id: None,
            questions: vec![crate::model::QuestionView {
                id: "q1".to_owned(),
                header: None,
                question: "Pick".to_owned(),
                detail: None,
                options: vec![],
                multi_select: false,
                approve: None,
                plan_review: false,
            }],
        },
        reply: tx,
    });
    drop(rx);
    let _action = core.apply_key(key(KeyCode::Esc), 0);
    assert!(
        core.model.blocks.iter().any(|block| matches!(
            block,
            Block::Notice(notice) if notice.text.contains("voided")
        )),
        "the dropped cancellation must surface as a notice too"
    );
}

#[test]
fn question_answers_and_cancellation_ride_the_endpoint_replies() {
    let mut core = UiCore::new("s1", "/work", None, None);
    let (tx, rx) = channel();
    core.apply_ask(Ask {
        kind: AskKind::Question {
            agent: Some("s1".to_owned()),
            call_id: None,
            questions: vec![crate::model::QuestionView {
                id: "q1".to_owned(),
                header: None,
                question: "Pick".to_owned(),
                detail: None,
                options: vec![crate::model::QuestionOptionView {
                    label: "Red".to_owned(),
                    description: None,
                }],
                multi_select: false,
                approve: None,
                plan_review: false,
            }],
        },
        reply: tx,
    });
    let _action = core.apply_key(key(KeyCode::Char('1')), 0);
    let reply = rx.recv().expect("answer batch");
    assert_eq!(reply.pointer("/answers/0/selected/0"), Some(&json!("Red")));
    assert!(core.model.question.is_none());

    let (tx, cancelled) = channel();
    core.apply_ask(Ask {
        kind: AskKind::Question {
            agent: Some("s1".to_owned()),
            call_id: None,
            questions: vec![crate::model::QuestionView {
                id: "q1".to_owned(),
                header: None,
                question: "Pick".to_owned(),
                detail: None,
                options: vec![],
                multi_select: false,
                approve: None,
                plan_review: false,
            }],
        },
        reply: tx,
    });
    let _action = core.apply_key(key(KeyCode::Esc), 0);
    assert_eq!(
        cancelled.recv().expect("cancel reply"),
        json!({"cancelled": true})
    );
}

#[test]
fn approval_subject_resolves_without_the_tool_card() {
    let mut core = UiCore::new("s1", "/work", None, None);
    let (tx, rx) = channel();
    let ask = Ask {
        kind: AskKind::Approval {
            agent: "s1".to_owned(),
            tool: "bash".to_owned(),
            kind: "command".to_owned(),
            call_id: Some("c1".to_owned()),
            subject: Some("echo smoke-two --more".to_owned()),
            reason: None,
        },
        reply: tx,
    };
    assert!(core.try_apply_ask(ask).is_none());
    let dialog = core
        .model
        .approval
        .as_ref()
        .expect("modal from the subject");
    assert_eq!(dialog.command, "echo smoke-two --more");
    assert_eq!(
        core.apply_key(key(KeyCode::Char('a')), 0),
        KeyAction::AnswerApproval(ApprovalChoice::AllowedSession)
    );
    assert_eq!(rx.recv().expect("reply"), json!({"answer": "allowed-once"}));
    assert_eq!(
        core.model.allow_session,
        vec!["echo smoke-two --more".to_owned()]
    );

    // A same-prefix command skips the modal next time.
    core.model.approval = None;
    let (tx, skipped) = channel();
    let ask = Ask {
        kind: AskKind::Approval {
            agent: "s1".to_owned(),
            tool: "bash".to_owned(),
            kind: "command".to_owned(),
            call_id: Some("c2".to_owned()),
            subject: Some("echo smoke-two --more again".to_owned()),
            reason: None,
        },
        reply: tx,
    };
    assert!(core.try_apply_ask(ask).is_none());
    assert!(
        core.model.approval.is_none(),
        "the prefix hits the allowlist"
    );
    assert_eq!(
        skipped.recv().expect("reply"),
        json!({"answer": "allowed-once"})
    );
}

#[test]
fn a_deferred_approval_resolves_once_the_tool_card_folds() {
    let mut core = UiCore::new("s1", "/work", None, None);
    let (tx, rx) = channel();
    let ask = Ask {
        kind: AskKind::Approval {
            agent: "s1".to_owned(),
            tool: "bash".to_owned(),
            kind: "command".to_owned(),
            call_id: Some("c1".to_owned()),
            subject: None,
            reason: None,
        },
        reply: tx,
    };
    let deferred = core.try_apply_ask(ask).expect("the card is missing yet");
    assert!(core.model.approval.is_none());
    core.apply_bus(BusEvent::SessionEvent {
        session_id: "s1".to_owned(),
        event: SessionEvent {
            seq: SessionSeq::new(1).expect("seq"),
            time: 1,
            data: SessionEventData::ToolCall(ToolCallData {
                turn: 1,
                step: 1,
                call_id: ToolCallId("c1".to_owned()),
                name: "bash".to_owned(),
                arguments: json!({"command": "echo smoke-two --more"}).to_string(),
                extra: RawObject::new(),
            }),
            ignorable: None,
            surface_op: None,
            source_event_seqs: None,
        },
    });
    assert!(core.try_apply_ask(deferred).is_none());
    let dialog = core.model.approval.as_ref().expect("modal after the fold");
    assert_eq!(dialog.command, "echo smoke-two --more");

    // The session allowlist prefix skips the modal next time.
    core.model.approval = None;
    core.model.allow_session = vec!["echo smoke-two".to_owned()];
    let (tx, rx_skip) = channel();
    let ask = Ask {
        kind: AskKind::Approval {
            agent: "s1".to_owned(),
            tool: "bash".to_owned(),
            kind: "command".to_owned(),
            call_id: Some("c1".to_owned()),
            subject: None,
            reason: None,
        },
        reply: tx,
    };
    assert!(core.try_apply_ask(ask).is_none());
    assert!(core.model.approval.is_none());
    assert_eq!(
        rx_skip.recv().expect("reply"),
        json!({"answer": "allowed-once"})
    );
    assert!(rx.try_recv().is_err(), "the deferred reply lane is unused");
}

#[test]
fn completion_file_walk_is_bounded_and_skips_build_output() {
    let root = std::env::temp_dir().join(format!("fr-tui-completion-{}", uuid::Uuid::new_v4()));
    std::fs::create_dir_all(root.join("src")).expect("src dir");
    std::fs::create_dir_all(root.join("target")).expect("target dir");
    std::fs::create_dir_all(root.join(".git")).expect("git dir");
    std::fs::write(root.join("src/main.rs"), "fn main() {}").expect("src file");
    std::fs::write(root.join("README.md"), "# readme").expect("readme");
    std::fs::write(root.join("target/skip.rs"), "skip").expect("target file");
    std::fs::write(root.join(".git/skip"), "skip").expect("git file");

    let paths = collect_project_paths(&root);
    assert!(paths.contains(&"src/main.rs".to_owned()));
    assert!(paths.contains(&"README.md".to_owned()));
    assert!(paths.contains(&"src/".to_owned()));
    assert!(!paths.iter().any(|path| path.starts_with("target/")));
    assert!(!paths.iter().any(|path| path.starts_with(".git/")));
    std::fs::remove_dir_all(&root).expect("cleanup");
}

/// Removes the fixture root even when an assertion panics: a leaked
/// temp directory fails the workspace residue gate on every later run.
struct TempRoot(std::path::PathBuf);
impl Drop for TempRoot {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

#[test]
fn a_directory_query_lists_its_direct_children() {
    // The reported `@doc/` defect shape: the directory-level route reads
    // the LIVE directory, so its files surface no matter how the
    // whole-tree index is budgeted.
    let root = std::env::temp_dir().join(format!("fr-tui-at-dir-{}", uuid::Uuid::new_v4()));
    let _root_guard = TempRoot(root.clone());
    std::fs::create_dir_all(root.join("doc/deep/nested")).expect("nested dir");
    std::fs::write(root.join("doc/prd.md"), "prd").expect("doc file");
    std::fs::write(root.join("doc/binding-audit.md"), "audit").expect("second doc file");
    std::fs::write(root.join("doc/deep/nested/inner.rs"), "x").expect("deep file");
    std::fs::write(root.join("doc/.hidden.md"), "h").expect("hidden file");

    let items = file_completion_items(&root, "doc/");
    let labels: Vec<&str> = items.iter().map(|item| item.label.as_str()).collect();
    assert!(labels.contains(&"doc/prd.md"), "{labels:?}");
    assert!(labels.contains(&"doc/binding-audit.md"), "{labels:?}");
    assert!(labels.contains(&"doc/deep/"), "{labels:?}");
    assert!(
        !labels.contains(&"doc/.hidden.md"),
        "a hidden child stays behind a dotless fragment: {labels:?}"
    );
    assert!(
        labels.iter().all(|label| label.starts_with("doc/")),
        "only direct children, never deeper rows: {labels:?}"
    );
    // The no-slash form decides the ROUTE split: `doc` rides the bare
    // BFS index, ranks the directory ahead of its file (the dsh tie
    // chain), and never lists deeper rows.
    let bare = file_completion_items(&root, "doc");
    let bare_labels: Vec<&str> = bare.iter().map(|item| item.label.as_str()).collect();
    assert_eq!(bare_labels.first(), Some(&"doc/"), "{bare_labels:?}");
    assert!(
        bare_labels.contains(&"doc/prd.md"),
        "the bare route still reaches the file: {bare_labels:?}"
    );
    assert!(
        bare_labels.last() == Some(&"doc/deep/nested/inner.rs"),
        "the deep row ranks LAST (deeper = longer = weaker tie chain): {bare_labels:?}"
    );
    // The hidden opt-in: a fragment starting with a dot sees dotfiles.
    let hidden_items = file_completion_items(&root, "doc/.h");
    assert!(
        hidden_items
            .iter()
            .any(|item| item.label == "doc/.hidden.md"),
        "{:?}",
        hidden_items
            .iter()
            .map(|item| &item.label)
            .collect::<Vec<_>>()
    );
    std::fs::remove_dir_all(&root).expect("cleanup");
}

#[test]
fn deep_files_survive_the_candidate_universe_budget() {
    // The second half of the reported defect: a bare-word query ranks
    // the BFS index, where a shallow directory flood must not starve
    // deep files, and build/VCS names are never traversed.
    let root = std::env::temp_dir().join(format!("fr-tui-at-deep-{}", uuid::Uuid::new_v4()));
    let _root_guard = TempRoot(root.clone());
    let deep = root.join("a/b/c/d/e/f");
    std::fs::create_dir_all(&deep).expect("deep tree");
    std::fs::create_dir_all(root.join("target")).expect("build dir");
    std::fs::write(deep.join("needle.rs"), "n").expect("deep file");
    std::fs::write(root.join("target/needle.rs"), "t").expect("excluded twin");
    let items = file_completion_items(&root, "needle");
    assert_eq!(
        items
            .iter()
            .map(|item| item.label.as_str())
            .collect::<Vec<_>>(),
        vec!["a/b/c/d/e/f/needle.rs"],
        "the deep file ranks through the bare-word route"
    );
    std::fs::remove_dir_all(&root).expect("cleanup");
}

#[test]
fn a_directory_query_never_escapes_the_root() {
    let root = std::env::temp_dir().join(format!("fr-tui-at-esc-{}", uuid::Uuid::new_v4()));
    let _root_guard = TempRoot(root.clone());
    std::fs::create_dir_all(root.join("doc")).expect("doc dir");
    std::fs::write(root.join("doc/inside.md"), "i").expect("inside file");
    std::fs::write(std::env::temp_dir().join("fr-tui-escape-canary"), "outside")
        .expect("outside file");
    let items = file_completion_items(&root, "../");
    assert!(
        items.is_empty(),
        "a parent escape lists nothing: {:?}",
        items.iter().map(|item| &item.label).collect::<Vec<_>>()
    );
    let inside = file_completion_items(&root, "doc/");
    assert!(inside.iter().any(|item| item.label == "doc/inside.md"));
    std::fs::remove_dir_all(&root).expect("cleanup");
    let _ = std::fs::remove_file(std::env::temp_dir().join("fr-tui-escape-canary"));
}

#[test]
fn command_completion_descriptions_carry_live_values() {
    let mut model = Model::new("s", "/work");
    model.provider = Some("deepseek-official".to_owned());
    model.model = Some("deepseek-pro".to_owned());
    model.reasoning_effort = Some("max".to_owned());
    model.show_reasoning = false;
    model.agent_preset = Some("minimal".to_owned());
    model.preset = "read-only".to_owned();
    let hints = completion_hints(&model);
    let mut items = vec![
        crate::complete::CompletionItem {
            label: "/model".to_owned(),
            description: "Pick or switch the model route".to_owned(),
        },
        crate::complete::CompletionItem {
            label: "/details".to_owned(),
            description: "Select tool-card visibility and reasoning display".to_owned(),
        },
        crate::complete::CompletionItem {
            label: "/preset".to_owned(),
            description: "Pick the Agent preset for this session".to_owned(),
        },
        crate::complete::CompletionItem {
            label: "/permission".to_owned(),
            description: String::new(),
        },
        crate::complete::CompletionItem {
            label: "/compact".to_owned(),
            description: "Compact history".to_owned(),
        },
    ];
    decorate_command_descriptions(&mut items, &hints);
    assert_eq!(
        items[0].description,
        "Pick or switch the model route — deepseek-official/deepseek-pro (max)"
    );
    assert_eq!(
        items[1].description,
        "Select tool-card visibility and reasoning display — reasoning off"
    );
    assert_eq!(
        items[2].description,
        "Pick the Agent preset for this session — minimal"
    );
    assert_eq!(items[3].description, "— read-only");
    assert_eq!(
        items[4].description, "Compact history",
        "unrelated commands keep their description"
    );
}

#[test]
fn file_completion_honors_gitignore_and_exposes_the_path_column() {
    let root = std::env::temp_dir().join(format!("fr-tui-ignore-{}", uuid::Uuid::new_v4()));
    std::fs::create_dir_all(&root).expect("temp root");
    std::fs::write(root.join(".gitignore"), "ignored.txt\n").expect("gitignore");
    std::fs::write(root.join("keep.txt"), "k").expect("keep");
    std::fs::write(root.join("ignored.txt"), "i").expect("ignored");
    let git_ok = std::process::Command::new("git")
        .arg("init")
        .arg("-q")
        .arg(&root)
        .status()
        .is_ok_and(|status| status.success());
    let items = file_completion_items(&root, "keep");
    let item = items
        .iter()
        .find(|item| item.label == "keep.txt")
        .expect("visible file is offered");
    assert_eq!(
        item.description, item.label,
        "path rows carry the full path as the description column"
    );
    if git_ok {
        let ignored = file_completion_items(&root, "ignored");
        assert!(
            ignored.iter().all(|item| item.label != "ignored.txt"),
            "a gitignored file is excluded: {:?}",
            ignored.iter().map(|item| &item.label).collect::<Vec<_>>()
        );
    }
    std::fs::remove_dir_all(&root).expect("cleanup");
}

#[test]
fn details_ranks_in_the_slash_completion() {
    let row = local_command_row(
        "details",
        "Select tool-card visibility and reasoning display",
        "det",
    )
    .expect("the local row ranks");
    assert_eq!(row.1, "/details");
    assert_eq!(row.2, "Select tool-card visibility and reasoning display");
    // An unrelated query hides the entry (the same fuzzy gate as the
    // service rows).
    assert!(
        local_command_row(
            "details",
            "Select tool-card visibility and reasoning display",
            "compact",
        )
        .is_none()
    );
}

/// The `/` menu lists user-invocable skills next to the commands, and the
/// same fuzzy gate ranks them — so `/ru` finds `rust-guidelines` instead
/// of requiring the full name.
#[test]
fn skills_rank_in_the_slash_completion_through_the_fuzzy_gate() {
    let link = FakeLink::default();
    let host = HostLink::new(host_exports(&link));
    let script_catalog = || {
        link.script(
            fr_wire::services::commands::SERVICE_NAME,
            fr_wire::services::commands::METHOD_LIST,
            json!({"commands": [
                {"name": "compact", "description": "Compact older conversation history"},
            ]}),
        );
        link.script(
            fr_wire::services::skills::SERVICE_NAME,
            fr_wire::services::skills::METHOD_LIST,
            json!({"skills": [
                {"name": "rust-guidelines", "description": "Rust discipline", "whenToUse": null},
                {"name": "rust-concurrency", "description": "Concurrency", "whenToUse": null},
                {"name": "demo", "description": "demo skill", "whenToUse": null},
            ]}),
        );
    };

    script_catalog();
    let (items, diagnostic) = command_completion_items(&host, "s1", "");
    assert!(diagnostic.is_none(), "a healthy catalog reports nothing");
    let labels: Vec<&str> = items.iter().map(|item| item.label.as_str()).collect();
    assert!(labels.contains(&"/rust-guidelines"), "{labels:?}");
    assert!(labels.contains(&"/demo"), "{labels:?}");
    assert!(labels.contains(&"/compact"), "{labels:?}");

    // A partial query must still surface the skill: this is the face the
    // operator actually types.
    script_catalog();
    let (items, _) = command_completion_items(&host, "s1", "ru");
    let labels: Vec<&str> = items.iter().map(|item| item.label.as_str()).collect();
    assert!(labels.contains(&"/rust-guidelines"), "{labels:?}");
    assert!(labels.contains(&"/rust-concurrency"), "{labels:?}");
    assert!(!labels.contains(&"/demo"), "fuzzy gate filters: {labels:?}");
}

/// The slash menu follows the active Agent preset's declared features:
/// the minimal preset does not advertise commands whose preset rows it
/// omits, while the standard preset keeps them.
#[test]
#[expect(
    clippy::too_many_lines,
    reason = "one fixture scripts both preset compositions end to end"
)]
fn the_slash_menu_follows_the_active_preset_composition() {
    let link = FakeLink::default();
    let host = HostLink::new(host_exports(&link));
    link.script(
        fr_wire::services::commands::SERVICE_NAME,
        fr_wire::services::commands::METHOD_LIST,
        json!({"commands": [
            {"name": "goal", "description": "Goal"},
            {"name": "plan", "description": "Plan"},
            {"name": "compact", "description": "Compact"},
            {"name": "feedback", "description": "Feedback"},
            {"name": "permission", "description": "Permission"},
        ]}),
    );
    link.script(
        fr_wire::services::skills::SERVICE_NAME,
        fr_wire::services::skills::METHOD_LIST,
        json!({"skills": [
            {"name": "rust-guidelines", "description": "Rust discipline", "whenToUse": null},
        ]}),
    );
    link.script(
        fr_wire::services::plugin_inventory::SERVICE_NAME,
        fr_wire::services::plugin_inventory::METHOD_LIST,
        json!({"entries": []}),
    );
    link.script(
        fr_wire::services::agent_presets::SERVICE_NAME,
        fr_wire::services::agent_presets::METHOD_COMPOSITIONS,
        json!({"agentPresets": [{"id": "minimal", "rows": [
            {"entryId": "tool-fs", "moduleName": "fr-tools", "enabled": true},
            {"entryId": "command-compact", "moduleName": "fr-commands", "enabled": true},
            {"entryId": "pty", "moduleName": "fr-shell", "enabled": true},
        ]}]}),
    );
    let minimal = CompletionHints {
        agent_preset: Some("minimal".to_owned()),
        ..CompletionHints::default()
    };
    let (items, _) = command_completion_items_with_hints(&host, "s1", "", &minimal);
    let labels: Vec<&str> = items.iter().map(|item| item.label.as_str()).collect();
    for hidden in [
        "/goal",
        "/plan",
        "/jobs",
        "/schedule",
        "/workflows",
        "/rust-guidelines",
    ] {
        assert!(
            !labels.contains(&hidden),
            "{hidden} must be hidden: {labels:?}"
        );
    }
    for shown in [
        "/compact",
        "/feedback",
        "/permission",
        "/terminal",
        "/details",
        "/model",
        "/preset",
    ] {
        assert!(labels.contains(&shown), "{shown} must stay: {labels:?}");
    }

    link.script(
        fr_wire::services::commands::SERVICE_NAME,
        fr_wire::services::commands::METHOD_LIST,
        json!({"commands": [
            {"name": "goal", "description": "Goal"},
            {"name": "plan", "description": "Plan"},
            {"name": "compact", "description": "Compact"},
            {"name": "feedback", "description": "Feedback"},
            {"name": "permission", "description": "Permission"},
        ]}),
    );
    link.script(
        fr_wire::services::skills::SERVICE_NAME,
        fr_wire::services::skills::METHOD_LIST,
        json!({"skills": [
            {"name": "rust-guidelines", "description": "Rust discipline", "whenToUse": null},
        ]}),
    );
    link.script(
        fr_wire::services::agent_presets::SERVICE_NAME,
        fr_wire::services::agent_presets::METHOD_COMPOSITIONS,
        json!({"agentPresets": [{"id": "standard", "rows": [
            {"entryId": "tool-fs", "moduleName": "fr-tools", "enabled": true},
            {"entryId": "command-compact", "moduleName": "fr-commands", "enabled": true},
            {"entryId": "command-goal", "moduleName": "fr-tools-builtin", "enabled": true},
            {"entryId": "plan-mode", "moduleName": "fr-ptc", "enabled": true},
            {"entryId": "tool-jobs", "moduleName": "fr-tools-builtin", "enabled": true},
            {"entryId": "tool-schedule", "moduleName": "fr-tools-builtin", "enabled": true},
            {"entryId": "tool-skill", "moduleName": "fr-tools-builtin", "enabled": true},
            {"entryId": "workflow-ptc", "moduleName": "fr-workflow-ptc", "enabled": true},
            {"entryId": "tool-bash", "moduleName": "fr-shell", "enabled": true},
        ]}]}),
    );
    let standard = CompletionHints {
        agent_preset: Some("standard".to_owned()),
        ..CompletionHints::default()
    };
    let (items, _) = command_completion_items_with_hints(&host, "s1", "", &standard);
    let labels: Vec<&str> = items.iter().map(|item| item.label.as_str()).collect();
    for shown in [
        "/goal",
        "/plan",
        "/compact",
        "/jobs",
        "/schedule",
        "/workflows",
        "/rust-guidelines",
    ] {
        assert!(labels.contains(&shown), "{shown} must show: {labels:?}");
    }
}

/// A boot-snapshotted disabled-module set filters the menu without
/// re-reading the on-disk patch view on every completion.
#[test]
fn supplied_disabled_modules_hide_commands_without_relisting_inventory() {
    let link = FakeLink::default();
    let host = HostLink::new(host_exports(&link));
    link.script(
        fr_wire::services::agent_presets::SERVICE_NAME,
        fr_wire::services::agent_presets::METHOD_COMPOSITIONS,
        json!({"agentPresets": [{"id": "standard", "rows": [
            {"entryId": "workflow-ptc", "moduleName": "fr-workflow-ptc", "enabled": true},
            {"entryId": "tool-workflow", "moduleName": "fr-tool-workflow", "enabled": true},
        ]}]}),
    );
    let hints = CompletionHints {
        agent_preset: Some("standard".to_owned()),
        disabled_modules: Some(std::sync::Arc::new(std::collections::BTreeSet::from([
            "fr-workflow-ptc".to_owned(),
        ]))),
        ..CompletionHints::default()
    };
    let (items, _) = command_completion_items_with_hints(&host, "s1", "workflows", &hints);
    let labels: Vec<&str> = items.iter().map(|item| item.label.as_str()).collect();
    assert!(!labels.contains(&"/workflows"), "{labels:?}");
    let calls = link.calls();
    assert!(
        !calls.iter().any(|(service, _, _)| {
            service == fr_wire::services::plugin_inventory::SERVICE_NAME
        }),
        "the snapshotted module set must bypass pluginInventory: {calls:?}"
    );
}

/// A refusing skills selector is reported instead of silently shrinking
/// the menu: the same wire break that hid every skill had no diagnostic.
#[test]
fn a_refused_skill_catalog_is_reported_not_swallowed() {
    let link = FakeLink::default();
    let host = HostLink::new(host_exports(&link));
    link.script(
        fr_wire::services::commands::SERVICE_NAME,
        fr_wire::services::commands::METHOD_LIST,
        json!({"commands": [{"name": "compact", "description": "Compact"}]}),
    );
    link.failures.lock().expect("failures").push((
        fr_wire::services::skills::SERVICE_NAME.to_owned(),
        fr_wire::services::skills::METHOD_LIST,
    ));

    let (items, diagnostic) = command_completion_items(&host, "s1", "");
    let diagnostic = diagnostic.expect("the refusal is reported");
    assert!(diagnostic.contains("skill catalog"), "{diagnostic}");
    // The command rows survive the skills refusal: one broken selector
    // must not empty the whole menu.
    let labels: Vec<&str> = items.iter().map(|item| item.label.as_str()).collect();
    assert!(labels.contains(&"/compact"), "{labels:?}");
}

#[test]
fn the_local_command_table_covers_clear_and_exit() {
    // The menu must advertise every local command, or an operator cannot
    // discover it; the settle face is the authority on what is local, so
    // each table row must be consumed by it.
    for (name, description) in LOCAL_COMMANDS {
        // `/attach` needs its path argument; every other advertised
        // command settles a bare invocation locally.
        let line = if *name == "attach" {
            "/attach /tmp/example".to_owned()
        } else {
            format!("/{name}")
        };
        let mut model = Model::new("s", "/tmp");
        let mut forwarded = 0;
        let (disposition, _) = settle_command_line(&mut model, &line, |_| forwarded += 1);
        assert_eq!(
            disposition,
            CommandDisposition::Consumed,
            "/{name} is advertised but not local"
        );
        assert_eq!(forwarded, 0, "/{name} must not reach the commands service");
        assert_ne!(*description, "");
    }
}

#[test]
fn clear_and_exit_appear_in_the_slash_menu() {
    for query in ["cl", "cle", "ex", "exi"] {
        assert!(
            LOCAL_COMMANDS
                .iter()
                .any(|(name, _)| local_command_row(name, "", query).is_some()),
            "no local row ranks for {query:?}"
        );
    }
    let clear = local_command_row("clear", "Start a new conversation", "cl").expect("clear ranks");
    assert_eq!(clear.1, "/clear");
    let exit = local_command_row("exit", "Exit Fly Rafter", "ex").expect("exit ranks");
    assert_eq!(exit.1, "/exit");
}

#[test]
fn export_writes_the_canonical_log_the_persistence_owner_renders() {
    let link = FakeLink::default();
    let canonical = "{\"type\":\"session\",\"version\":4,\"id\":\"s-export\"}TRAILING";
    link.script(
        fr_wire::services::session_persistence::SERVICE_NAME,
        fr_wire::services::session_persistence::METHOD_PERSISTED_EXPORT_TEXT,
        json!({ "text": canonical.replace("TRAILING", "\n") }),
    );
    let exports = host_exports(&link);
    let host = HostLink::new(exports);
    let model = Model::new("s-export", "/work");
    let (notice, ok) = export_session(&host, &model);
    let root = std::env::temp_dir().join("fr-session-s-export");
    let path = root.join("session.v4.jsonl");
    let text = std::fs::read_to_string(&path).expect("the export file exists");
    let _ = std::fs::remove_dir_all(&root);
    assert!(ok, "{notice}");
    assert_eq!(
        text,
        canonical.replace("TRAILING", "\n"),
        "the written bytes are exactly the persistence owner's canonical text"
    );
    // The TUI never rebuilds the header itself: it must ask the
    // persistence owner for the export selector, not the cold read. The
    // lineage walk is the only other call an attachment-free export makes.
    assert_eq!(
        link.calls(),
        vec![
            (
                fr_wire::services::session_persistence::SERVICE_NAME.to_owned(),
                fr_wire::services::session_persistence::METHOD_PERSISTED_EXPORT_TEXT,
                json!({ "id": "s-export" }),
            ),
            (
                fr_wire::services::subagents::SERVICE_NAME.to_owned(),
                fr_wire::services::subagents::METHOD_LIST_DESCENDANTS,
                json!({ "rootSessionId": "s-export" }),
            ),
        ],
        "the export rides the canonical-text selector and the lineage walk"
    );
}

/// The sanitized segment is what the directory actually lands under: an
/// id carrying `../` never writes outside the temp directory.
#[test]
fn export_lands_under_the_sanitized_segment() {
    let link = FakeLink::default();
    link.script(
        fr_wire::services::session_persistence::SERVICE_NAME,
        fr_wire::services::session_persistence::METHOD_PERSISTED_EXPORT_TEXT,
        json!({ "text": "{\"type\":\"session\"}\n" }),
    );
    let exports = host_exports(&link);
    let host = HostLink::new(exports);
    let model = Model::new("../../escape", "/work");
    let (notice, ok) = export_session(&host, &model);
    let sanitized = std::env::temp_dir().join("fr-session-______escape");
    let escaped = std::env::temp_dir().join("../../escape");
    let landed =
        std::fs::read_to_string(sanitized.join("session.v4.jsonl")).expect("sanitized log");
    let _ = std::fs::remove_dir_all(&sanitized);
    assert!(ok, "{notice}");
    assert_eq!(landed, "{\"type\":\"session\"}\n");
    assert!(
        !escaped.exists(),
        "an id carrying dot segments never writes outside the temp directory"
    );
}

#[test]
fn export_keeps_the_session_when_the_persistence_face_refuses() {
    let link = FakeLink::default();
    link.failures.lock().expect("failures").push((
        fr_wire::services::session_persistence::SERVICE_NAME.to_owned(),
        fr_wire::services::session_persistence::METHOD_PERSISTED_EXPORT_TEXT,
    ));
    let exports = host_exports(&link);
    let host = HostLink::new(exports);
    let model = Model::new("s-nolog", "/work");
    let (notice, ok) = export_session(&host, &model);
    assert!(!ok, "{notice}");
    assert!(notice.contains("Export failed"), "{notice}");
    assert!(
        !std::env::temp_dir().join("fr-session-s-nolog").exists(),
        "a refused export must not leave a partial tree"
    );
}

/// The archive is the dsh layout: descendant logs under
/// `subagents/<id>/`, referenced images under `media/`, and referenced
/// files under `files/<prefix>/<digest>/`.
#[test]
fn export_writes_descendant_logs_under_their_own_directories() {
    let link = FakeLink::default();
    link.script(
        fr_wire::services::session_persistence::SERVICE_NAME,
        fr_wire::services::session_persistence::METHOD_PERSISTED_EXPORT_TEXT,
        json!({ "text": "{\"type\":\"session\",\"version\":4,\"id\":\"s-tree\"}\n" }),
    );
    link.script(
        fr_wire::services::subagents::SERVICE_NAME,
        fr_wire::services::subagents::METHOD_LIST_DESCENDANTS,
        json!({ "entries": [
            { "kind": "child", "id": "child-1", "label": "c", "status": "inactive" },
            { "kind": "diagnostic", "id": "broken", "reason": "unavailable" },
            { "kind": "child", "id": "child-2", "label": "d", "status": "inactive" },
        ] }),
    );
    for id in ["child-1", "child-2"] {
        link.script(
            fr_wire::services::session_persistence::SERVICE_NAME,
            fr_wire::services::session_persistence::METHOD_PERSISTED_EXPORT_TEXT,
            json!({ "text": format!("{{\"type\":\"session\",\"id\":\"{id}\"}}\n") }),
        );
    }
    let exports = host_exports(&link);
    let host = HostLink::new(exports);
    let model = Model::new("s-tree", "/work");
    let (notice, ok) = export_session(&host, &model);
    let root = std::env::temp_dir().join("fr-session-s-tree");
    let child_log = std::fs::read_to_string(
        root.join("subagents")
            .join("child-1")
            .join("session.v4.jsonl"),
    )
    .expect("the descendant log lands under its own directory");
    let second = root
        .join("subagents")
        .join("child-2")
        .join("session.v4.jsonl");
    let second_exists = second.is_file();
    let diagnostic_exists = root.join("subagents").join("broken").exists();
    let _ = std::fs::remove_dir_all(&root);
    assert!(ok, "{notice}");
    assert_eq!(
        child_log, "{\"type\":\"session\",\"id\":\"child-1\"}\n",
        "the descendant log is the canonical text"
    );
    assert!(second_exists, "every child row exports its own log");
    assert!(notice.contains("3 log(s)"), "{notice}");
    assert!(
        !diagnostic_exists,
        "a diagnostic row is not a session and exports no log"
    );
}

/// Every attachment a log references lands under its dsh path, read
/// through the attachments face with integrity verification.
#[test]
fn export_writes_referenced_images_and_files() {
    let link = FakeLink::default();
    let image_id = "sha256:aa11";
    let file_digest = "ab".repeat(32);
    let file_id = format!("sha256:{file_digest}");
    let user_event = json!({
        "type": "user/message",
        "seq": 0,
        "time": 1,
        "data": {
            "content": [
                { "type": "text", "text": "look" },
                {
                    "type": "image",
                    "attachment": {
                        "attachmentId": image_id,
                        "mediaType": "image/png",
                        "bytes": 4,
                        "width": 1,
                        "height": 1,
                    },
                },
                {
                    "type": "file",
                    "attachment": {
                        "attachmentId": file_id,
                        "name": "notes.txt",
                        "bytes": 7,
                    },
                },
            ],
        },
    });
    link.script(
        fr_wire::services::session_persistence::SERVICE_NAME,
        fr_wire::services::session_persistence::METHOD_PERSISTED_EXPORT_TEXT,
        json!({ "text": format!(
            "{{\"type\":\"session\",\"version\":4,\"id\":\"s-att\"}}\n{}\n",
            serde_json::to_string(&user_event).expect("json")
        ) }),
    );
    link.script(
        fr_wire::services::attachments::SERVICE_NAME,
        fr_wire::services::attachments::METHOD_READ_IMAGE,
        json!({
            "ref": {
                "attachmentId": image_id,
                "mediaType": "image/png",
                "bytes": 4,
                "width": 1,
                "height": 1,
            },
            "data": fr_wire::base64::encode_base64(b"\x89PNG"),
        }),
    );
    link.script(
        fr_wire::services::attachments::SERVICE_NAME,
        fr_wire::services::attachments::METHOD_READ_FILE,
        json!({
            "ref": { "attachmentId": file_id, "name": "notes.txt", "bytes": 7 },
            "data": fr_wire::base64::encode_base64(b"payload"),
        }),
    );
    let exports = host_exports(&link);
    let host = HostLink::new(exports);
    let model = Model::new("s-att", "/work");
    let (notice, ok) = export_session(&host, &model);
    let root = std::env::temp_dir().join("fr-session-s-att");
    let image = std::fs::read(root.join("media").join(format!("{image_id}.png")))
        .expect("the referenced image lands under media");
    let file = std::fs::read(
        root.join("files")
            .join("ab")
            .join(&file_digest)
            .join("notes.txt"),
    )
    .expect("the referenced file lands under files");
    let _ = std::fs::remove_dir_all(&root);
    assert!(ok, "{notice}");
    assert_eq!(image, b"\x89PNG");
    assert_eq!(file, b"payload");
    assert!(notice.contains("1 image(s)"), "{notice}");
    assert!(notice.contains("1 file(s)"), "{notice}");
}

/// A descendant whose log cannot be read aborts the export: a silent
/// hole in an archive is worse than a refusal.
#[test]
fn export_refuses_when_a_descendant_log_is_unreadable() {
    let link = FakeLink::default();
    link.script(
        fr_wire::services::session_persistence::SERVICE_NAME,
        fr_wire::services::session_persistence::METHOD_PERSISTED_EXPORT_TEXT,
        json!({ "text": "{\"type\":\"session\"}\n" }),
    );
    link.script(
        fr_wire::services::subagents::SERVICE_NAME,
        fr_wire::services::subagents::METHOD_LIST_DESCENDANTS,
        json!({ "entries": [{ "kind": "child", "id": "gone", "label": "g", "status": "inactive" }] }),
    );
    link.script(
        fr_wire::services::session_persistence::SERVICE_NAME,
        fr_wire::services::session_persistence::METHOD_PERSISTED_EXPORT_TEXT,
        json!({}),
    );
    let exports = host_exports(&link);
    let host = HostLink::new(exports);
    let model = Model::new("s-hole", "/work");
    let (notice, ok) = export_session(&host, &model);
    let root = std::env::temp_dir().join("fr-session-s-hole");
    let _ = std::fs::remove_dir_all(&root);
    assert!(!ok, "{notice}");
    assert!(notice.contains("subagent \"gone\""), "{notice}");
}

/// A referenced attachment the store refuses never exports forged bytes:
/// the archive fails loudly instead of writing a short or empty entry.
#[test]
fn export_refuses_when_a_referenced_attachment_is_unreadable() {
    let link = FakeLink::default();
    let file_id = format!("sha256:{}", "cd".repeat(32));
    let user_event = json!({
        "type": "user/message",
        "seq": 0,
        "time": 1,
        "data": {
            "content": [{
                "type": "file",
                "attachment": { "attachmentId": file_id, "name": "gone.bin", "bytes": 3 },
            }],
        },
    });
    link.script(
        fr_wire::services::session_persistence::SERVICE_NAME,
        fr_wire::services::session_persistence::METHOD_PERSISTED_EXPORT_TEXT,
        json!({ "text": format!(
            "{{\"type\":\"session\"}}\n{}\n",
            serde_json::to_string(&user_event).expect("json")
        ) }),
    );
    // No script for METHOD_READ_FILE: the fake answers `{}`, which has
    // no `data` field, so the read is a refusal.
    let exports = host_exports(&link);
    let host = HostLink::new(exports);
    let model = Model::new("s-badfile", "/work");
    let (notice, ok) = export_session(&host, &model);
    let root = std::env::temp_dir().join("fr-session-s-badfile");
    let _ = std::fs::remove_dir_all(&root);
    assert!(!ok, "{notice}");
    assert!(notice.contains("could not be read"), "{notice}");
}

/// A host-controlled session id cannot shape the export path: every
/// character outside `[A-Za-z0-9_-]` becomes `_`, so `../` and
/// separators stay inside the temp directory (the dsh
/// `safeSessionIdSegment` rule).
#[test]
fn export_path_segment_neutralizes_untrusted_ids() {
    assert_eq!(export_path_segment("s-export"), "s-export");
    assert_eq!(export_path_segment("abc_123-XYZ"), "abc_123-XYZ");
    // Dots and separators are both neutralized: `..` cannot survive as
    // a parent-directory hop.
    assert_eq!(export_path_segment("../../etc/passwd"), "______etc_passwd");
    assert_eq!(export_path_segment("a/b\\c"), "a_b_c");
    assert_eq!(export_path_segment(""), "");
}

/// The Frames filter is keyed on the batch's session: a subagent
/// child's stream never folds into the parent's live buffer.
#[test]
fn coalesce_merges_only_adjacent_same_session_frames() {
    use fr_agent_loop::assistant_stream::AssistantStreamFrame;
    use fr_wire::stream::{KnownStreamChunk, StreamChunk};
    let chunk = |text: &str| AssistantStreamFrame::Chunk {
        attempt_id: fr_wire::ids::LlmAttemptId::new("a"),
        revision: 1,
        index: 0,
        time: 1,
        chunk: Box::new(StreamChunk::Known(KnownStreamChunk::TextDelta {
            index: 0,
            text: text.to_owned(),
        })),
    };
    let frames = |text: &str| BusEvent::Frames {
        session_id: "s".to_owned(),
        frames: Box::new(vec![chunk(text)]),
    };
    let frame_count = |event: &BusEvent| match event {
        BusEvent::Frames { frames, .. } => frames.len(),
        _ => 0,
    };
    // Two same-session batches merge into one entry, in order.
    let mut tail = frames("one");
    assert!(coalesce_bus(&mut tail, frames("two")).is_none());
    let BusEvent::Frames { frames: merged, .. } = &tail else {
        panic!("frames");
    };
    assert_eq!(merged.len(), 2, "adjacent same-session frames merge");
    // A different session never merges.
    let mut tail = frames("one");
    let other = BusEvent::Frames {
        session_id: "t".to_owned(),
        frames: Box::new(vec![chunk("two")]),
    };
    assert!(
        coalesce_bus(&mut tail, other).is_some(),
        "foreign session stays separate"
    );
    assert_eq!(
        frame_count(&tail),
        1,
        "the tail is untouched on a foreign session"
    );
    // A non-frame event never merges into a frame tail.
    let mut tail = frames("one");
    let status = BusEvent::Status {
        session_id: "s".to_owned(),
        status: "idle".to_owned(),
    };
    assert!(
        coalesce_bus(&mut tail, status).is_some(),
        "a status never merges"
    );
    assert_eq!(frame_count(&tail), 1, "the frame tail is untouched");
}

#[test]
fn frames_from_a_foreign_session_never_reach_the_parent_view() {
    use fr_agent_loop::assistant_stream::AssistantStreamFrame;
    use fr_wire::stream::{KnownStreamChunk, StreamChunk};
    let mut core = UiCore::new("parent", "/work", None, None);
    let chunk = |text: &str, attempt: &str| AssistantStreamFrame::Chunk {
        attempt_id: fr_wire::ids::LlmAttemptId::new(attempt),
        revision: 1,
        index: 0,
        time: 1_700_000_000_000,
        chunk: Box::new(StreamChunk::Known(KnownStreamChunk::ReasoningDelta {
            index: 0,
            text: text.to_owned(),
        })),
    };
    // A child's whole attempt lands first: no parent view exists yet,
    // so its Start must not open one either.
    core.apply_bus(BusEvent::Frames {
        session_id: "child".to_owned(),
        frames: Box::new(vec![
            AssistantStreamFrame::Start {
                attempt_id: fr_wire::ids::LlmAttemptId::new("child:1"),
                revision: 1,
                turn: 1,
                step: 1,
            },
            chunk("child reasoning", "child:1"),
        ]),
    });
    assert!(
        core.model.stream.is_none(),
        "a foreign session's Start must not open the parent's buffer"
    );
    // The parent's own frames still flow.
    core.apply_bus(BusEvent::Frames {
        session_id: "parent".to_owned(),
        frames: Box::new(vec![
            AssistantStreamFrame::Start {
                attempt_id: fr_wire::ids::LlmAttemptId::new("parent:1"),
                revision: 1,
                turn: 1,
                step: 1,
            },
            chunk("parent reasoning", "parent:1"),
        ]),
    });
    let stream = core
        .model
        .stream
        .as_ref()
        .expect("the parent buffer opened");
    assert_eq!(stream.reasoning, "parent reasoning");
    assert!(
        !stream.reasoning.contains("child"),
        "the child's deltas never joined the parent buffer"
    );
}

#[test]
fn show_reasoning_config_resolves_with_the_default() {
    assert!(resolve_show_reasoning(None));
    assert!(resolve_show_reasoning(Some(&json!({}))));
    assert!(resolve_show_reasoning(Some(
        &json!({"show-reasoning": true})
    )));
    assert!(!resolve_show_reasoning(Some(
        &json!({"show-reasoning": false})
    )));
    // A non-boolean keeps the default (the rail rejects it at assembly).
    assert!(resolve_show_reasoning(Some(
        &json!({"show-reasoning": "yes"})
    )));
}

#[test]
fn display_config_resolves_padding_output_pad_and_hardware_cursor() {
    assert_eq!(resolve_editor_padding_x(None), 0);
    assert_eq!(resolve_editor_padding_x(Some(&json!({}))), 0);
    assert_eq!(
        resolve_editor_padding_x(Some(&json!({"editor-padding-x": 2}))),
        2
    );
    assert_eq!(
        resolve_editor_padding_x(Some(&json!({"editor-padding-x": 9}))),
        3,
        "padding is clamped to pi's 0..=3 range"
    );
    assert_eq!(resolve_output_pad(None), 1);
    assert_eq!(resolve_output_pad(Some(&json!({"output-pad": 0}))), 0);
    assert_eq!(resolve_output_pad(Some(&json!({"output-pad": 7}))), 1);
    assert!(!resolve_show_hardware_cursor(None));
    assert!(resolve_show_hardware_cursor(Some(&json!({
        "show-hardware-cursor": true
    }))));
    assert_eq!(resolve_autocomplete_max_visible(None), 5);
    assert_eq!(
        resolve_autocomplete_max_visible(Some(&json!({"autocomplete-max-visible": 9}))),
        9
    );
    assert_eq!(
        resolve_autocomplete_max_visible(Some(&json!({"autocomplete-max-visible": 1}))),
        3
    );
    assert_eq!(
        resolve_autocomplete_max_visible(Some(&json!({"autocomplete-max-visible": 99}))),
        20
    );
    assert_eq!(resolve_terminal_scrollback(None), 4000);
    assert_eq!(
        resolve_terminal_scrollback(Some(&json!({"terminal-scrollback": 1000}))),
        1000
    );
    assert_eq!(
        resolve_terminal_scrollback(Some(&json!({"terminal-scrollback": 1}))),
        500
    );
    assert_eq!(
        resolve_terminal_scrollback(Some(&json!({"terminal-scrollback": 999_999}))),
        50_000
    );
}

#[test]
fn screen_and_exit_transcript_config_resolve_with_defaults() {
    assert!(resolve_alternate_screen(None));
    assert!(resolve_alternate_screen(Some(&json!({}))));
    assert!(!resolve_alternate_screen(Some(
        &json!({"alternate-screen": false})
    )));
    assert!(!resolve_exit_transcript(None));
    assert!(resolve_exit_transcript(Some(
        &json!({"exit-transcript": true})
    )));
    assert!(!resolve_alternate_screen(Some(
        &json!({"tui-mode": "regular"})
    )));
    assert!(resolve_alternate_screen(Some(
        &json!({"tui-mode": "fullscreen"})
    )));
    assert_eq!(resolve_exit_output(None), ExitOutput::None);
    assert_eq!(
        resolve_exit_output(Some(&json!({"exit-transcript": false}))),
        ExitOutput::None
    );
    assert_eq!(
        resolve_exit_output(Some(&json!({"fullscreen-exit-output": "resume-hint"}))),
        ExitOutput::ResumeHint
    );
    assert_eq!(
        resolve_exit_output(Some(&json!({"fullscreen-exit-output": "transcript"}))),
        ExitOutput::Transcript
    );
}

#[test]
fn plain_transcript_contains_conversation_blocks() {
    let mut model = Model::new("s", "/work");
    model
        .blocks
        .push(Block::User("hello https://example.com".to_owned()));
    model.blocks.push(Block::Assistant("the answer".to_owned()));
    let transcript = model.plain_transcript();
    assert!(transcript.contains("› hello"), "{transcript}");
    assert!(transcript.contains("the answer"), "{transcript}");
    assert!(transcript.contains("\x1b]133;A\x07"), "prompt start marker");
    assert!(transcript.contains("\x1b]133;D\x07"), "output end marker");
    assert!(
        transcript.contains("\x1b]8;;https://example.com\x1b\\https://example.com\x1b]8;;\x1b\\"),
        "exit transcript wraps URLs in OSC 8: {transcript}"
    );
}

#[test]
fn theme_config_resolves_defaults_and_rejects_unknown_spellings() {
    assert_eq!(resolve_theme(None), Theme::Auto);
    assert_eq!(resolve_theme(Some(&json!({}))), Theme::Auto);
    assert_eq!(
        resolve_theme(Some(&json!({"theme": "light"}))),
        Theme::Light
    );
    assert_eq!(resolve_theme(Some(&json!({"theme": "dark"}))), Theme::Dark);
    assert_eq!(resolve_theme(Some(&json!({"theme": "auto"}))), Theme::Auto);
    assert_eq!(resolve_theme(Some(&json!({"theme": "neon"}))), Theme::Auto);
}
/// The facts document (app/model/entryConfig) gates show-reasoning from
/// the DECLARED row config preserved under `entryConfig` — the host
/// overwrites the slot config wholesale, so reading the raw config
/// would always answer true and defeat the spec's
/// "初值 = TUI 行 config 键 show-reasoning" MUST (foundation.md
/// item 13). A bare config document (no `app` key) is used as-is.
#[test]
fn setup_reads_show_reasoning_from_entry_config_section() {
    let link = FakeLink::default();
    let host = host_exports(&link);
    let facts = serde_json::json!({
        "app": ["run"],
        "model": {"provider": "deepseek-official", "model": "m"},
        "entryConfig": {"show-reasoning": false}
    });
    let bytes = serde_json::to_vec(&facts).expect("facts serialize");
    // SAFETY: the fake vtable stays alive for the activation; the bytes
    // live through the call.
    let handle = unsafe { setup(std::ptr::from_ref(&host), bytes.as_ptr(), bytes.len()) };
    assert!(!handle.is_null(), "activation commits");
    // The gate was seeded at setup; read it through the returned state.
    let state = unsafe {
        // SAFETY: the handle is the Box<ShellState> setup allocated —
        // a valid, aligned ShellState for the process lifetime.
        &*(handle.cast::<ShellState>())
    };
    let show_reasoning = state.show_reasoning.lock().expect("gate lock");
    assert!(
        !*show_reasoning,
        "the declared entryConfig show-reasoning=false must seed the gate"
    );
    drop(show_reasoning);
    // SAFETY: the handle is the Box<ShellState> setup allocated;
    // reclaiming it drops the state once.
    drop(unsafe { Box::from_raw(handle.cast::<ShellState>()) });
}

/// A bare config document (no `app` key — a direct patch row or unit
/// test) is consumed as-is: show-reasoning=false still lands.
#[test]
fn setup_reads_show_reasoning_from_a_bare_config_document() {
    let link = FakeLink::default();
    let host = host_exports(&link);
    let bare = serde_json::json!({"show-reasoning": false});
    let bytes = serde_json::to_vec(&bare).expect("config serialize");
    // SAFETY: the fake vtable stays alive for the activation; the bytes
    // live through the call.
    let handle = unsafe { setup(std::ptr::from_ref(&host), bytes.as_ptr(), bytes.len()) };
    assert!(!handle.is_null(), "activation commits");
    let state = unsafe {
        // SAFETY: the handle is the Box<ShellState> setup allocated.
        &*(handle.cast::<ShellState>())
    };
    let show_reasoning = state.show_reasoning.lock().expect("gate lock");
    assert!(!*show_reasoning, "the bare config seeds the gate");
    drop(show_reasoning);
    // SAFETY: the handle is the Box<ShellState> setup allocated;
    // reclaiming it drops the state once.
    drop(unsafe { Box::from_raw(handle.cast::<ShellState>()) });
}

#[test]
fn model_picker_offers_every_route_and_selects_the_current_one() {
    let link = FakeLink::default();
    let host = HostLink::new(host_exports(&link));
    link.script(
        fr_wire::services::llm::SERVICE_NAME,
        fr_wire::services::llm::METHOD_LIST_PROVIDERS,
        json!({"providers": [{"id": "deepseek-official", "name": "DeepSeek"}]}),
    );
    link.script(
        fr_wire::services::llm::SERVICE_NAME,
        fr_wire::services::llm::METHOD_LIST_MODELS,
        json!({"models": [
            {"id": "deepseek-flash", "name": "DeepSeek Flash"},
            {"id": "deepseek-pro", "name": "DeepSeek Pro"},
        ]}),
    );
    let mut model = Model::new("s1", "/work");
    model.provider = Some("deepseek-official".to_owned());
    model.model = Some("deepseek-flash".to_owned());
    model.reasoning_effort = Some("high".to_owned());
    let mut picker = model_picker(&host, &model).expect("picker");
    assert_eq!(picker.kind, crate::picker::PickerKind::Model);
    assert_eq!(picker.rows.len(), 2);
    let selected = picker
        .selected_row()
        .expect("the current route is selected");
    assert_eq!(selected.value, "deepseek-official/deepseek-flash");
    assert!(selected.current);
    assert!(
        selected.detail.contains("effort high"),
        "the current row carries the active effort: {}",
        selected.detail
    );
    assert!(
        picker.rows.iter().any(|row| row.label == "DeepSeek Pro"
            && row.detail.contains("deepseek-official/deepseek-pro")),
        "{:?}",
        picker.rows
    );
    // Typing narrows the list without the operator spelling the route.
    for character in "pro".chars() {
        picker.push_char(character);
    }
    assert_eq!(
        picker.confirm().map(|choice| choice.value),
        Some("deepseek-official/deepseek-pro".to_owned())
    );
}

#[test]
fn effort_picker_offers_declared_efforts_with_the_default_current() {
    let link = FakeLink::default();
    let host = HostLink::new(host_exports(&link));
    link.script(
        fr_wire::services::llm::SERVICE_NAME,
        fr_wire::services::llm::METHOD_RESOLVE_MODEL_INFO,
        json!({"reasoning": {
            "efforts": [
                {"id": "high", "name": "High"},
                {"id": "max", "name": "Max"},
            ],
            "defaultEffort": "high",
        }}),
    );
    let model = Model::new("s1", "/work");
    let mut picker = effort_picker(&host, &model, "deepseek-official", "deepseek-flash")
        .expect("metadata resolves")
        .expect("efforts exist");
    assert_eq!(picker.kind, crate::picker::PickerKind::Effort);
    assert_eq!(
        picker.target,
        Some(("deepseek-official".to_owned(), "deepseek-flash".to_owned()))
    );
    assert_eq!(picker.rows.len(), 2);
    assert_eq!(
        picker.selected_row().map(|row| row.value.as_str()),
        Some("high"),
        "the declared default is preselected"
    );
    assert!(picker.selected_row().is_some_and(|row| row.current));
    picker.move_down();
    let choice = picker.confirm().expect("confirm");
    assert_eq!(choice.value, "max");
    assert_eq!(choice.target, picker.target);
}

#[test]
fn select_model_without_an_explicit_effort_resolves_the_route_default() {
    let link = FakeLink::default();
    let host = HostLink::new(host_exports(&link));
    link.script(
        fr_wire::services::llm::SERVICE_NAME,
        fr_wire::services::llm::METHOD_LIST_PROVIDERS,
        json!({"providers": [{"id": "deepseek-official", "name": "DeepSeek"}]}),
    );
    link.script(
        fr_wire::services::llm::SERVICE_NAME,
        fr_wire::services::llm::METHOD_LIST_MODELS,
        json!({"models": [{"id": "deepseek-pro", "name": "DeepSeek Pro"}]}),
    );
    link.script(
        fr_wire::services::llm::SERVICE_NAME,
        fr_wire::services::llm::METHOD_RESOLVE_MODEL_INFO,
        json!({
            "context": {"contextWindow": 128_000},
            "reasoning": {"defaultEffort": "high"},
        }),
    );
    let mut model = Model::new("s1", "/work");
    let choice = crate::details::ModelChoice {
        provider: "deepseek-official".to_owned(),
        model: "deepseek-pro".to_owned(),
        reasoning_effort: None,
    };
    select_model(&host, &mut model, &choice, false).expect("selection applies");
    assert_eq!(model.reasoning_effort.as_deref(), Some("high"));
    let calls = link.calls();
    assert!(calls.iter().any(|(service, method, payload)| {
        service == fr_wire::services::agent::SERVICE_NAME
            && *method == fr_wire::services::agent::METHOD_SET_OPTIONS
            && payload.get("reasoningEffort").is_none()
    }));
}

#[test]
fn select_model_applies_the_live_options_and_durable_pick() {
    let link = FakeLink::default();
    let host = HostLink::new(host_exports(&link));
    link.script(
        fr_wire::services::llm::SERVICE_NAME,
        fr_wire::services::llm::METHOD_LIST_PROVIDERS,
        json!({"providers": [{"id": "deepseek-official", "name": "DeepSeek"}]}),
    );
    link.script(
        fr_wire::services::llm::SERVICE_NAME,
        fr_wire::services::llm::METHOD_LIST_MODELS,
        json!({"models": [{"id": "deepseek-pro", "name": "DeepSeek Pro"}]}),
    );
    link.script(
        fr_wire::services::llm::SERVICE_NAME,
        fr_wire::services::llm::METHOD_RESOLVE_MODEL_INFO,
        json!({"context": {"contextWindow": 128_000}}),
    );
    let mut model = Model::new("s1", "/work");
    model.ctx_window = 999;
    let choice = crate::details::ModelChoice {
        provider: "deepseek-official".to_owned(),
        model: "deepseek-pro".to_owned(),
        reasoning_effort: Some("max".to_owned()),
    };
    let notice = select_model(&host, &mut model, &choice, false).expect("selection applies");
    assert!(notice.contains("Applies from the next request"), "{notice}");
    assert_eq!(model.provider.as_deref(), Some("deepseek-official"));
    assert_eq!(model.model.as_deref(), Some("deepseek-pro"));
    assert_eq!(model.reasoning_effort.as_deref(), Some("max"));
    assert_eq!(model.ctx_window, 128_000);
    let calls = link.calls();
    assert!(calls.iter().any(|(service, method, payload)| {
        service == fr_wire::services::agent::SERVICE_NAME
            && *method == fr_wire::services::agent::METHOD_SET_OPTIONS
            && payload["provider"] == json!("deepseek-official")
            && payload["reasoningEffort"] == json!("max")
    }));
    assert!(calls.iter().any(|(service, method, payload)| {
        service == fr_wire::services::session_persistence::SERVICE_NAME
            && *method == fr_wire::services::session_persistence::METHOD_SESSION_APPEND
            && payload["type"] == json!("model/selection")
            && payload["data"]["model"] == json!("deepseek-pro")
    }));
    // An unregistered provider is refused BEFORE the live options write.
    link.script(
        fr_wire::services::llm::SERVICE_NAME,
        fr_wire::services::llm::METHOD_LIST_PROVIDERS,
        json!({"providers": [{"id": "deepseek-official", "name": "DeepSeek"}]}),
    );
    let bogus = crate::details::ModelChoice {
        provider: "nope".to_owned(),
        model: "x".to_owned(),
        reasoning_effort: None,
    };
    let error = select_model(&host, &mut model, &bogus, false).expect_err("unknown provider");
    assert!(
        error.contains("provider \"nope\" is not registered"),
        "{error}"
    );
    assert!(!link.calls().iter().any(|(service, method, payload)| {
        service == fr_wire::services::agent::SERVICE_NAME
            && *method == fr_wire::services::agent::METHOD_SET_OPTIONS
            && payload["provider"] == json!("nope")
    }));
}

#[test]
fn context_pressure_projection_drives_the_footer_numerator() {
    let link = FakeLink::default();
    let host = HostLink::new(host_exports(&link));
    link.script(
        fr_wire::services::session_projections::SERVICE_NAME,
        fr_wire::services::session_projections::METHOD_STATE_OF,
        json!({"state": {"pressureTokens": 32000, "sampledSurfaceTokens": 1000, "surfaceTokens": 2000, "contextWindow": 128_000}}),
    );
    link.script(
        fr_wire::services::token_meter::SERVICE_NAME,
        fr_wire::services::token_meter::METHOD_VIEW_CONTEXT_PRESSURE,
        json!({"value": {"pressureTokens": 32000, "projectedTokens": 33000, "contextWindow": 128_000}}),
    );
    let mut model = Model::new("s1", "/work");
    model.ctx_window = 128_000;
    model.ctx_used = 400;
    crate::backfill::resolve_context_pressure(&host, &mut model);
    assert_eq!(model.ctx_pressure, Some(32_000));
    assert_eq!(model.ctx_projected, Some(33_000));
    assert_eq!(model.context_used_tokens(), Some(33_000));
    let percent = model.context_percent().expect("percent");
    assert!(
        (percent - (100.0 * 33_000.0 / 128_000.0)).abs() < 0.01,
        "{percent}"
    );
    let calls = link.calls();
    assert!(calls.iter().any(|(service, method, payload)| {
        service == fr_wire::services::session_projections::SERVICE_NAME
            && *method == fr_wire::services::session_projections::METHOD_STATE_OF
            && payload["key"] == json!("contextPressure")
    }));
}

#[test]
fn token_meter_measurement_drives_the_footer_numerator() {
    let link = FakeLink::default();
    let host = HostLink::new(host_exports(&link));
    link.script(
        fr_wire::services::token_meter::SERVICE_NAME,
        fr_wire::services::token_meter::METHOD_MEASURE,
        json!({"totalTokens": 550_000, "surfaceTokens": 540_000}),
    );
    let mut model = Model::new("s1", "/work");
    model.ctx_window = 1_000_000;
    model.ctx_used = 400;
    model.ctx_pressure = Some(32_000);
    model.ctx_projected = Some(33_000);
    crate::backfill::resolve_context_pressure(&host, &mut model);
    assert_eq!(model.ctx_measured, Some(550_000));
    assert_eq!(model.context_used_tokens(), Some(550_000));
    let percent = model.context_percent().expect("percent");
    assert!((percent - 55.0).abs() < 0.01, "{percent}");
    let calls = link.calls();
    assert!(calls.iter().any(|(service, method, payload)| {
        service == fr_wire::services::token_meter::SERVICE_NAME
            && *method == fr_wire::services::token_meter::METHOD_MEASURE
            && payload["id"] == json!("s1")
            && payload["includeNodes"] == json!(false)
    }));
}

#[test]
fn status_notice_reports_the_authoritative_status_and_usage() {
    let link = FakeLink::default();
    let host = HostLink::new(host_exports(&link));
    link.script(
        fr_wire::services::agent::SERVICE_NAME,
        fr_wire::services::agent::METHOD_STATUS,
        json!({"status": "idle", "provider": "deepseek-official", "model": "deepseek-flash"}),
    );
    link.script(
        fr_wire::services::session_projections::SERVICE_NAME,
        fr_wire::services::session_projections::METHOD_STATE_OF,
        json!({"state": {"breakdown": {
            "systemTokens": 10, "toolsTokens": 20, "messageTokens": 30,
        }}}),
    );
    link.script(
        fr_wire::services::token_meter::SERVICE_NAME,
        fr_wire::services::token_meter::METHOD_VIEW_CONTEXT_BREAKDOWN,
        json!({"value": {"systemTokens": 10, "toolsTokens": 20, "messageTokens": 30}}),
    );
    let mut model = Model::new("s1", "/work");
    model.title = Some("A title".to_owned());
    model.provider = Some("deepseek-official".to_owned());
    model.model = Some("deepseek-flash".to_owned());
    model.reasoning_effort = Some("high".to_owned());
    model.agent_preset = Some("standard".to_owned());
    model.turn = 3;
    model.usage_in = 100;
    model.usage_out = 20;
    model.usage_cache_read = 100;
    model.ctx_used = 250;
    model.ctx_window = 1_000;
    model.plan_active = true;
    model.goal_phase = Some("active".to_owned());
    let text = status_notice(&host, &model);
    assert!(text.contains("session      s1"), "{text}");
    assert!(text.contains("title        A title"), "{text}");
    assert!(
        text.contains("route        deepseek-official/deepseek-flash"),
        "{text}"
    );
    assert!(text.contains("effort high"), "{text}");
    assert!(text.contains("status       idle · turn 3"), "{text}");
    assert!(text.contains("tokens       in 100 · out 20"), "{text}");
    assert!(text.contains("25%"), "{text}");
    assert!(
        text.contains("ctx split    system 10 · tools 20 · messages 30"),
        "{text}"
    );
    assert!(text.contains("plan mode    active"), "{text}");
    assert!(text.contains("goal         active"), "{text}");
    // A route with no declared window renders the used count, never a
    // fabricated percentage (and never the raw "{}" placeholder).
    let mut no_window = model;
    no_window.ctx_window = 0;
    no_window.ctx_used = 42;
    let text = status_notice(&host, &no_window);
    assert!(text.contains("used 42 · window not declared"), "{text}");
    assert!(!text.contains("{}"), "{text}");
}

#[test]
fn resume_picker_filters_subagents_and_titles_cold_rows_from_the_cache() {
    let link = FakeLink::default();
    let host = HostLink::new(host_exports(&link));
    let header = |id: &str, created: i64, extra: Value| {
        let mut value = json!({
            "version": 4, "id": id, "createdAt": created,
            "cwd": "/work", "isSeeded": false,
        });
        value
            .as_object_mut()
            .expect("object")
            .extend(extra.as_object().expect("object").clone());
        value
    };
    link.script(
        fr_wire::services::session_persistence::SERVICE_NAME,
        fr_wire::services::session_persistence::METHOD_PERSISTED_LIST,
        json!({"sessions": [
            {"header": header("s-current", 3000, json!({}))},
            {"header": header("s-old", 2000, json!({"parentSession": "s-current"}))},
            {"header": header("s-child", 1000, json!({"origin": "subagent"}))},
            {"header": header("s-other", 4000, json!({"cwd": "/other"}))},
        ]}),
    );
    link.script(
        fr_wire::services::agent::SERVICE_NAME,
        fr_wire::services::agent::METHOD_LIVE_SET,
        json!({"live": {"s-current": true}}),
    );
    for _ in 0..2 {
        link.script(
            super::PROJECTION_CACHE_SERVICE,
            super::PROJECTION_CACHE_CACHED_SNAPSHOT,
            json!({"snapshot": {"values": {"title": "Old title"}}}),
        );
    }
    let mut model = Model::new("s-current", "/work");
    model.title = Some("Current title".to_owned());
    let mut picker = resume_picker(&host, &model).expect("picker");
    assert_eq!(picker.kind, crate::picker::PickerKind::Resume);
    // The current/live row is not adoptable and never appears.
    assert_eq!(picker.rows.len(), 1);
    let row = &picker.rows[0];
    assert_eq!(row.value, "s-old");
    assert_eq!(row.label, "Old title");
    assert!(row.detail.contains("[fork]"), "{}", row.detail);
    // Cwd scoping is a contract: another project's session is never
    // listed (the current session and subagent children are excluded
    // for their own reasons).
    assert!(
        picker.rows.iter().all(|row| row.value != "s-current"
            && row.value != "s-child"
            && row.value != "s-other"),
        "{:?}",
        picker.rows
    );
    // The id prefix is a filterable detail, not a required input.
    picker.push_char('s');
    assert_eq!(
        picker.confirm().map(|choice| choice.value),
        Some("s-old".to_owned())
    );
}

#[test]
fn rename_session_for_targets_other_session_without_touching_current_title() {
    let link = FakeLink::default();
    let host = HostLink::new(host_exports(&link));
    link.script(
        fr_wire::services::session_title::SERVICE_NAME,
        fr_wire::services::session_title::METHOD_RENAME,
        json!({"snapshot": {"title": "New child"}}),
    );
    let mut model = Model::new("s1", "/work");
    model.title = Some("Current".to_owned());
    let accepted = rename_session_for(&host, &mut model, "child-1", "New child").expect("renamed");
    assert_eq!(accepted, "New child");
    assert_eq!(model.title.as_deref(), Some("Current"));
    let calls = link.calls();
    let (_, method, payload) = calls.last().expect("rename call");
    assert_eq!(*method, fr_wire::services::session_title::METHOD_RENAME);
    assert_eq!(payload["id"], json!("child-1"));
    assert_eq!(payload["title"], json!("New child"));
}

#[test]
fn tree_picker_builds_parent_child_lineage_with_current_disabled() {
    let link = FakeLink::default();
    let host = HostLink::new(host_exports(&link));
    let header = |id: &str, created: i64, extra: Value| {
        let mut value = json!({
            "version": 4, "id": id, "createdAt": created,
            "cwd": "/work", "isSeeded": false,
        });
        value
            .as_object_mut()
            .expect("object")
            .extend(extra.as_object().expect("object").clone());
        value
    };
    link.script(
        fr_wire::services::session_persistence::SERVICE_NAME,
        fr_wire::services::session_persistence::METHOD_PERSISTED_LIST,
        json!({"sessions": [
            {"header": header("s-current", 1000, json!({}))},
            {"header": header("s-child", 2000, json!({"parentSession": "s-current"}))},
            {"header": header("s-other", 3000, json!({"cwd": "/other"}))},
        ]}),
    );
    link.script(
        super::PROJECTION_CACHE_SERVICE,
        super::PROJECTION_CACHE_CACHED_SNAPSHOT,
        json!({"snapshot": {"values": {"title": "Child title"}}}),
    );
    let mut model = Model::new("s-current", "/work");
    model.title = Some("Current".to_owned());
    let picker = tree_picker(&host, &model).expect("tree picker");
    assert_eq!(picker.kind, crate::picker::PickerKind::Tree);
    assert_eq!(picker.rows.len(), 2, "other cwd rows stay out of the tree");
    assert!(picker.rows[0].label.contains("Current *"));
    assert!(
        picker.rows[0].disabled,
        "the current session is not resumable"
    );
    assert!(picker.rows[1].label.starts_with("└─ Child title"));
    assert!(picker.rows[1].detail.contains("[fork]"));
    assert!(!picker.rows[1].disabled);
    picker.confirm().expect("child is adoptable");
}

#[test]
fn switch_session_replays_the_target_before_disposing_the_current_one() {
    let link = FakeLink::default();
    let host = HostLink::new(host_exports(&link));
    link.fail_with(
        fr_wire::services::session_persistence::SERVICE_NAME,
        fr_wire::services::session_persistence::METHOD_SESSION_READ,
        "dylib call(method=9) failed: {\"error\":\"session \\\"s2\\\" is not live in this store\"}",
    );
    let cold_reply = json!({"log": {"header": {
        "version": 4, "id": "s2", "createdAt": 1,
        "cwd": "/work", "isSeeded": false, "agentPreset": "minimal",
    }, "inheritedEventCount": 0, "events": []}});
    link.script(
        fr_wire::services::session_persistence::SERVICE_NAME,
        fr_wire::services::session_persistence::METHOD_PERSISTED_COLD_READ,
        cold_reply.clone(),
    );
    link.script(
        fr_wire::services::session_persistence::SERVICE_NAME,
        fr_wire::services::session_persistence::METHOD_PERSISTED_COLD_READ,
        cold_reply,
    );
    link.script(
        fr_wire::services::session_title::SERVICE_NAME,
        fr_wire::services::session_title::METHOD_GET,
        json!({"snapshot": {"title": "Target title"}}),
    );
    let mut model = Model::new("s1", "/work");
    model.show_reasoning = false;
    model.provider = Some("deepseek-official".to_owned());
    model.model = Some("deepseek-flash".to_owned());
    model.reasoning_effort = Some("high".to_owned());
    model.agent_preset = Some("standard".to_owned());
    switch_session(
        &host,
        &mut model,
        "s2",
        "/work",
        Some("deepseek-official"),
        Some("deepseek-flash"),
        Some("high"),
    )
    .expect("switch succeeds");
    assert_eq!(model.session_id, "s2");
    assert_eq!(model.title.as_deref(), Some("Target title"));
    assert_eq!(model.agent_preset.as_deref(), Some("minimal"));
    assert!(!model.show_reasoning, "the UI gate survives the switch");
    let calls = link.calls();
    assert!(calls.iter().any(|(service, method, _)| {
        service == fr_wire::services::session_persistence::SERVICE_NAME
            && *method == fr_wire::services::session_persistence::METHOD_SESSION_READ
    }));
    assert!(calls.iter().any(|(service, method, payload)| {
        service == fr_wire::services::session_persistence::SERVICE_NAME
            && *method == fr_wire::services::session_persistence::METHOD_PERSISTED_COLD_READ
            && payload["id"] == json!("s2")
    }));
    assert!(calls.iter().any(|(service, method, payload)| {
        service == fr_wire::services::agent::SERVICE_NAME
            && *method == fr_wire::services::agent::METHOD_RESUME
            && payload["sessionId"] == json!("s2")
            && payload["provider"] == json!("deepseek-official")
    }));
    assert!(calls.iter().any(|(service, method, payload)| {
        service == fr_wire::services::agent::SERVICE_NAME
            && *method == fr_wire::services::agent::METHOD_DISPOSE
            && payload["sessionId"] == json!("s1")
    }));
}

#[test]
fn rename_updates_the_header_title() {
    let link = FakeLink::default();
    let host = HostLink::new(host_exports(&link));
    link.script(
        fr_wire::services::session_title::SERVICE_NAME,
        fr_wire::services::session_title::METHOD_RENAME,
        json!({"snapshot": {"title": "New title"}}),
    );
    let mut model = Model::new("s1", "/work");
    let title = rename_session(&host, &mut model, "New title").expect("rename");
    assert_eq!(title, "New title");
    assert_eq!(model.title.as_deref(), Some("New title"));
}

#[test]
fn schedule_notice_lists_and_deletes_reminders() {
    let link = FakeLink::default();
    let host = HostLink::new(host_exports(&link));
    link.script(
        fr_wire::services::schedule::SERVICE_NAME,
        fr_wire::services::schedule::METHOD_LIST,
        json!({"records": [{
            "id": "r1", "title": "Standup", "kind": "daily",
            "scheduledAt": "2100-01-01T09:00:00.000Z",
        }]}),
    );
    let model = Model::new("s1", "/work");
    let (text, ok) = schedule_notice(&host, &model, &[]);
    assert!(ok, "{text}");
    assert!(text.contains("r1 · Standup · daily"), "{text}");
    link.script(
        fr_wire::services::schedule::SERVICE_NAME,
        fr_wire::services::schedule::METHOD_CATALOG,
        json!({"entries": [{
            "id": "r1", "title": "Standup", "kind": "daily",
            "scheduledAt": "2100-01-01T09:00:00.000Z",
            "sessionId": "s1", "status": "active",
        }]}),
    );
    let (text, ok) = schedule_notice(&host, &model, &["catalog".to_owned()]);
    assert!(ok, "{text}");
    assert!(
        text.contains("Standup") && text.contains("[active]"),
        "{text}"
    );
    link.script(
        fr_wire::services::schedule::SERVICE_NAME,
        fr_wire::services::schedule::METHOD_DELETE,
        json!({"id": "r1", "deleted": true}),
    );
    let (text, ok) = schedule_notice(&host, &model, &["delete".to_owned(), "r1".to_owned()]);
    assert!(ok, "{text}");
    assert!(text.contains("Reminder deleted: r1"), "{text}");
}

#[test]
fn schedule_picker_offers_titles_instead_of_ids() {
    let link = FakeLink::default();
    let host = HostLink::new(host_exports(&link));
    link.script(
        fr_wire::services::schedule::SERVICE_NAME,
        fr_wire::services::schedule::METHOD_LIST,
        json!({"records": [
            {
                "id": "r1", "title": "Standup", "kind": "daily",
                "scheduledAt": "2100-01-01T09:00:00.000Z",
            },
            {
                "id": "r2", "title": "Review", "kind": "cron",
                "scheduledAt": "2100-01-02T10:00:00.000Z",
            },
        ]}),
    );
    let model = Model::new("s1", "/work");
    let picker = schedule_picker(&host, &model, crate::picker::PickerKind::ScheduleDelete)
        .expect("schedule picker");
    assert_eq!(picker.kind, crate::picker::PickerKind::ScheduleDelete);
    assert_eq!(picker.rows.len(), 2);
    assert_eq!(picker.rows[0].value, "r1");
    assert_eq!(picker.rows[0].label, "Standup");
    assert!(
        picker.rows[0].detail.contains("r1"),
        "{}",
        picker.rows[0].detail
    );
    assert_eq!(
        picker.confirm().map(|choice| choice.value),
        Some("r1".to_owned())
    );
}

#[test]
fn queue_notice_drops_restores_and_steers_by_position() {
    let link = FakeLink::default();
    let host = HostLink::new(host_exports(&link));
    let mut model = Model::new("s1", "/work");
    model.enqueue_with_mode("id-1", "first prompt\nsecond line", QueueMode::FollowUp);
    model.enqueue_with_mode("id-2", "second prompt", QueueMode::Steer);
    model.input = "draft in editor".to_owned();
    model.caret = model.input.len();
    link.script(
        fr_wire::services::agent::SERVICE_NAME,
        fr_wire::services::agent::METHOD_INBOX_MUTATE,
        json!({"accepted": true, "found": true}),
    );
    let (text, ok) = queue_notice(&host, &mut model, &["edit".to_owned(), "1".to_owned()]);
    assert!(ok, "{text}");
    assert_eq!(
        model.input, "first prompt\nsecond line\n\ndraft in editor",
        "edit restores the full multi-line text in front of the draft"
    );
    assert_eq!(model.queue.len(), 1);
    assert!(link.calls().iter().any(|(service, method, payload)| {
        service == fr_wire::services::agent::SERVICE_NAME
            && *method == fr_wire::services::agent::METHOD_INBOX_MUTATE
            && payload["action"]["kind"] == json!("remove")
    }));
    let (text, ok) = queue_notice(
        &host,
        &mut model,
        &["edit".to_owned(), "1".to_owned(), "lossy".to_owned()],
    );
    assert!(!ok, "inline replacement text is refused: {text}");
    assert!(model.input.starts_with("first prompt"));
    link.script(
        fr_wire::services::agent::SERVICE_NAME,
        fr_wire::services::agent::METHOD_INBOX_MUTATE,
        json!({"accepted": true, "found": true}),
    );
    let (text, ok) = queue_notice(&host, &mut model, &["steer".to_owned(), "1".to_owned()]);
    assert!(ok, "{text}");
    assert!(model.queue[0].claimed, "steer claims the preview row");
}

#[test]
fn queue_picker_carries_the_message_id_and_position() {
    let mut model = Model::new("s1", "/work");
    model.enqueue("id-1", "first prompt");
    model.enqueue("id-2", "second prompt");
    let mut picker = queue_picker(&model, crate::picker::PickerKind::QueueSteer);
    assert_eq!(picker.kind, crate::picker::PickerKind::QueueSteer);
    assert_eq!(picker.rows.len(), 2);
    assert_eq!(picker.rows[0].label, "first prompt");
    assert!(
        picker.rows[0].detail.contains("#1"),
        "{}",
        picker.rows[0].detail
    );
    assert_eq!(
        picker.confirm().map(|choice| choice.value),
        Some("id-1".to_owned())
    );
    // Choosing the second row hands back its durable id, not a brittle
    // position that may shift while the picker is open.
    picker.move_down();
    assert_eq!(
        picker.confirm().map(|choice| choice.value),
        Some("id-2".to_owned())
    );
}

#[test]
fn queue_picker_disables_items_the_turn_already_claimed() {
    let mut model = Model::new("s1", "/work");
    model.enqueue("id-1", "first prompt");
    model.enqueue("id-2", "second prompt");
    model.queue[0].claimed = true;
    let picker = queue_picker(&model, crate::picker::PickerKind::QueueDrop);
    assert!(picker.rows[0].disabled);
    assert_eq!(
        picker.selected_row().map(|row| row.value.as_str()),
        Some("id-2"),
        "the cursor skips a claimed (no-longer-pending) item"
    );
}

#[test]
fn queue_edit_restores_full_text_in_front_of_the_draft() {
    let link = FakeLink::default();
    let host = HostLink::new(host_exports(&link));
    let mut model = Model::new("s1", "/work");
    model.enqueue_with_mode("id-2", "line one\nline two", QueueMode::FollowUp);
    model.input = "draft".to_owned();
    model.caret = 5;
    link.script(
        fr_wire::services::agent::SERVICE_NAME,
        fr_wire::services::agent::METHOD_INBOX_MUTATE,
        json!({"accepted": true, "found": true}),
    );
    let message = restore_queue_item(&host, &mut model, "id-2").expect("restored");
    assert!(message.contains("Restored 1 queued message"), "{message}");
    assert_eq!(model.input, "line one\nline two\n\ndraft");
    assert_eq!(model.caret, model.input.len());
    assert_eq!(model.queue.len(), 0);
    let error = restore_queue_item(&host, &mut model, "gone").expect_err("missing refuses");
    assert_eq!(error, "That queued prompt is no longer pending.");
    model.enqueue("claimed", "busy");
    model.queue[0].claimed = true;
    let error = restore_queue_item(&host, &mut model, "claimed").expect_err("claimed refuses");
    assert!(error.contains("already being processed"), "{error}");
}

#[test]
fn queue_sync_preserves_local_prompts_not_yet_projected() {
    let link = FakeLink::default();
    let host = HostLink::new(host_exports(&link));
    let mut model = Model::new("s1", "/work");
    model.enqueue_with_mode("id-1", "pending locally", QueueMode::Steer);
    link.script(
        fr_wire::services::session_projections::SERVICE_NAME,
        fr_wire::services::session_projections::METHOD_STATE_OF,
        json!({"state": {"next-step": [], "next-turn": []}}),
    );
    assert!(sync_queue_from_inbox(&host, &mut model));
    assert_eq!(
        model.queue.len(),
        1,
        "stale projection must not drop local rows"
    );
    assert_eq!(model.queue[0].id, "id-1");
}

#[test]
fn restore_queue_orders_steer_before_follow_up_and_keeps_the_draft() {
    let link = FakeLink::default();
    let host = HostLink::new(host_exports(&link));
    let mut model = Model::new("s1", "/work");
    model.enqueue_with_mode("f1", "follow one", QueueMode::FollowUp);
    model.enqueue_with_mode("s1", "steer one", QueueMode::Steer);
    model.enqueue_with_mode("f2", "follow two", QueueMode::FollowUp);
    model.input = "live draft".to_owned();
    for _ in 0..3 {
        link.script(
            fr_wire::services::agent::SERVICE_NAME,
            fr_wire::services::agent::METHOD_INBOX_MUTATE,
            json!({"accepted": true, "found": true}),
        );
    }
    let (message, level, _) = restore_queue(&host, &mut model);
    assert_eq!(level, Level::Info, "{message}");
    assert!(message.contains("Restored 3 queued messages"), "{message}");
    assert_eq!(
        model.input,
        "steer one\n\nfollow one\n\nfollow two\n\nlive draft"
    );
    assert_eq!(model.queue.len(), 0);
    // Empty queue notice.
    let (message, _, _) = restore_queue(&host, &mut model);
    assert_eq!(message, "No queued messages to restore");
}

#[test]
fn restore_queue_keeps_text_when_the_host_refuses_removal() {
    let link = FakeLink::default();
    let host = HostLink::new(host_exports(&link));
    let mut model = Model::new("s1", "/work");
    model.enqueue_with_mode("id-1", "queued text", QueueMode::Steer);
    link.script(
        fr_wire::services::agent::SERVICE_NAME,
        fr_wire::services::agent::METHOD_INBOX_MUTATE,
        json!({"accepted": false, "found": false}),
    );
    let (message, level, keep_inbox) = restore_queue(&host, &mut model);
    assert_eq!(level, Level::Warn, "{message}");
    assert!(
        message.contains("1 could not be removed"),
        "the refusal is reported: {message}"
    );
    assert!(keep_inbox, "the durable inbox must be preserved");
    assert_eq!(model.input, "", "the editor is not filled with a duplicate");
    assert_eq!(model.queue.len(), 1, "the refused row stays queued");
}

#[test]
fn interrupt_restores_queue_before_cancel_and_does_not_resend() {
    let link = FakeLink::default();
    let host = HostLink::new(host_exports(&link));
    let mut model = Model::new("s1", "/work");
    model.running = true;
    model.enqueue_with_mode("id-1", "queued to restore", QueueMode::Steer);
    model.input = "draft in editor".to_owned();
    for _ in 0..2 {
        link.script(
            fr_wire::services::session_projections::SERVICE_NAME,
            fr_wire::services::session_projections::METHOD_STATE_OF,
            json!({"state": {"next-step": [], "next-turn": []}}),
        );
    }
    link.script(
        fr_wire::services::agent::SERVICE_NAME,
        fr_wire::services::agent::METHOD_INBOX_MUTATE,
        json!({"accepted": true, "found": true}),
    );
    link.script(
        fr_wire::services::agent::SERVICE_NAME,
        fr_wire::services::agent::METHOD_CANCEL,
        json!({}),
    );
    let notice = interrupt_turn(&host, &mut model, "s1");
    assert!(notice.is_some(), "restoring reports a notice");
    assert_eq!(model.input, "queued to restore\n\ndraft in editor");
    assert_eq!(model.queue.len(), 0);
    let calls = link.calls();
    let remove_at = calls
        .iter()
        .position(|(service, method, _)| {
            service == fr_wire::services::agent::SERVICE_NAME
                && *method == fr_wire::services::agent::METHOD_INBOX_MUTATE
        })
        .expect("inbox mutation was called");
    let cancel_at = calls
        .iter()
        .position(|(service, method, _)| {
            service == fr_wire::services::agent::SERVICE_NAME
                && *method == fr_wire::services::agent::METHOD_CANCEL
        })
        .expect("cancel was called");
    assert!(remove_at < cancel_at, "restore precedes cancel");
    assert_eq!(calls[cancel_at].2["keepInbox"], json!(false));
    assert!(
        !calls.iter().any(|(_, method, _)| {
            *method == fr_wire::services::agent::METHOD_STEER
                || *method == fr_wire::services::agent::METHOD_FOLLOWUP
        }),
        "restored text is not automatically resubmitted"
    );
}

#[test]
fn restore_queue_recovers_external_items_from_the_inbox_projection() {
    let link = FakeLink::default();
    let host = HostLink::new(host_exports(&link));
    let mut model = Model::new("s1", "/work");
    model.input = "draft".to_owned();
    link.script(
        fr_wire::services::session_projections::SERVICE_NAME,
        fr_wire::services::session_projections::METHOD_STATE_OF,
        json!({
            "state": {
                "next-step": [{
                    "role": "user",
                    "id": "ext-1",
                    "content": [{"type": "text", "text": "external steer\nsecond line"}]
                }],
                "next-turn": [{
                    "role": "user",
                    "id": "ext-2",
                    "content": [{"type": "text", "text": "external follow-up"}]
                }]
            }
        }),
    );
    for _ in 0..2 {
        link.script(
            fr_wire::services::agent::SERVICE_NAME,
            fr_wire::services::agent::METHOD_INBOX_MUTATE,
            json!({"accepted": true, "found": true}),
        );
    }
    let (message, level, _) = restore_queue(&host, &mut model);
    assert_eq!(level, Level::Info, "{message}");
    assert_eq!(
        model.input,
        "external steer\nsecond line\n\nexternal follow-up\n\ndraft"
    );
    assert_eq!(model.queue.len(), 0);
    let calls = link.calls();
    assert!(calls.iter().any(|(_, method, payload)| {
        *method == fr_wire::services::agent::METHOD_INBOX_MUTATE
            && payload["itemId"] == json!("ext-1")
    }));
    assert!(calls.iter().any(|(_, method, payload)| {
        *method == fr_wire::services::agent::METHOD_INBOX_MUTATE
            && payload["itemId"] == json!("ext-2")
    }));
}

#[test]
fn attach_adds_the_mention_to_the_draft() {
    let root = std::env::temp_dir().join(format!("fr-tui-attach-{}", uuid::Uuid::new_v4()));
    let _root_guard = TempRoot(root.clone());
    std::fs::create_dir_all(root.join("media")).expect("media dir");
    std::fs::write(root.join("media/a.png"), b"png").expect("image file");
    let mut model = Model::new("s1", root.to_string_lossy().as_ref());
    let (text, ok) = attach_path(&mut model, "media/a.png");
    assert!(ok, "{text}");
    assert_eq!(model.input, "@media/a.png");
    assert_eq!(model.caret, model.input.len());
    let (text, ok) = attach_path(&mut model, "media/missing.png");
    assert!(!ok, "{text}");
    assert!(text.contains("not a readable regular file"), "{text}");
}

#[test]
fn permission_catalog_values_drive_the_shift_tab_cycle() {
    let link = FakeLink::default();
    let host = HostLink::new(host_exports(&link));
    link.script(
        fr_wire::services::permission_presets::SERVICE_NAME,
        fr_wire::services::permission_presets::METHOD_CATALOG,
        json!({"options": [
            {"value": "custom", "name": "Custom"},
            {"value": "read-only", "name": "Read-only"},
        ]}),
    );
    assert_eq!(permission_catalog(&host), vec!["custom", "read-only"]);
    let mut model = Model::new("s1", "/work");
    model.preset = "custom".to_owned();
    link.script(
        fr_wire::services::permission_presets::SERVICE_NAME,
        fr_wire::services::permission_presets::METHOD_COMMAND,
        json!({"kind": "success", "text": "Permission preset: read-only"}),
    );
    let next = cycle_preset(&host, &mut model, "s1").expect("cycle");
    assert_eq!(next, "read-only");
    assert_eq!(model.preset, "read-only");
}

#[test]
fn image_mentions_and_session_references_enter_the_user_content() {
    use fr_wire::content::{ContentBlock, KnownContentBlock};
    use fr_wire::event::SessionEvent;
    use fr_wire::message::{KnownMessage, KnownMessageSource, Message, MessageSource};

    let root = std::env::temp_dir().join(format!("fr-tui-content-{}", uuid::Uuid::new_v4()));
    let _root_guard = TempRoot(root.clone());
    std::fs::create_dir_all(&root).expect("root dir");
    std::fs::write(root.join("pic.png"), b"png").expect("image file");
    let link = FakeLink::default();
    let host = HostLink::new(host_exports(&link));
    link.script(
        fr_wire::services::attachments::SERVICE_NAME,
        fr_wire::services::attachments::METHOD_SAVE_IMAGE,
        json!({
            "attachmentId": "img-1", "mediaType": "image/png",
            "bytes": 3, "width": 1, "height": 1, "name": "pic.png",
        }),
    );
    let referenced = SessionEvent {
        seq: SessionSeq::new(1).expect("seq"),
        time: 1,
        data: SessionEventData::UserMessage(Message::Known(Box::new(KnownMessage::User {
            id: fr_wire::ids::MessageId::new("m-1"),
            content: vec![ContentBlock::Known(KnownContentBlock::Text {
                text: "the referenced prompt".to_owned(),
            })],
            source: MessageSource::Known(KnownMessageSource::User {
                extra: RawObject::new(),
            }),
            extra: RawObject::new(),
        }))),
        ignorable: None,
        surface_op: None,
        source_event_seqs: None,
    };
    link.script(
        fr_wire::services::session_persistence::SERVICE_NAME,
        fr_wire::services::session_persistence::METHOD_SESSION_READ,
        json!({
            "header": {"version": 4, "id": "s2", "createdAt": 1, "cwd": "/work", "isSeeded": false},
            "events": [serde_json::to_value(referenced).expect("event json")],
        }),
    );
    assert_eq!(
        session_references("see @session:s2 and @session:s2 again"),
        vec!["s2".to_owned()]
    );
    let blocks = user_content_blocks(
        &host,
        root.to_string_lossy().as_ref(),
        "@pic.png @session:s2",
    );
    assert_eq!(blocks[0]["type"], json!("text"));
    assert!(
        blocks.iter().any(|block| block["type"] == json!("image")
            && block["attachment"]["attachmentId"] == json!("img-1")),
        "the image mention rides an image block: {blocks:?}"
    );
    assert!(
        blocks.iter().any(|block| {
            block["type"] == json!("text")
                && block["text"]
                    .as_str()
                    .is_some_and(|text| text.contains("<session_reference id=\"s2\""))
        }),
        "the session reference rides an additive text block: {blocks:?}"
    );
}

#[test]
fn fork_creates_a_seeded_child_and_switches_to_it() {
    let link = FakeLink::default();
    let host = HostLink::new(host_exports(&link));
    link.script(
        fr_wire::services::session_persistence::SERVICE_NAME,
        fr_wire::services::session_persistence::METHOD_SESSION_FORK_SEED,
        json!({
            "seed": [],
            "inheritedEventCount": 0,
            "cwd": "/stale-header-cwd",
            "agentPreset": "minimal",
        }),
    );
    link.script(
        fr_wire::services::session_persistence::SERVICE_NAME,
        fr_wire::services::session_persistence::METHOD_SESSION_READ,
        json!({"events": []}),
    );
    let mut model = Model::new("s1", "/work");
    model.provider = Some("deepseek-official".to_owned());
    model.model = Some("deepseek-flash".to_owned());
    let child = fork_session(
        &host,
        &mut model,
        Some(7),
        "/current-cwd",
        Some("deepseek-official"),
        Some("deepseek-flash"),
        Some("high"),
    )
    .expect("fork succeeds");
    assert_eq!(model.session_id, child);
    assert_eq!(model.cwd, "/current-cwd");
    assert_eq!(model.agent_preset.as_deref(), Some("minimal"));
    let calls = link.calls();
    assert!(calls.iter().any(|(service, method, payload)| {
        service == fr_wire::services::session_persistence::SERVICE_NAME
            && *method == fr_wire::services::session_persistence::METHOD_SESSION_FORK_SEED
            && payload["source"] == json!("s1")
            && payload["boundary"] == json!(7)
    }));
    assert!(calls.iter().any(|(service, method, payload)| {
        service == fr_wire::services::agent::SERVICE_NAME
            && *method == fr_wire::services::agent::METHOD_CREATE
            && payload["sessionId"] == json!(child)
            && payload["cwd"] == json!("/current-cwd")
            && payload["meta"]["cwd"] == json!("/current-cwd")
            && payload["meta"]["parentSession"] == json!("s1")
            && payload["meta"]["isSeeded"] == json!(true)
            && payload["inheritedEventCount"] == json!(0)
    }));
    assert!(calls.iter().any(|(service, method, payload)| {
        service == fr_wire::services::agent::SERVICE_NAME
            && *method == fr_wire::services::agent::METHOD_DISPOSE
            && payload["sessionId"] == json!("s1")
    }));
}

#[test]
fn pin_and_archive_call_the_workspace_registry() {
    let link = FakeLink::default();
    let host = HostLink::new(host_exports(&link));
    set_session_pin(&host, "s1", true).expect("pin");
    set_session_pin(&host, "s1", false).expect("unpin");
    set_session_archive(&host, "s1", true).expect("archive");
    set_session_archive(&host, "s1", false).expect("unarchive");
    let calls = link.calls();
    for expected in [
        fr_wire::services::workspace::METHOD_PIN_SESSION,
        fr_wire::services::workspace::METHOD_UNPIN_SESSION,
        fr_wire::services::workspace::METHOD_ARCHIVE_SESSION,
        fr_wire::services::workspace::METHOD_UNARCHIVE_SESSION,
    ] {
        assert!(
            calls.iter().any(|(service, method, payload)| {
                service == fr_wire::services::workspace::SERVICE_NAME
                    && *method == expected
                    && payload["sessionId"] == json!("s1")
            }),
            "missing workspace method {expected}: {calls:?}"
        );
    }
    link.failures.lock().expect("failures").push((
        fr_wire::services::workspace::SERVICE_NAME.to_owned(),
        fr_wire::services::workspace::METHOD_PIN_SESSION,
    ));
    assert!(set_session_pin(&host, "s1", true).is_err());
}

#[test]
fn leaving_a_session_abandons_its_interaction_lanes() {
    let mut core = UiCore::new("s1", "/work", None, None);
    let (approval_tx, approval_rx) = channel();
    core.pending_approval = Some(approval_tx);
    let (question_tx, question_rx) = channel();
    core.pending_question = Some(question_tx);
    let (queued_tx, queued_rx) = channel();
    let mut deferred = vec![Ask {
        kind: AskKind::Approval {
            agent: "s1".to_owned(),
            tool: "bash".to_owned(),
            kind: "command".to_owned(),
            call_id: None,
            subject: None,
            reason: None,
        },
        reply: queued_tx,
    }];
    core.abandon_session_interactions(&mut deferred);
    assert_eq!(
        approval_rx.recv().expect("approval lane replies")["answer"],
        json!("delegate")
    );
    assert_eq!(
        question_rx.recv().expect("question lane replies")["delegate"],
        json!(true)
    );
    assert!(
        queued_rx.recv().is_err(),
        "an unapplied ask is dropped so its parked serve arm delegates"
    );
    assert!(deferred.is_empty());
}

#[test]
fn subagent_actions_open_preview_interrupt_and_send() {
    use fr_wire::content::{ContentBlock, KnownContentBlock};
    use fr_wire::event::SessionEvent;
    use fr_wire::message::{KnownMessage, KnownMessageSource, Message, MessageSource};

    let link = FakeLink::default();
    let host = HostLink::new(host_exports(&link));
    let message = |seq: u64, text: &str| SessionEvent {
        seq: SessionSeq::new(seq).expect("seq"),
        time: i64::try_from(seq).unwrap_or(0),
        data: SessionEventData::UserMessage(Message::Known(Box::new(KnownMessage::User {
            id: fr_wire::ids::MessageId::new(format!("m-{seq}")),
            content: vec![ContentBlock::Known(KnownContentBlock::Text {
                text: text.to_owned(),
            })],
            source: MessageSource::Known(KnownMessageSource::User {
                extra: RawObject::new(),
            }),
            extra: RawObject::new(),
        }))),
        ignorable: None,
        surface_op: None,
        source_event_seqs: None,
    };
    link.script(
        fr_wire::services::session_persistence::SERVICE_NAME,
        fr_wire::services::session_persistence::METHOD_SESSION_READ,
        json!({
            "header": {"version": 4, "id": "child-1", "createdAt": 1, "cwd": "/work", "isSeeded": false},
            "events": [serde_json::to_value(message(1, "child says hi")).expect("event")],
        }),
    );
    let mut model = Model::new("s1", "/work");
    model.subagents.push(crate::model::SubagentRow {
        id: "child-1".to_owned(),
        label: Some("first".to_owned()),
        mode: "continuable".to_owned(),
        created_at: 1,
    });
    open_subagent_preview(&host, &mut model, "child-1").expect("preview");
    let preview = model.subagent_preview.as_ref().expect("open");
    assert_eq!(preview.title, "first");
    assert!(
        preview
            .lines
            .iter()
            .any(|line| line.contains("child says hi"))
    );
    interrupt_subagent(&host, &model, "child-1").expect("interrupt");
    send_subagent_message(&host, &model, "child-1", "go on").expect("send");
    let calls = link.calls();
    assert!(calls.iter().any(|(service, method, payload)| {
        service == fr_wire::services::subagents::SERVICE_NAME
            && *method == fr_wire::services::subagents::METHOD_INTERRUPT
            && payload["targetSessionId"] == json!("child-1")
            && payload["authority"]["kind"] == json!("user")
            && payload["authority"]["parentSessionId"] == json!("s1")
    }));
    assert!(calls.iter().any(|(service, method, payload)| {
        service == fr_wire::services::subagents::SERVICE_NAME
            && *method == fr_wire::services::subagents::METHOD_SEND
            && payload["sender"] == json!("s1")
            && payload["targetId"] == json!("child-1")
            && payload["content"][0]["text"] == json!("go on")
    }));
}

#[test]
fn session_preview_renders_the_selected_session_tail() {
    use fr_wire::content::{ContentBlock, KnownContentBlock};
    use fr_wire::message::{KnownMessage, KnownMessageSource, Message, MessageSource};

    let link = FakeLink::default();
    let host = HostLink::new(host_exports(&link));
    let user = |seq: u64, text: &str| SessionEvent {
        seq: SessionSeq::new(seq).expect("seq"),
        time: i64::try_from(seq).unwrap_or(0),
        data: SessionEventData::UserMessage(Message::Known(Box::new(KnownMessage::User {
            id: fr_wire::ids::MessageId::new(format!("m-{seq}")),
            content: vec![ContentBlock::Known(KnownContentBlock::Text {
                text: text.to_owned(),
            })],
            source: MessageSource::Known(KnownMessageSource::User {
                extra: RawObject::new(),
            }),
            extra: RawObject::new(),
        }))),
        ignorable: None,
        surface_op: None,
        source_event_seqs: None,
    };
    link.script(
        fr_wire::services::session_persistence::SERVICE_NAME,
        fr_wire::services::session_persistence::METHOD_SESSION_READ,
        json!({
            "header": {"version": 4, "id": "s-2", "createdAt": 1, "cwd": "/work", "isSeeded": false},
            "events": [serde_json::to_value(user(1, "hello there")).expect("event")],
        }),
    );
    link.script(
        fr_wire::services::session_title::SERVICE_NAME,
        fr_wire::services::session_title::METHOD_GET,
        json!({"snapshot": {"title": "Candidate title"}}),
    );
    let mut model = Model::new("current", "/work");
    open_session_preview(&host, &mut model, "s-2").expect("preview opens");
    let preview = model.subagent_preview.as_ref().expect("preview");
    assert_eq!(preview.heading, "Session");
    assert_eq!(preview.title, "Candidate title");
    assert!(preview.lines.iter().any(|line| line == "user: hello there"));
    assert!(
        link.calls()
            .iter()
            .all(|(service, _, _)| { service != fr_wire::services::session_query::SERVICE_NAME }),
        "TUI display observation reads persistence directly, never tools-builtin session-query"
    );
}

#[test]
fn fork_picker_offers_the_end_and_each_user_prompt() {
    use fr_wire::content::{ContentBlock, KnownContentBlock};
    use fr_wire::message::{KnownMessage, KnownMessageSource, Message, MessageSource};

    let link = FakeLink::default();
    let host = HostLink::new(host_exports(&link));
    let user = |seq: u64, text: &str| SessionEvent {
        seq: SessionSeq::new(seq).expect("seq"),
        time: i64::try_from(seq).unwrap_or(0),
        data: SessionEventData::UserMessage(Message::Known(Box::new(KnownMessage::User {
            id: fr_wire::ids::MessageId::new(format!("m-{seq}")),
            content: vec![ContentBlock::Known(KnownContentBlock::Text {
                text: text.to_owned(),
            })],
            source: MessageSource::Known(KnownMessageSource::User {
                extra: RawObject::new(),
            }),
            extra: RawObject::new(),
        }))),
        ignorable: None,
        surface_op: None,
        source_event_seqs: None,
    };
    link.script(
        fr_wire::services::session_persistence::SERVICE_NAME,
        fr_wire::services::session_persistence::METHOD_SESSION_READ,
        json!({
            "header": {"version": 4, "id": "s1", "createdAt": 1, "cwd": "/work", "isSeeded": false},
            "events": [
                serde_json::to_value(user(1, "first prompt")).expect("event"),
                serde_json::to_value(user(3, "second prompt")).expect("event"),
            ],
        }),
    );
    let model = Model::new("s1", "/work");
    let mut picker = fork_picker(&host, &model).expect("picker");
    assert_eq!(picker.kind, crate::picker::PickerKind::Fork);
    assert_eq!(picker.rows.len(), 3);
    assert_eq!(picker.rows[0].value, "end");
    assert_eq!(
        picker.confirm().map(|choice| choice.value),
        Some("end".to_owned())
    );
    assert_eq!(picker.rows[1].value, "3");
    assert_eq!(picker.rows[1].label, "second prompt");
    assert_eq!(picker.rows[2].value, "1");
    picker.move_down();
    assert_eq!(
        picker.confirm().map(|choice| choice.value),
        Some("3".to_owned())
    );
}

#[test]
fn the_jobs_command_lists_previews_and_kills() {
    let link = FakeLink::default();
    let host = HostLink::new(host_exports(&link));
    link.script(
        fr_wire::services::jobs::SERVICE_NAME,
        fr_wire::services::jobs::METHOD_LIST,
        json!({"jobs": [{
            "id": "bash-1", "kind": "bash", "label": "build",
            "status": "running", "progress": "50%",
        }]}),
    );
    let mut model = Model::new("s1", "/work");
    run_jobs_command(&host, &mut model, &[]).expect("list");
    assert!(model.job_panel);
    assert_eq!(model.jobs.len(), 1);
    assert_eq!(model.jobs[0].status, "running");
    link.script(
        fr_wire::services::jobs::SERVICE_NAME,
        fr_wire::services::jobs::METHOD_READ_AT,
        json!({
            "job": {"label": "build"},
            "chunks": [
                {"at": 0, "text": "line one\n"},
                {"at": 9, "text": "line two\n"},
            ],
        }),
    );
    run_jobs_command(&host, &mut model, &["show".to_owned(), "bash-1".to_owned()]).expect("show");
    let output = model.job_output.as_ref().expect("output");
    assert_eq!(output.title, "build");
    assert_eq!(output.lines, vec!["line one", "line two"]);
    link.script(
        fr_wire::services::jobs::SERVICE_NAME,
        fr_wire::services::jobs::METHOD_KILL,
        json!({"result": "requested"}),
    );
    link.script(
        fr_wire::services::jobs::SERVICE_NAME,
        fr_wire::services::jobs::METHOD_LIST,
        json!({"jobs": []}),
    );
    let notice = run_jobs_command(&host, &mut model, &["kill".to_owned(), "bash-1".to_owned()])
        .expect("kill");
    assert!(notice.expect("notice").contains("kill requested"));
    assert_eq!(model.jobs.len(), 0);
    let calls = link.calls();
    assert!(calls.iter().any(|(service, method, payload)| {
        service == fr_wire::services::jobs::SERVICE_NAME
            && *method == fr_wire::services::jobs::METHOD_KILL
            && payload["id"] == json!("bash-1")
            && payload["caller"] == json!("s1")
            && payload["reason"] == json!("cancelled by the user")
    }));
    assert!(calls.iter().any(|(service, method, payload)| {
        service == fr_wire::services::jobs::SERVICE_NAME
            && *method == fr_wire::services::jobs::METHOD_READ_AT
            && payload["from"] == json!(0)
            && payload["caller"] == json!("s1")
    }));
}

#[test]
fn the_files_command_lists_and_previews_text() {
    let link = FakeLink::default();
    let host = HostLink::new(host_exports(&link));
    link.script(
        fr_wire::services::fs::SERVICE_NAME,
        fr_wire::services::fs::METHOD_RESOLVE,
        json!({"target": {"target_key": "/work", "display_path": "/work"}}),
    );
    link.script(
        fr_wire::services::fs::SERVICE_NAME,
        fr_wire::services::fs::METHOD_LIST_DIR,
        json!({"entries": [
            {"name": "src", "kind": "Directory", "target": {"target_key": "/work/src", "display_path": "/work/src"}},
            {"name": "README.md", "kind": "File", "target": {"target_key": "/work/README.md", "display_path": "/work/README.md"}},
        ]}),
    );
    let mut model = Model::new("s1", "/work");
    let notice = run_files_command(&host, &mut model, &[])
        .expect("list")
        .expect("notice");
    assert!(notice.contains("d/ src/"), "{notice}");
    assert!(notice.contains("f  README.md"), "{notice}");
    link.script(
        fr_wire::services::fs::SERVICE_NAME,
        fr_wire::services::fs::METHOD_RESOLVE,
        json!({"target": {"target_key": "/work/src/main.rs", "display_path": "/work/src/main.rs"}}),
    );
    link.script(
        fr_wire::services::fs::SERVICE_NAME,
        fr_wire::services::fs::METHOD_READ_TEXT,
        json!({"text": "fn main() {}\nsecond line\n"}),
    );
    run_files_command(
        &host,
        &mut model,
        &["read".to_owned(), "src/main.rs".to_owned()],
    )
    .expect("read");
    let preview = model.file_preview.as_ref().expect("preview");
    assert_eq!(preview.path, "/work/src/main.rs");
    assert_eq!(preview.lines, vec!["fn main() {}", "second line"]);
    let calls = link.calls();
    assert!(calls.iter().any(|(service, method, payload)| {
        service == fr_wire::services::fs::SERVICE_NAME
            && *method == fr_wire::services::fs::METHOD_RESOLVE
            && payload["path"] == json!("src/main.rs")
            && payload["cwd"] == json!("/work")
    }));
}

#[test]
fn files_picker_browses_directories_and_opens_a_file_preview() {
    let link = FakeLink::default();
    let host = HostLink::new(host_exports(&link));
    link.script(
        fr_wire::services::fs::SERVICE_NAME,
        fr_wire::services::fs::METHOD_RESOLVE,
        json!({"target": {"target_key": "/work", "display_path": "."}}),
    );
    link.script(
        fr_wire::services::fs::SERVICE_NAME,
        fr_wire::services::fs::METHOD_LIST_DIR,
        json!({"entries": [
            {"name": "src", "kind": "Directory", "target": {"target_key": "/work/src", "display_path": "src"}},
            {"name": "README.md", "kind": "File", "target": {"target_key": "/work/README.md", "display_path": "README.md"}},
        ]}),
    );
    let mut model = Model::new("s1", "/work");
    open_files_picker(&host, &mut model, ".", crate::picker::PickerKind::Files)
        .expect("browse the root");
    let picker = model.picker.as_ref().expect("files picker");
    assert_eq!(picker.kind, crate::picker::PickerKind::Files);
    assert_eq!(picker.title, "Files · work");
    assert_eq!(
        picker
            .rows
            .iter()
            .map(|row| row.value.as_str())
            .collect::<Vec<_>>(),
        vec!["d:src", "f:README.md"]
    );
    assert_eq!(picker.rows[0].label, "src/");
    // Entering a directory re-opens the browser one level down.
    link.script(
        fr_wire::services::fs::SERVICE_NAME,
        fr_wire::services::fs::METHOD_RESOLVE,
        json!({"target": {"target_key": "/work/src", "display_path": "src"}}),
    );
    link.script(
        fr_wire::services::fs::SERVICE_NAME,
        fr_wire::services::fs::METHOD_LIST_DIR,
        json!({"entries": [
            {"name": "main.rs", "kind": "File", "target": {"target_key": "/work/src/main.rs", "display_path": "src/main.rs"}},
        ]}),
    );
    open_files_picker(&host, &mut model, "src", crate::picker::PickerKind::Files)
        .expect("browse the child");
    let picker = model.picker.as_ref().expect("files picker");
    assert_eq!(picker.title, "Files · src");
    assert_eq!(
        picker
            .rows
            .iter()
            .map(|row| row.value.as_str())
            .collect::<Vec<_>>(),
        vec!["d:.", "f:src/main.rs"]
    );
    assert_eq!(picker.rows[0].label, "../");
    assert_eq!(
        picker.selected_row().map(|row| row.value.as_str()),
        Some("f:src/main.rs"),
        "the cursor starts on the first child, not the parent row"
    );
    // Selecting the file opens the read-only preview.
    link.script(
        fr_wire::services::fs::SERVICE_NAME,
        fr_wire::services::fs::METHOD_RESOLVE,
        json!({"target": {"target_key": "/work/src/main.rs", "display_path": "src/main.rs"}}),
    );
    link.script(
        fr_wire::services::fs::SERVICE_NAME,
        fr_wire::services::fs::METHOD_READ_TEXT,
        json!({"text": "fn main() {}\n"}),
    );
    read_file_preview(&host, &mut model, "src/main.rs").expect("read");
    let preview = model.file_preview.as_ref().expect("preview");
    assert_eq!(preview.path, "src/main.rs");
    assert_eq!(preview.lines, vec!["fn main() {}"]);
}

#[test]
fn files_picker_surfaces_an_fs_error_instead_of_an_empty_directory() {
    let link = FakeLink::default();
    let host = HostLink::new(host_exports(&link));
    link.script(
        fr_wire::services::fs::SERVICE_NAME,
        fr_wire::services::fs::METHOD_RESOLVE,
        json!({"target": {"target_key": "/work", "display_path": "."}}),
    );
    link.script(
        fr_wire::services::fs::SERVICE_NAME,
        fr_wire::services::fs::METHOD_LIST_DIR,
        json!({"error": {
            "code": "sandbox-denied",
            "message": "cannot list \".\": denied",
            "name": "FsError",
        }}),
    );
    let mut model = Model::new("s1", "/work");
    let error = open_files_picker(&host, &mut model, ".", crate::picker::PickerKind::Files)
        .expect_err("the body error is not an empty directory");
    assert!(
        error.contains("sandbox-denied") && error.contains("denied"),
        "{error}"
    );
    assert!(model.picker.is_none(), "no picker opens on a refused read");
}

#[test]
fn attach_picker_uses_the_attach_kind_and_title() {
    let link = FakeLink::default();
    let host = HostLink::new(host_exports(&link));
    link.script(
        fr_wire::services::fs::SERVICE_NAME,
        fr_wire::services::fs::METHOD_RESOLVE,
        json!({"target": {"target_key": "/work", "display_path": "."}}),
    );
    link.script(
        fr_wire::services::fs::SERVICE_NAME,
        fr_wire::services::fs::METHOD_LIST_DIR,
        json!({"entries": [
            {"name": "media", "kind": "Directory", "target": {"target_key": "/work/media", "display_path": "media"}},
            {"name": "a.png", "kind": "File", "target": {"target_key": "/work/media/a.png", "display_path": "media/a.png"}},
        ]}),
    );
    let mut model = Model::new("s1", "/work");
    open_files_picker(&host, &mut model, ".", crate::picker::PickerKind::Attach)
        .expect("attach browser");
    let picker = model.picker.as_ref().expect("attach picker");
    assert_eq!(picker.kind, crate::picker::PickerKind::Attach);
    assert_eq!(picker.title, "Attach a file · work");
    assert_eq!(
        picker
            .rows
            .iter()
            .map(|row| row.value.as_str())
            .collect::<Vec<_>>(),
        vec!["d:media", "f:media/a.png"]
    );
    // The chosen file row reaches `attach_path`; the direct form is
    // covered by `attach_adds_the_mention_to_the_draft`.
    assert_eq!(
        picker.confirm().map(|choice| choice.value),
        Some("d:media".to_owned())
    );
}

fn turn_end(seq: u64) -> SessionEvent {
    serde_json::from_value(json!({
        "seq": seq,
        "time": seq,
        "type": "turn/end",
        "data": {"turn": 1, "reason": {"kind": "completed"}}
    }))
    .expect("turn/end event")
}

fn approval_ask() -> Ask {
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

fn question_ask() -> Ask {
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

#[test]
fn turn_end_cancels_pending_approval() {
    let link = FakeLink::default();
    let host = HostLink::new(host_exports(&link));
    let mut core = UiCore::new("s1", "/work", None, None);
    let (tx, rx) = channel();
    let ask = Ask {
        reply: tx,
        ..approval_ask()
    };
    assert!(core.try_apply_ask(ask).is_none());
    let mut deferred = Vec::new();
    let _ = fold_bus_pop(
        &host,
        &mut core,
        Pop::Event(BusEvent::SessionEvent {
            session_id: "s1".to_owned(),
            event: turn_end(1),
        }),
        &mut deferred,
    );
    assert_eq!(
        rx.try_recv().expect("delegate")["answer"],
        json!("delegate")
    );
    assert!(core.model.approval.is_none());
}

#[test]
fn turn_end_cancels_pending_question() {
    let link = FakeLink::default();
    let host = HostLink::new(host_exports(&link));
    let mut core = UiCore::new("s1", "/work", None, None);
    let (tx, rx) = channel();
    assert!(
        core.try_apply_ask(Ask {
            reply: tx,
            ..question_ask()
        })
        .is_none()
    );
    let mut deferred = Vec::new();
    let _ = fold_bus_pop(
        &host,
        &mut core,
        Pop::Event(BusEvent::SessionEvent {
            session_id: "s1".to_owned(),
            event: turn_end(1),
        }),
        &mut deferred,
    );
    assert_eq!(rx.try_recv().expect("delegate")["delegate"], json!(true));
    assert!(core.model.question.is_none());
}

#[test]
fn agent_error_cancels_pending_interactions() {
    let link = FakeLink::default();
    let host = HostLink::new(host_exports(&link));
    let mut core = UiCore::new("s1", "/work", None, None);
    let (tx, rx) = channel();
    assert!(
        core.try_apply_ask(Ask {
            reply: tx,
            ..question_ask()
        })
        .is_none()
    );
    let mut deferred = Vec::new();
    let _ = fold_bus_pop(
        &host,
        &mut core,
        Pop::Event(BusEvent::Error {
            session_id: "s1".to_owned(),
            message: "boom".to_owned(),
        }),
        &mut deferred,
    );
    assert_eq!(rx.try_recv().expect("delegate")["delegate"], json!(true));
    assert!(core.model.question.is_none());
}

#[test]
fn session_switch_cancels_pending_interactions() {
    let mut core = UiCore::new("s1", "/work", None, None);
    let (tx, rx) = channel();
    assert!(
        core.try_apply_ask(Ask {
            reply: tx,
            ..approval_ask()
        })
        .is_none()
    );
    let mut deferred = Vec::new();
    core.abandon_session_interactions(&mut deferred);
    assert_eq!(
        rx.try_recv().expect("delegate")["answer"],
        json!("delegate")
    );
    assert!(core.model.approval.is_none());
}

#[test]
fn a_full_ask_lane_answers_the_fail_closed_delegate() {
    let link = FakeLink::default();
    let host = HostLink::new(host_exports(&link));
    let state = ShellState::new(host);
    for _ in 0..super::ASK_CAPACITY {
        let (tx, _rx) = channel();
        state
            .ask_tx
            .try_send(Ask {
                kind: AskKind::Question {
                    agent: Some("s1".to_owned()),
                    call_id: Some("q".to_owned()),
                    questions: Vec::new(),
                },
                reply: tx,
            })
            .expect("fill ask lane");
    }
    let reply = serve_interaction(
        &state,
        INTERACTION_METHOD_APPROVAL,
        br#"{"agent":"s1","tool_name":"bash"}"#,
    )
    .expect("serve");
    let value: Value = serde_json::from_slice(&reply).expect("reply");
    assert_eq!(value["answer"], json!("delegate"));
}

#[test]
fn plugins_picker_lists_the_profile_rows() {
    let link = FakeLink::default();
    let host = HostLink::new(host_exports(&link));
    link.script(
        fr_wire::services::plugin_inventory::SERVICE_NAME,
        fr_wire::services::plugin_inventory::METHOD_LIST,
        json!({"entries":[
            {"entryId":"a","moduleName":"fr-a","enabled":true},
            {"entryId":"b","moduleName":"fr-b","enabled":false}
        ]}),
    );
    let mut model = Model::new("s1", "/work");
    show_plugins(&host, &mut model).expect("plugins");
    let panel = model.info_panel.as_ref().expect("panel");
    assert!(
        panel
            .lines
            .iter()
            .any(|line| line.contains("a · fr-a · enabled"))
    );
    assert!(
        panel
            .lines
            .iter()
            .any(|line| line.contains("b · fr-b · disabled"))
    );
}

#[test]
fn mcp_lists_active_servers_for_the_session() {
    let link = FakeLink::default();
    let host = HostLink::new(host_exports(&link));
    link.script(
        fr_wire::services::mcp_resources::SERVICE_NAME,
        fr_wire::services::mcp_resources::METHOD_LIST_SERVERS,
        json!({"servers":["alpha","beta"]}),
    );
    let mut model = Model::new("s1", "/work");
    show_mcp(&host, &mut model).expect("mcp");
    let panel = model.info_panel.as_ref().expect("panel");
    assert!(panel.lines.iter().any(|line| line.ends_with("alpha")));
    assert!(panel.lines.iter().any(|line| line.ends_with("beta")));
}

#[test]
fn config_picker_renders_namespaces_without_secrets() {
    let link = FakeLink::default();
    let host = HostLink::new(host_exports(&link));
    let namespaces = json!({"namespaces":[{"ns":"llm-primary","revision":3,
        "value":{"api-key":null},"base":{},"user":{},"secrets":[{"path":["api-key"],"set":true}]}]});
    link.script(
        fr_wire::services::settings::SERVICE_NAME,
        fr_wire::services::settings::METHOD_LIST_NAMESPACES,
        namespaces.clone(),
    );
    link.script(
        fr_wire::services::settings::SERVICE_NAME,
        fr_wire::services::settings::METHOD_LIST_NAMESPACES,
        namespaces,
    );
    let mut model = Model::new("s1", "/work");
    run_config(&host, &mut model, &[]).expect("config picker");
    assert_eq!(
        model.picker.as_ref().expect("picker").kind,
        crate::picker::PickerKind::Config
    );
    show_config_namespace(&host, &mut model, "llm-primary").expect("namespace");
    let panel = model.info_panel.as_ref().expect("panel");
    assert!(panel.lines.iter().any(|line| line.contains("llm-primary")));
    assert!(panel.lines.iter().any(|line| line.contains("revision: 3")));
    assert!(!panel.lines.iter().any(|line| line.contains("sk-")));
}

#[test]
fn key_prompt_masks_the_secret_and_writes_the_store() {
    let link = FakeLink::default();
    let host = HostLink::new(host_exports(&link));
    link.script(
        fr_wire::services::credentials::SERVICE_NAME,
        fr_wire::services::credentials::METHOD_SET,
        json!(null),
    );
    let mut model = Model::new("s1", "/work");
    run_key(&host, &mut model, &["DEEPSEEK_API_KEY".to_owned()]).expect("prompt");
    assert_eq!(
        model
            .secret_prompt
            .as_ref()
            .map(|prompt| prompt.reference.as_str()),
        Some("DEEPSEEK_API_KEY")
    );
    let (notice, ok) = store_credential(&host, "DEEPSEEK_API_KEY", "sk-secret");
    assert!(ok, "{notice}");
    let calls = link.calls();
    assert!(calls.iter().any(|(service, method, payload)| {
        service == fr_wire::services::credentials::SERVICE_NAME
            && *method == fr_wire::services::credentials::METHOD_SET
            && payload["value"] == json!("sk-secret")
    }));
}

#[test]
fn key_unset_removes_the_reference() {
    let link = FakeLink::default();
    let host = HostLink::new(host_exports(&link));
    link.script(
        fr_wire::services::credentials::SERVICE_NAME,
        fr_wire::services::credentials::METHOD_UNSET,
        json!(null),
    );
    let mut model = Model::new("s1", "/work");
    run_key(
        &host,
        &mut model,
        &["unset".to_owned(), "DEEPSEEK_API_KEY".to_owned()],
    )
    .expect("unset");
    assert!(link.calls().iter().any(|(service, method, payload)| {
        service == fr_wire::services::credentials::SERVICE_NAME
            && *method == fr_wire::services::credentials::METHOD_UNSET
            && payload["ref"] == json!("DEEPSEEK_API_KEY")
    }));
}

#[test]
fn key_never_records_the_secret() {
    let link = FakeLink::default();
    let host = HostLink::new(host_exports(&link));
    link.script(
        fr_wire::services::credentials::SERVICE_NAME,
        fr_wire::services::credentials::METHOD_SET,
        json!(null),
    );
    let mut model = Model::new("s1", "/work");
    model.secret_prompt = Some(crate::model::SecretPrompt {
        reference: "DEEPSEEK_API_KEY".to_owned(),
        value: "sk-secret".to_owned(),
    });
    let (notice, ok) = store_credential(&host, "DEEPSEEK_API_KEY", "sk-secret");
    assert!(ok, "{notice}");
    model.notice(notice, crate::model::Level::Info);
    assert!(model.history.iter().all(|line| !line.contains("sk-secret")));
    assert!(
        model.blocks.iter().all(|block| {
            !matches!(block, Block::Notice(note) if note.text.contains("sk-secret"))
        })
    );
}

fn changes_marker() -> Model {
    let mut model = Model::new("s1", "/work");
    model.apply_event(&unknown(7, "workspace/changes", json!({"turn": 2})));
    model
}

#[test]
fn changes_summary_opens_the_latest_turn() {
    let link = FakeLink::default();
    let host = HostLink::new(host_exports(&link));
    link.script(
        fr_wire::services::workspace_changes::SERVICE_NAME,
        fr_wire::services::workspace_changes::METHOD_SUMMARY,
        json!({"summary":{"turn":2,"cwd":"/work","total":1,"added":3,"deleted":1,
            "files":[{"path":"a.txt","display":"a.txt","added":3,"deleted":1}]}}),
    );
    let mut model = changes_marker();
    show_changes_summary(&host, &mut model).expect("summary");
    assert!(model.info_panel.as_ref().is_some_and(|panel| {
        panel
            .lines
            .iter()
            .any(|line| line.contains("a.txt · +3 / -1"))
    }));
    assert_eq!(
        model.picker.as_ref().expect("picker").kind,
        crate::picker::PickerKind::Changes
    );
}

#[test]
fn changes_diff_opens_the_selected_file() {
    let link = FakeLink::default();
    let host = HostLink::new(host_exports(&link));
    link.script(
        fr_wire::services::workspace_changes::SERVICE_NAME,
        fr_wire::services::workspace_changes::METHOD_DIFF,
        json!({"diff":{"kind":"text","path":"a.txt","display":"a.txt","before":true,"after":true,
            "coarse":false,"hunks":[{"oldStart":1,"oldLines":1,"newStart":1,"newLines":1,
            "lines":["-old","+new"]}]}}),
    );
    let mut model = changes_marker();
    show_changes_diff(&host, &mut model, "0").expect("diff");
    let panel = model.info_panel.as_ref().expect("panel");
    assert!(panel.lines.iter().any(|line| line == "+new"));
    assert!(panel.lines.iter().any(|line| line == "-old"));
}

#[test]
fn changes_without_a_marker_reports_no_changes() {
    let link = FakeLink::default();
    let host = HostLink::new(host_exports(&link));
    let mut model = Model::new("s1", "/work");
    run_changes(&host, &mut model, &[]).expect("no changes");
    assert!(model.info_panel.is_none());
    assert!(model.blocks.iter().any(|block| {
        matches!(block, Block::Notice(note) if note.text.contains("No workspace changes"))
    }));
}

#[test]
fn terminal_picker_lists_retained_sessions() {
    let link = FakeLink::default();
    let host = HostLink::new(host_exports(&link));
    link.script(
        fr_wire::services::terminals_browser::SERVICE_NAME,
        fr_wire::services::terminals_browser::METHOD_LIST,
        json!({"terminals":[
            {"id":"term-1","title":"bash","state":"running","cwd":"/work","cols":80,"rows":24}
        ]}),
    );
    let model = Model::new("s1", "/work");
    let picker = terminal_picker(&host, &model).expect("terminals");
    assert_eq!(picker.kind, crate::picker::PickerKind::Terminal);
    assert_eq!(picker.rows[0].value, "term-1");
}

#[test]
fn terminal_new_sends_the_create_document() {
    let link = FakeLink::default();
    let host = HostLink::new(host_exports(&link));
    link.script(
        fr_wire::services::terminals_browser::SERVICE_NAME,
        fr_wire::services::terminals_browser::METHOD_CREATE,
        json!({"terminal":{"id":"term-x"}}),
    );
    link.script(
        fr_wire::services::terminals_browser::SERVICE_NAME,
        fr_wire::services::terminals_browser::METHOD_ATTACH_OPEN,
        json!({"stream":{"streamId":"s-1","open":{"sequence":1,"screen":"","info":{"title":"bash"},"writable":true}}}),
    );
    let mut model = Model::new("s1", "/work");
    create_terminal(&host, &mut model, Some("/bin/bash")).expect("create");
    assert!(link.calls().iter().any(|(service, method, payload)| {
        service == fr_wire::services::terminals_browser::SERVICE_NAME
            && *method == fr_wire::services::terminals_browser::METHOD_CREATE
            && payload["request"]["shellPath"] == json!("/bin/bash")
            && payload["cwd"] == json!("/work")
    }));
    assert!(model.terminal.is_some());
}

#[test]
fn terminal_attach_folds_the_snapshot() {
    let link = FakeLink::default();
    let host = HostLink::new(host_exports(&link));
    link.script(
        fr_wire::services::terminals_browser::SERVICE_NAME,
        fr_wire::services::terminals_browser::METHOD_ATTACH_OPEN,
        json!({"stream":{"streamId":"s-1","open":{"sequence":3,"screen":"one\ntwo","info":{"title":"bash"},"writable":true}}}),
    );
    let mut model = Model::new("s1", "/work");
    attach_terminal(&host, &mut model, "term-1").expect("attach");
    let view = model.terminal.as_ref().expect("view");
    assert_eq!(view.stream_id, "s-1");
    assert_eq!(view.lines(), vec!["one", "two"]);
}

#[test]
fn terminal_poll_appends_output_and_updates_state() {
    let link = FakeLink::default();
    let host = HostLink::new(host_exports(&link));
    link.script(
        fr_wire::services::terminals_browser::SERVICE_NAME,
        fr_wire::services::terminals_browser::METHOD_ATTACH_POLL,
        json!({"frames":[
            {"type":"output","sequence":2,"data":"hello\n"},
            {"type":"state","writable":false,"info":{"title":"zsh","state":"exited"}}
        ],"cursor":4,"closed":true}),
    );
    let mut model = Model::new("s1", "/work");
    model.terminal = Some(
        crate::terminal_view::TerminalView::from_open(
            "term-1",
            &json!({"stream":{"streamId":"s-1","open":{"sequence":1,"screen":""}}}),
        )
        .expect("view"),
    );
    poll_terminal(&host, &mut model).expect("poll");
    let view = model.terminal.as_ref().expect("view");
    assert_eq!(view.text, "hello\n");
    assert!(view.closed);
    assert!(!view.writable);
}

#[test]
fn terminal_input_sequence_is_contiguous() {
    let mut view = crate::terminal_view::TerminalView::from_open(
        "term-1",
        &json!({"stream":{"streamId":"s-1","open":{"sequence":1,"screen":""}}}),
    )
    .expect("view");
    assert_eq!(view.input_command("a")["sequence"], json!(1));
    assert_eq!(view.input_command("b")["sequence"], json!(2));
}

#[test]
fn terminal_overlay_owns_keys_and_esc_detaches() {
    let mut model = Model::new("s1", "/work");
    model.terminal = Some(
        crate::terminal_view::TerminalView::from_open(
            "term-1",
            &json!({"stream":{"streamId":"s-1","open":{"sequence":1,"screen":"","writable":true}}}),
        )
        .expect("view"),
    );
    assert_eq!(
        crate::keys::handle_key(&mut model, key(KeyCode::Char('a')), 0),
        KeyAction::TerminalSend("a".to_owned())
    );
    assert_eq!(
        crate::keys::handle_key(&mut model, key(KeyCode::Esc), 0),
        KeyAction::None
    );
    assert!(model.terminal.is_none());

    let mut ctrl_model = Model::new("s1", "/work");
    ctrl_model.terminal = Some(
        crate::terminal_view::TerminalView::from_open(
            "term-1",
            &json!({"stream":{"streamId":"s-1","open":{"sequence":1,"screen":"","writable":true}}}),
        )
        .expect("view"),
    );
    let detach = crossterm::event::KeyEvent::new(
        KeyCode::Char(']'),
        crossterm::event::KeyModifiers::CONTROL,
    );
    assert_eq!(
        crate::keys::handle_key(&mut ctrl_model, detach, 0),
        KeyAction::None
    );
    assert!(ctrl_model.terminal.is_none());

    let mut search_model = Model::new("s1", "/work");
    search_model.terminal = Some(
        crate::terminal_view::TerminalView::from_open(
            "term-1",
            &json!({"stream":{"streamId":"s-1","open":{"sequence":1,"screen":"alpha","writable":true}}}),
        )
        .expect("view"),
    );
    let open_search = crossterm::event::KeyEvent::new(
        KeyCode::Char('F'),
        crossterm::event::KeyModifiers::CONTROL | crossterm::event::KeyModifiers::SHIFT,
    );
    assert_eq!(
        crate::keys::handle_key(&mut search_model, open_search, 0),
        KeyAction::None
    );
    assert!(
        search_model
            .terminal
            .as_ref()
            .is_some_and(|v| v.search().is_some())
    );
    assert_eq!(
        crate::keys::handle_key(&mut search_model, key(KeyCode::Esc), 0),
        KeyAction::None
    );
    assert!(
        search_model
            .terminal
            .as_ref()
            .is_some_and(|v| v.search().is_none())
    );
}

#[test]
fn send_terminal_deposit_carries_the_sequence() {
    let link = FakeLink::default();
    let host = HostLink::new(host_exports(&link));
    link.script(
        fr_wire::services::terminals_browser::SERVICE_NAME,
        fr_wire::services::terminals_browser::METHOD_ATTACH_POLL,
        json!({"frames":[],"cursor":0,"closed":false}),
    );
    let mut view = crate::terminal_view::TerminalView::from_open(
        "term-1",
        &json!({"stream":{"streamId":"s-1","open":{"sequence":1,"screen":""}}}),
    )
    .expect("view");
    let command = view.input_command("x");
    send_terminal_deposit(&host, &view, &command).expect("deposit");
    assert!(link.calls().iter().any(|(service, method, payload)| {
        service == fr_wire::services::terminals_browser::SERVICE_NAME
            && *method == fr_wire::services::terminals_browser::METHOD_ATTACH_POLL
            && payload["deposit"]["sequence"] == json!(1)
    }));
}

#[test]
fn terminal_close_and_rename_use_the_browser_face() {
    let link = FakeLink::default();
    let host = HostLink::new(host_exports(&link));
    link.script(
        fr_wire::services::terminals_browser::SERVICE_NAME,
        fr_wire::services::terminals_browser::METHOD_CLOSE,
        json!({"closed":true}),
    );
    link.script(
        fr_wire::services::terminals_browser::SERVICE_NAME,
        fr_wire::services::terminals_browser::METHOD_RENAME,
        json!({}),
    );
    let mut model = Model::new("s1", "/work");
    close_terminal(&host, &mut model, "term-1").expect("close");
    rename_terminal(&host, &mut model, "term-1", "build").expect("rename");
    let calls = link.calls();
    assert!(
        calls.iter().any(|(_, method, _)| {
            *method == fr_wire::services::terminals_browser::METHOD_CLOSE
        })
    );
    assert!(
        calls.iter().any(|(_, method, _)| {
            *method == fr_wire::services::terminals_browser::METHOD_RENAME
        })
    );
}
#[test]
fn path_completion_lists_dot_relative_directories() {
    let root = std::env::temp_dir().join(format!("fr-tui-path-{}", uuid::Uuid::new_v4()));
    std::fs::create_dir_all(root.join("src")).expect("mkdir");
    std::fs::write(root.join("src/lib.rs"), b"x").expect("write");
    std::fs::write(root.join("readme.md"), b"x").expect("write");
    let dirs = path_completion_items(&root, "./sr");
    assert_eq!(dirs.len(), 1);
    assert_eq!(dirs[0].label, "./src/");
    let files = path_completion_items(&root, "./src/");
    assert_eq!(files.len(), 1);
    assert_eq!(files[0].label, "./src/lib.rs");
    let _ = std::fs::remove_dir_all(&root);
}
#[test]
fn setup_reads_theme_from_entry_config_section() {
    let link = FakeLink::default();
    let host = host_exports(&link);
    let facts = serde_json::json!({
        "app": ["run"],
        "model": {"provider": "deepseek-official", "model": "m"},
        "entryConfig": {"show-reasoning": true, "theme": "light"}
    });
    let bytes = serde_json::to_vec(&facts).expect("facts serialize");
    // SAFETY: the fake vtable stays alive for the activation; the bytes
    // live through the call.
    let handle = unsafe { setup(std::ptr::from_ref(&host), bytes.as_ptr(), bytes.len()) };
    assert!(!handle.is_null(), "activation commits");
    let state = unsafe {
        // SAFETY: the handle is the Box<ShellState> setup allocated.
        &*(handle.cast::<ShellState>())
    };
    let theme = state.theme.lock().expect("theme lock");
    assert_eq!(*theme, Theme::Light);
    drop(theme);
    // SAFETY: reclaim the handle once.
    drop(unsafe { Box::from_raw(handle.cast::<ShellState>()) });
}
#[test]
fn external_editor_preserves_main_screen_mode() {
    use super::{resume_terminal_after_editor, suspend_terminal_for_editor};
    let mut main_screen = Vec::new();
    suspend_terminal_for_editor(&mut main_screen, false).expect("suspend main");
    resume_terminal_after_editor(&mut main_screen, false).expect("resume main");
    let main_text = String::from_utf8_lossy(&main_screen);
    assert!(
        !main_text.contains("?1049"),
        "main-screen mode must never toggle the alternate screen: {main_text:?}"
    );
    assert!(
        main_text.contains("?2004") || main_text.contains("?1000"),
        "paste/mouse modes are still restored"
    );
    let mut alternate = Vec::new();
    suspend_terminal_for_editor(&mut alternate, true).expect("suspend alt");
    resume_terminal_after_editor(&mut alternate, true).expect("resume alt");
    let alternate_text = String::from_utf8_lossy(&alternate);
    assert!(
        alternate_text.contains("\u{1b}[?1049l"),
        "alternate-screen mode leaves the screen: {alternate_text:?}"
    );
    assert!(
        alternate_text.contains("\u{1b}[?1049h"),
        "alternate-screen mode re-enters the screen: {alternate_text:?}"
    );
}

#[test]
fn ui_core_routes_child_session_events_into_subagent_progress() {
    let mut core = UiCore::new("parent", "/work", None, None);
    core.model.subagents.push(crate::model::SubagentRow {
        id: "child-1".to_owned(),
        label: Some("worker".to_owned()),
        mode: "continuable".to_owned(),
        created_at: 1,
    });
    core.model.apply_subagent_start(&json!({
        "id": "child-1",
        "parent": "parent",
        "local": true,
    }));
    core.apply_bus(BusEvent::SessionEvent {
        session_id: "child-1".to_owned(),
        event: SessionEvent {
            seq: SessionSeq::new(1).expect("seq"),
            time: 100,
            data: SessionEventData::ToolCall(ToolCallData {
                turn: 1,
                step: 1,
                call_id: ToolCallId("c1".to_owned()),
                name: "bash".to_owned(),
                arguments: json!({"command": "pwd"}).to_string(),
                extra: RawObject::new(),
            }),
            ignorable: None,
            surface_op: None,
            source_event_seqs: None,
        },
    });
    let progress = core
        .model
        .subagent_progress("child-1")
        .expect("child progress");
    assert_eq!(progress.activity, "bash: pwd");
    assert_eq!(progress.updated_ms, 100);
    core.apply_bus(BusEvent::SessionEvent {
        session_id: "other-child".to_owned(),
        event: SessionEvent {
            seq: SessionSeq::new(2).expect("seq"),
            time: 101,
            data: SessionEventData::TurnStart(fr_wire::event::TurnStartData {
                turn: 1,
                extra: RawObject::new(),
            }),
            ignorable: None,
            surface_op: None,
            source_event_seqs: None,
        },
    });
    assert!(core.model.subagent_progress("other-child").is_none());
}

#[test]
fn base64_clipboard_encoding_matches_rfc4648() {
    assert_eq!(base64_encode(b""), "");
    assert_eq!(base64_encode(b"f"), "Zg==");
    assert_eq!(base64_encode(b"fo"), "Zm8=");
    assert_eq!(base64_encode(b"foo"), "Zm9v");
    assert_eq!(base64_encode(b"hello"), "aGVsbG8=");
}
#[test]
fn clipboard_temp_image_inserts_an_absolute_mention() {
    let mut model = Model::new("s", "/work");
    model.input = "look".to_owned();
    model.caret = 4;
    let path = std::env::temp_dir().join(format!("fr-clipboard-test-{}.png", uuid::Uuid::new_v4()));
    std::fs::write(&path, b"png").expect("write temp");
    let mention = format!("@{}", path.display());
    model.input = format!("{} {mention} ", model.input);
    assert!(model.input.contains(&mention));
    assert!(super::resolve_mention_path("/work", path.to_string_lossy().as_ref()).is_some());
    let _ = std::fs::remove_file(&path);
}

#[test]
fn terminal_resize_reaches_the_ui_loop() {
    assert!(matches!(
        map_poll_event(crossterm::event::Event::Resize(120, 40)),
        Some(super::UiEvent::Resize)
    ));
    assert!(
        map_poll_event(crossterm::event::Event::FocusGained).is_none(),
        "unrelated terminal events stay dropped"
    );
}

#[test]
fn opening_the_terminal_clears_previous_screen_content() {
    use ratatui::backend::Backend as _;
    let mut backend = ratatui::backend::TestBackend::new(12, 3);
    let stale = ratatui::buffer::Cell::new("X");
    backend
        .draw(std::iter::once((0_u16, 0_u16, &stale)))
        .expect("seed prior screen cell");
    let terminal = open_terminal(backend).expect("open terminal");
    assert_eq!(
        terminal.backend().buffer()[(0, 0)].symbol(),
        " ",
        "prior screen bytes are erased before the first frame"
    );
}

#[test]
fn mode_switch_refresh_replays_unchanged_cells() {
    use ratatui::backend::Backend as _;
    use ratatui::widgets::Paragraph;
    let mut terminal =
        open_terminal(ratatui::backend::TestBackend::new(10, 2)).expect("open terminal");
    terminal
        .draw(|frame| frame.render_widget(Paragraph::new("KEEP"), frame.area()))
        .expect("old frame");
    terminal
        .backend_mut()
        .clear()
        .expect("the mode switch clears the screen outside ratatui");
    refresh_after_mode_switch(&mut terminal).expect("refresh");
    terminal
        .draw(|frame| frame.render_widget(Paragraph::new("KEEP"), frame.area()))
        .expect("new frame");
    let buffer = terminal.backend().buffer();
    let row: String = (0..10).map(|x| buffer[(x, 0)].symbol()).collect();
    assert!(
        row.starts_with("KEEP"),
        "the refreshed frame repaints cells that match the old buffer: {row:?}"
    );
}

#[test]
#[expect(
    clippy::too_many_lines,
    reason = "one fixture covers every worker reply arm in order"
)]
fn panel_worker_replies_update_jobs_follow_schedule_terminals_and_changes() {
    let mut model = Model::new("s1", "/work");
    let mut running = JobRow {
        id: "bash-1".to_owned(),
        kind: "bash".to_owned(),
        label: "build".to_owned(),
        status: "running".to_owned(),
        progress: Some("10%".to_owned()),
        detail: None,
        started_at: Some(0),
        finished_at: None,
        output_total: 0,
    };
    apply_worker_reply(
        &mut model,
        WorkerReply::Jobs {
            rows: vec![running.clone()],
        },
    );
    assert_eq!(model.jobs.len(), 1);
    assert!(!model.job_panel_stale);
    apply_worker_reply(
        &mut model,
        WorkerReply::JobsFailed {
            message: "jobs unavailable".to_owned(),
        },
    );
    assert!(model.job_panel_stale);
    model.job_panel_pending_open = true;
    apply_worker_reply(
        &mut model,
        WorkerReply::JobsFailed {
            message: "jobs unavailable".to_owned(),
        },
    );
    assert!(!model.job_panel_pending_open);
    assert!(!model.job_panel);
    assert!(
        model
            .blocks
            .iter()
            .any(|block| matches!(block, Block::Notice(notice)
            if notice.text == "Jobs refresh failed: jobs unavailable"))
    );
    model.job_panel_pending_open = true;
    apply_worker_reply(
        &mut model,
        WorkerReply::Jobs {
            rows: vec![running.clone()],
        },
    );
    assert!(model.job_panel);

    model.job_output = Some(JobOutputPreview::begin_follow("bash-1", Some(&running)));
    apply_worker_reply(
        &mut model,
        WorkerReply::FollowFrames {
            id: "bash-1".to_owned(),
            text: "hello\n".to_owned(),
            lossy: false,
            closed: false,
            cursor: 6,
            job: None,
        },
    );
    let preview = model.job_output.as_ref().expect("preview");
    assert_eq!(preview.lines, vec!["hello"]);
    assert_eq!(preview.output_total, 6);
    running.status = "completed".to_owned();
    running.progress = None;
    running.finished_at = Some(1_000);
    running.output_total = 6;
    apply_worker_reply(
        &mut model,
        WorkerReply::FollowFrames {
            id: "bash-1".to_owned(),
            text: String::new(),
            lossy: false,
            closed: true,
            cursor: 6,
            job: Some(running),
        },
    );
    let preview = model.job_output.as_ref().expect("preview");
    assert!(preview.follow_closed);
    assert_eq!(preview.status, "completed");
    assert_eq!(model.jobs[0].status, "completed");
    assert_eq!(model.jobs[0].progress, None);

    apply_worker_reply(
        &mut model,
        WorkerReply::Schedule {
            count: 2,
            next_ms: Some(60_000),
        },
    );
    assert_eq!(model.schedule_count, 2);
    assert_eq!(model.schedule_next_ms, Some(60_000));
    apply_worker_reply(
        &mut model,
        WorkerReply::ScheduleFailed {
            message: "schedule down".to_owned(),
        },
    );
    apply_worker_reply(&mut model, WorkerReply::Terminals { count: 3 });
    assert_eq!(model.terminal_count, 3);
    apply_worker_reply(
        &mut model,
        WorkerReply::TerminalsFailed {
            message: "terminals down".to_owned(),
        },
    );
    assert!(
        model
            .blocks
            .iter()
            .any(|block| matches!(block, Block::Notice(notice)
            if notice.text == "Schedule refresh failed: schedule down"))
    );
    assert!(
        model
            .blocks
            .iter()
            .any(|block| matches!(block, Block::Notice(notice)
            if notice.text == "Terminal refresh failed: terminals down"))
    );
    model.apply_event(&unknown_event(9, "workspace/changes", &json!({"turn": 1})));
    let seq = model.changes.expect("marker").seq;
    apply_worker_reply(
        &mut model,
        WorkerReply::Changes {
            seq,
            total: Some(4),
        },
    );
    assert_eq!(model.changes_total, Some(4));
}

#[test]
fn workflow_bus_events_are_scoped_to_recorded_session_runs() {
    let mut core = UiCore::new("s1", "/work", None, None);
    core.apply_bus(BusEvent::Workflow {
        type_name: "workflow/start",
        payload: json!({"id": "wf-foreign", "meta": {"name": "foreign"}}),
    });
    assert!(
        core.model.workflows.is_empty(),
        "a foreign workflow cannot enter the current session view"
    );
    core.apply_bus(BusEvent::SessionEvent {
        session_id: "s1".to_owned(),
        event: unknown_event(
            1,
            "tool-workflow/run-start",
            &json!({"runId": "wf-own", "name": "own"}),
        ),
    });
    assert!(core.model.owns_workflow_run("wf-own"));
    core.apply_bus(BusEvent::Workflow {
        type_name: "workflow/phase",
        payload: json!({
            "info": {"id": "wf-own", "meta": {"name": "own"}},
            "title": "Scan",
        }),
    });
    assert_eq!(core.model.workflows.len(), 1);
    assert_eq!(core.model.workflows[0].name, "own");
    assert_eq!(core.model.workflows[0].phase_title.as_deref(), Some("Scan"));
    core.apply_bus(BusEvent::Workflow {
        type_name: "workflow/end",
        payload: json!({
            "info": {"id": "wf-foreign", "meta": {"name": "foreign"}},
            "result": {"stopReason": "completed", "agentsStarted": 0},
        }),
    });
    assert_eq!(core.model.workflows.len(), 1);
}

#[test]
fn worker_reply_backpressure_does_not_drop_the_second_report() {
    let (tx, mut rx) = tokio::sync::mpsc::channel::<super::WorkerReport>(1);
    let stop = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
    super::send_worker_report(
        &tx,
        &stop,
        "s1",
        WorkerReply::Schedule {
            count: 1,
            next_ms: None,
        },
    );
    let sender_stop = std::sync::Arc::clone(&stop);
    let handle = std::thread::spawn(move || {
        super::send_worker_report(&tx, &sender_stop, "s1", WorkerReply::Terminals { count: 2 });
    });
    std::thread::sleep(std::time::Duration::from_millis(20));
    assert!(!handle.is_finished(), "the sender backpressures while full");
    let first = rx.try_recv().expect("first report");
    assert!(matches!(first.reply, WorkerReply::Schedule { .. }));
    let second = rx.blocking_recv().expect("second report after drain");
    assert!(matches!(second.reply, WorkerReply::Terminals { count: 2 }));
    handle.join().expect("sender finishes");
}

fn unknown_event(seq: u64, type_name: &str, data: &Value) -> fr_wire::event::SessionEvent {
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

#[test]
#[expect(
    clippy::too_many_lines,
    reason = "one fixture exercises every wire helper in order"
)]
fn panel_worker_helpers_fetch_job_follow_schedule_terminal_and_changes() {
    let link = FakeLink::default();
    let host = HostLink::new(host_exports(&link));
    link.script(
        fr_wire::services::jobs::SERVICE_NAME,
        fr_wire::services::jobs::METHOD_LIST,
        json!({"jobs": [{
            "id": "bash-1", "kind": "bash", "label": "build",
            "status": "running", "progress": "50%",
            "started_at": 0.0, "output": {"total": 12}
        }]}),
    );
    let rows = fetch_jobs_list(&host, "s1").expect("list");
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].kind, "bash");
    assert_eq!(rows[0].output_total, 12);
    assert_eq!(rows[0].started_at, Some(0));

    link.script(
        fr_wire::services::jobs::SERVICE_NAME,
        fr_wire::services::jobs::METHOD_LIFECYCLE_SUBSCRIBE,
        json!({"token": 7, "cursor": 3}),
    );
    assert_eq!(lifecycle_subscribe(&host, "s1").expect("subscribe"), (7, 3));
    link.script(
        fr_wire::services::jobs::SERVICE_NAME,
        fr_wire::services::jobs::METHOD_ROWS,
        json!({"changed": true, "cursor": 9, "rows": [{
            "id": "bash-2", "kind": "bash", "label": "lint",
            "status": "running", "startedAt": 1.0,
            "output": {"total": 5}
        }]}),
    );
    let (changed, cursor, rows) = lifecycle_rows(&host, "s1", 7, 3).expect("rows");
    assert!(changed);
    assert_eq!(cursor, 9);
    assert_eq!(rows[0].id, "bash-2");
    assert_eq!(rows[0].output_total, 5);

    link.script(
        fr_wire::services::jobs::SERVICE_NAME,
        fr_wire::services::jobs::METHOD_FOLLOW_OPEN,
        json!({
            "token": 4, "cursor": 0,
            "opened": {
                "id": "bash-1", "kind": "bash", "label": "build",
                "status": "running", "startedAt": 0.0,
                "output": {"total": 0}
            }
        }),
    );
    let (token, opened) = open_job_follow(&host, "s1", "bash-1").expect("follow open");
    assert_eq!(token, 4);
    assert_eq!(opened.label, "build");
    link.script(
        fr_wire::services::jobs::SERVICE_NAME,
        fr_wire::services::jobs::METHOD_FOLLOW_POLL,
        json!({
            "frames": [
                {"type": "output", "chunks": [{"text": "hi\n"}]},
                {"type": "status", "job": {
                    "id": "bash-1", "kind": "bash", "label": "build",
                    "status": "completed", "finishedAt": 1000.0,
                    "output": {"total": 3}
                }}
            ],
            "cursor": 3,
            "closed": true
        }),
    );
    let batch = poll_job_follow(&host, 4).expect("follow poll");
    assert_eq!(batch.text, "hi\n");
    assert_eq!(batch.cursor, 3);
    assert!(batch.closed);
    assert_eq!(batch.job.expect("status job").status, "completed");

    link.script(
        fr_wire::services::jobs::SERVICE_NAME,
        fr_wire::services::jobs::METHOD_KILL,
        json!({"result": "requested"}),
    );
    kill_job_with_session(&host, "s1", "bash-1").expect("kill succeeds");

    link.script(
        fr_wire::services::schedule::SERVICE_NAME,
        fr_wire::services::schedule::METHOD_LIST,
        json!({"records": [
            {"id": "r1", "title": "later", "scheduledAt": "1970-01-01T00:01:00.000Z"},
            {"id": "r2", "title": "soon", "scheduledAt": "1970-01-01T00:00:30.000Z"}
        ]}),
    );
    let (count, next_ms) = fetch_schedule_snapshot(&host, "s1").expect("schedule");
    assert_eq!(count, 2);
    assert_eq!(next_ms, Some(30_000));

    link.script(
        fr_wire::services::terminals_browser::SERVICE_NAME,
        fr_wire::services::terminals_browser::METHOD_LIST,
        json!({"terminals": [{"id": "t1"}, {"id": "t2"}]}),
    );
    assert_eq!(fetch_terminal_count(&host, "s1").expect("terminals"), 2);

    link.script(
        fr_wire::services::workspace_changes::SERVICE_NAME,
        fr_wire::services::workspace_changes::METHOD_SUMMARY,
        json!({"summary": {"total": 3}}),
    );
    assert_eq!(
        fetch_changes_total(&host, "s1", 5).expect("changes"),
        Some(3)
    );
    link.script(
        fr_wire::services::workspace_changes::SERVICE_NAME,
        fr_wire::services::workspace_changes::METHOD_SUMMARY,
        json!({"summary": {"total": 0}}),
    );
    assert_eq!(fetch_changes_total(&host, "s1", 5).expect("changes"), None);
}

#[test]
fn working_directory_change_drives_file_completion_from_new_cwd() {
    let root = std::env::temp_dir().join(format!(
        "fr-tui-cwd-completion-{}",
        uuid::Uuid::new_v4().simple()
    ));
    let old = root.join("old");
    let new = root.join("new");
    std::fs::create_dir_all(&old).expect("old dir");
    std::fs::create_dir_all(&new).expect("new dir");
    std::fs::write(old.join("fresh-old.txt"), b"old").expect("old file");
    std::fs::write(new.join("fresh-new.txt"), b"new").expect("new file");
    let mut model = Model::new("s1", &old.to_string_lossy());
    model.apply_event(&unknown_event(
        1,
        "working-directory/change",
        &json!({"cwd": new.to_string_lossy()}),
    ));
    assert_eq!(model.cwd, new.to_string_lossy());
    let items = file_completion_items(std::path::Path::new(&model.cwd), "fresh");
    assert!(
        items
            .iter()
            .any(|item| item.label.contains("fresh-new.txt")),
        "the new cwd completion items: {items:?}"
    );
    assert!(
        items
            .iter()
            .all(|item| !item.label.contains("fresh-old.txt")),
        "the old cwd must not leak into completion: {items:?}"
    );
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn utc_instant_parser_matches_canonical_schedule_timestamps() {
    assert_eq!(parse_utc_instant_ms("1970-01-01T00:00:00.000Z"), Some(0));
    assert_eq!(
        parse_utc_instant_ms("1970-01-01T00:01:00.000Z"),
        Some(60_000)
    );
    assert_eq!(
        parse_utc_instant_ms("2000-01-01T00:00:00.000Z"),
        Some(946_684_800_000)
    );
    assert_eq!(parse_utc_instant_ms("not-a-time"), None);
}

#[test]
fn descriptor_listens_to_schedule_goal_and_workflow_events() {
    let parsed: Value = serde_json::from_slice(DESCRIPTOR).expect("descriptor json");
    assert_eq!(parsed["listen"]["schedule/changed"], json!(11));
    assert_eq!(parsed["listen"]["goal/activation-changed"], json!(12));
    assert_eq!(parsed["listen"]["workflow/start"], json!(13));
    assert_eq!(parsed["listen"]["workflow/end"], json!(18));
    assert!(matches!(
        decode_event(11, b"{}").expect("schedule decoded"),
        BusEvent::ScheduleChanged
    ));
    assert!(matches!(
        decode_event(
            12,
            br#"{"sessionId":"s1","goal":{"id":"g1","revision":1,"activation":"disarmed"}}"#
        )
        .expect("goal decoded"),
        BusEvent::GoalActivation { session_id, .. } if session_id == "s1"
    ));
    assert!(matches!(
        decode_event(13, br#"{"id":"wf-1","meta":{"name":"audit"}}"#).expect("workflow decoded"),
        BusEvent::Workflow {
            type_name: "workflow/start",
            ..
        }
    ));
}

#[test]
fn status_notice_shows_sandbox_approval_and_complete_goal() {
    let link = FakeLink::default();
    let host = HostLink::new(host_exports(&link));
    link.script(
        fr_wire::services::agent::SERVICE_NAME,
        fr_wire::services::agent::METHOD_STATUS,
        json!({"status": "idle"}),
    );
    let mut model = Model::new("s1", "/work");
    model.preset = "standard".to_owned();
    model.sandbox_mode = Some("workspace-write".to_owned());
    model.approval_policy = Some("ask".to_owned());
    model.goal_phase = Some("complete".to_owned());
    let text = status_notice(&host, &model);
    assert!(text.contains("permissions  standard"), "{text}");
    assert!(text.contains("sandbox      workspace-write"), "{text}");
    assert!(text.contains("approval     ask"), "{text}");
    assert!(text.contains("goal         complete"), "{text}");
}

#[test]
fn ui_core_folds_working_directory_change_and_clears_stale_branch() {
    let mut core = UiCore::new("s1", "/work", None, None);
    core.model.git_branch = Some("main".to_owned());
    let temp =
        std::env::temp_dir().join(format!("fr-tui-non-git-{}", uuid::Uuid::new_v4().simple()));
    std::fs::create_dir_all(&temp).expect("temp dir");
    let event = fr_wire::event::SessionEvent {
        seq: fr_wire::ids::SessionSeq::new(1).expect("seq"),
        time: 1,
        data: fr_wire::event::SessionEventData::Unknown(fr_wire::event::UnknownEventData {
            type_name: "working-directory/change".to_owned(),
            data: json!({"cwd": temp.to_string_lossy()})
                .as_object()
                .expect("object")
                .clone(),
        }),
        ignorable: None,
        surface_op: None,
        source_event_seqs: None,
    };
    core.apply_bus(BusEvent::SessionEvent {
        session_id: "s1".to_owned(),
        event,
    });
    assert_eq!(core.model.cwd, temp.to_string_lossy());
    assert_eq!(
        core.model.git_branch, None,
        "a non-git directory clears the old branch"
    );
    let _ = std::fs::remove_dir(&temp);
}
