// Rust guideline compliant 2026-12-23
//! Workflow Studio fold, rendering and control-flow tests.

use std::sync::Mutex;

use dougong_abi::STATUS_OK;
use fr_host_link::HostLink;
use serde_json::{Value, json};

use crate::plugin_shell::{METHOD_COMMAND, METHOD_DESCRIBE, SERVICE_NAME, descriptor_value};
use crate::state::{MAX_RUNS, StudioMode, StudioState};

#[derive(Debug, Default)]
struct FakeHost {
    calls: Mutex<Vec<(String, u32, Value)>>,
    frame_events: Mutex<Vec<Value>>,
}

impl FakeHost {
    fn has_call(&self, service: &str, method: u32) -> bool {
        self.calls
            .lock()
            .expect("calls")
            .iter()
            .any(|(name, selector, _)| name == service && *selector == method)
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
    // SAFETY: the harness passes the FakeHost pointer as host_handle and
    // valid borrowed buffers for the call.
    let host = unsafe { &*host.cast::<FakeHost>() };
    // SAFETY: the host passes a valid service-name byte range for this call.
    let service =
        String::from_utf8_lossy(unsafe { fr_host_link::read_host_slice(service, service_len) })
            .into_owned();
    let payload: Value = if in_len == 0 || in_data.is_null() {
        Value::Null
    } else {
        // SAFETY: in_len is nonzero and in_data is valid for in_len bytes.
        serde_json::from_slice(unsafe { fr_host_link::read_host_slice(in_data, in_len) })
            .unwrap_or(Value::Null)
    };
    host.calls
        .lock()
        .expect("calls")
        .push((service.clone(), method, payload));
    let reply = match (service.as_str(), method) {
        ("working-directory", 1 | 3) => json!({ "cwd": "/ws" }),
        ("session-persistence", 9) => json!({
            "events": host.frame_events.lock().expect("events").clone(),
            "total": 1,
            "header": null,
            "inheritedEventCount": 0,
            "surface": [],
        }),
        ("tui-view", 23) => json!({ "opened": true }),
        ("tui-view", 24) => json!({ "closed": true }),
        ("workflowEngine", 5) => json!({ "paused": true }),
        ("workflowEngine", 6) => json!({ "paused": false }),
        ("workflowEngine", 7) => json!({ "stopped": true }),
        ("workflowEngine", 8) => json!({ "childId": "child-new", "attempt": 2 }),
        ("workflowLibrary", 1) => json!({ "scripts": [] }),
        ("workflowLibrary", 2) => json!({
            "path": "/ws/.fly-rafter/workflows/audit.js",
            "command": "/audit"
        }),
        _ => json!({}),
    };
    let bytes = serde_json::to_vec(&reply).unwrap_or_default();
    if bytes.len() > cap {
        return dougong_abi::STATUS_CAPACITY;
    }
    // SAFETY: `out` is a valid caller-owned cap-sized buffer per the vtable
    // contract.
    unsafe {
        std::ptr::copy_nonoverlapping(bytes.as_ptr(), out, bytes.len());
        *out_len = bytes.len();
    }
    STATUS_OK
}

fn host_link(host: &FakeHost) -> HostLink {
    let mut exports = fr_wire::vtable::inert_host_exports();
    exports.host_handle = std::ptr::from_ref(host).cast_mut().cast();
    exports.require = fake_require;
    HostLink::new(exports)
}

fn seed_durable_run(state: &mut StudioState) {
    state.fold_record(
        "tool-workflow/run-start",
        json!({"runId": "wf-1", "name": "audit"})
            .as_object()
            .expect("map"),
        1_000,
    );
    state.fold_record(
        "workflow-obs/run",
        json!({
            "runId": "wf-1",
            "name": "audit",
            "meta": {
                "name": "audit",
                "description": "audit flow",
                "phases": [{"title": "Scan"}, {"title": "Review"}],
            },
            "script": "return 1;",
        })
        .as_object()
        .expect("map"),
        1_000,
    );
    state.fold_record(
        "workflow-obs/phase",
        json!({"runId": "wf-1", "title": "Scan", "index": 1})
            .as_object()
            .expect("map"),
        1_100,
    );
    state.fold_record(
        "workflow-obs/agent",
        json!({
            "runId": "wf-1",
            "seq": 1,
            "attempt": 1,
            "label": "docs",
            "phase": "Scan",
            "childId": "child-1",
            "prompt": "audit docs",
        })
        .as_object()
        .expect("map"),
        1_200,
    );
    state.fold_record(
        "workflow-obs/agent-end",
        json!({
            "runId": "wf-1",
            "seq": 1,
            "attempt": 1,
            "childId": "child-1",
            "outcome": "completed",
        })
        .as_object()
        .expect("map"),
        1_500,
    );
    state.fold_record(
        "workflow-obs/control",
        json!({"runId": "wf-1", "action": "pause"})
            .as_object()
            .expect("map"),
        1_600,
    );
    state.mode = Some(StudioMode::Run {
        run_id: "wf-1".to_owned(),
    });
    state.session_id = "s1".to_owned();
    state.cwd = "/ws".to_owned();
    state.open = true;
    state.selected = Some(1);
}

#[test]
fn cold_fold_reconstructs_phases_agents_attempts_script_and_paused_state() {
    let mut state = StudioState::default();
    seed_durable_run(&mut state);
    let run = state.current_run().expect("run");
    assert_eq!(run.name, "audit");
    assert_eq!(run.phases.len(), 2);
    assert_eq!(run.phases[0].entered_ms, Some(1_100));
    assert_eq!(run.agents.len(), 1);
    assert_eq!(run.agents[0].label, "docs");
    assert_eq!(run.agents[0].prompt.as_deref(), Some("audit docs"));
    assert_eq!(run.agents[0].attempts.len(), 1);
    assert_eq!(run.agents[0].outcome.as_deref(), Some("completed"));
    assert_eq!(run.script.as_deref(), Some("return 1;"));
    assert!(run.paused);
    assert!(state.data.workflow_owned.contains("wf-1"));
}

#[test]
fn studio_frames_render_board_timeline_graph_inspector_and_compact() {
    let mut state = StudioState::default();
    seed_durable_run(&mut state);
    let host = FakeHost::default();
    let link = host_link(&host);
    for (width, height) in [(120, 30), (90, 24), (48, 10)] {
        let reply = state.frame(&link, width, height, 2_000, None);
        assert!(!reply.lines.is_empty(), "{width}x{height}");
        let rendered = render_plain(&reply.lines);
        assert!(
            rendered.contains("audit") || rendered.contains("Workflow"),
            "{width}x{height}: {rendered}"
        );
    }
    let first = state.frame(&link, 120, 30, 2_000, Some(state.revision));
    assert!(!first.unchanged || !first.lines.is_empty());
    let repeated = state.frame(&link, 120, 30, 2_000, Some(first.revision));
    assert!(repeated.unchanged);
    assert_eq!(repeated.lines, Vec::new());
    state.view = crate::model::WorkflowStudioView::Timeline;
    let timeline = render_plain(&state.frame(&link, 120, 30, 2_000, None).lines);
    assert!(
        timeline.contains("Timeline") || timeline.contains("concurrency"),
        "{timeline}"
    );
    state.view = crate::model::WorkflowStudioView::Graph;
    let graph = render_plain(&state.frame(&link, 120, 30, 2_000, None).lines);
    assert!(
        graph.contains("phase flow") || graph.contains("Scan"),
        "{graph}"
    );
    state.inspector = true;
    let inspector = render_plain(&state.frame(&link, 120, 30, 2_000, None).lines);
    assert!(inspector.contains("attempts") || inspector.contains("audit docs"));
    state.save_dialog = Some(crate::model::WorkflowSaveDialog {
        scope: "project".to_owned(),
        path: "/ws/.fly-rafter/workflows/audit.js".to_owned(),
        command: "/audit".to_owned(),
        exists: true,
        overwrite_armed: false,
    });
    let dialog = render_plain(&state.frame(&link, 120, 30, 2_000, None).lines);
    assert!(dialog.contains("Save workflow script"));
    assert!(dialog.contains("arms overwrite"));
}

#[test]
fn key_routing_drives_pause_stop_restart_save_and_close_stack() {
    let mut state = StudioState::default();
    seed_durable_run(&mut state);
    let host = FakeHost::default();
    let link = host_link(&host);
    let key = |code: &str, ch: Option<&str>| fr_wire::services::tui_view::Key {
        code: code.to_owned(),
        ch: ch.map(str::to_owned),
        ctrl: false,
        alt: false,
        shift: false,
    };
    let reply = state.handle_key(&link, "s1", &key("char", Some("p")), 2_000);
    assert!(reply.redraw);
    assert!(host.has_call("workflowEngine", 6), "paused run resumes");
    let reply = state.handle_key(&link, "s1", &key("char", Some("x")), 2_000);
    assert!(reply.redraw);
    assert!(state.confirm.is_some());
    state.handle_key(&link, "s1", &key("char", Some("x")), 2_000);
    assert!(host.has_call("workflowEngine", 7), "stop agent");
    state.handle_key(&link, "s1", &key("char", Some("r")), 2_000);
    assert!(state.confirm.is_some());
    state.handle_key(&link, "s1", &key("enter", None), 2_000);
    assert!(host.has_call("workflowEngine", 8), "restart agent");
    state.handle_key(&link, "s1", &key("char", Some("p")), 2_000);
    assert!(host.has_call("workflowEngine", 5), "running run pauses");
    state.handle_key(&link, "s1", &key("char", Some("p")), 2_000);
    assert!(
        host.has_call("workflowEngine", 6),
        "paused run resumes again"
    );
    state.handle_key(&link, "s1", &key("char", Some("s")), 2_000);
    assert!(state.save_dialog.is_some());
    state.handle_key(&link, "s1", &key("char", Some("u")), 2_000);
    assert_eq!(
        state
            .save_dialog
            .as_ref()
            .map(|dialog| dialog.scope.as_str()),
        Some("user")
    );
    state.handle_key(&link, "s1", &key("char", Some("u")), 2_000);
    state.handle_key(&link, "s1", &key("char", Some("s")), 2_000);
    assert!(state.save_dialog.is_none());
    assert!(host.has_call("workflowLibrary", 2));
    let closed = state.handle_key(&link, "s1", &key("esc", None), 2_000);
    assert!(closed.close);
    assert!(!state.open);
    assert_eq!(state.data.workflows, Vec::new());
}

#[test]
fn open_session_loads_durable_log_and_closes_by_releasing_state() {
    let host = FakeHost::default();
    host.frame_events.lock().expect("events").push(json!({
        "type": "workflow-obs/run",
        "time": 1_000,
        "data": {
            "runId": "wf-cold",
            "name": "cold",
            "meta": {"name": "cold", "description": "cold run"},
            "script": "return 2;",
        },
    }));
    let link = host_link(&host);
    let mut state = StudioState::default();
    state.open_session(&link, "s1").expect("open");
    assert!(state.open);
    assert_eq!(state.session_id, "s1");
    assert_eq!(state.cwd, "/ws");
    assert_eq!(state.data.workflows.len(), 1);
    assert!(matches!(state.mode, Some(StudioMode::Run { .. })));
    assert!(host.has_call("tui-view", 23));
    let first = state.frame(&link, 80, 24, 2_000, None);
    assert_ne!(first.lines, Vec::new());
    state.reset();
    assert!(!state.open);
    assert_eq!(state.data.workflows, Vec::new());
    assert!(state.progress.is_empty());
    assert!(state.previews.is_empty());
    let empty = state.frame(&link, 80, 24, 2_000, None);
    assert_eq!(empty.lines, Vec::new());
}

#[test]
fn live_child_session_events_fold_progress_and_workflow_events_require_ownership() {
    let mut state = StudioState::default();
    seed_durable_run(&mut state);
    state.handle_session_event(&json!({
        "sessionId": "child-1",
        "event": {
            "type": "tool/call",
            "time": 2_000,
            "data": {"name": "bash", "arguments": "{\"command\":\"cargo test\"}"}
        }
    }));
    assert_eq!(
        state
            .progress
            .get("child-1")
            .map(|progress| progress.activity.as_str()),
        Some("bash: cargo test")
    );
    state.handle_workflow_event(
        "workflow/phase",
        &json!({
            "info": {"id": "wf-foreign", "meta": {"name": "foreign"}},
            "title": "Hijack"
        }),
        2_000,
    );
    assert_eq!(state.data.workflows.len(), 1, "foreign runs are ignored");
    state.handle_workflow_event(
        "workflow/phase",
        &json!({
            "info": {"id": "wf-1", "meta": {"name": "audit"}},
            "title": "Review"
        }),
        2_100,
    );
    assert_eq!(
        state.data.workflows[0].phase_title.as_deref(),
        Some("Review")
    );
}

#[test]
fn caps_bound_runs_and_logs() {
    let mut state = StudioState::default();
    for index in 0..(MAX_RUNS + 5) {
        state.fold_record(
            "workflow-obs/run",
            json!({
                "runId": format!("wf-{index}"),
                "name": format!("run-{index}"),
                "meta": {"name": format!("run-{index}"), "description": "d"},
                "script": "return 1;",
            })
            .as_object()
            .expect("map"),
            i64::try_from(index).unwrap_or(i64::MAX),
        );
    }
    assert!(state.data.workflows.len() <= MAX_RUNS);
}

#[test]
fn descriptor_registers_surface_endpoints_and_service_commands() {
    let descriptor = descriptor_value();
    assert_eq!(descriptor["name"], json!("fr-workflow-studio"));
    assert_eq!(descriptor["provide"], json!([SERVICE_NAME]));
    assert_eq!(descriptor["listen"]["session/event"], json!(7));
    assert_eq!(descriptor["listen"]["workflow/start"], json!(1));
    assert_eq!(METHOD_DESCRIBE, 0);
    assert_eq!(METHOD_COMMAND, 4);
}

fn render_plain(lines: &[fr_wire::services::tui_view::FrameLine]) -> String {
    lines
        .iter()
        .map(|line| {
            line.spans
                .iter()
                .map(|span| span.text.as_str())
                .collect::<String>()
        })
        .collect::<Vec<_>>()
        .join("\n")
}
