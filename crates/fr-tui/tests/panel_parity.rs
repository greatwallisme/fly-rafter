//! Panel parity acceptance tests for the frozen panel-parity scope (PRD 19.2 entry 88).

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use fr_tui::env::ColorMode;
use fr_tui::keys::{KeyAction, handle_key};
use fr_tui::model::{
    JobOutputPreview, JobRow, Level, Model, PlanPreview, WorkflowDetailView, WorkflowOverlay,
};
use fr_tui::theme::Palette;
use fr_tui::ui;
use fr_wire::event::{SessionEvent, SessionEventData, UnknownEventData};
use fr_wire::ids::SessionSeq;
use fr_wire::message::Message;
use ratatui::Terminal;
use ratatui::backend::TestBackend;
use serde_json::{Value, json};

fn event(seq: u64, time: i64, data: SessionEventData) -> SessionEvent {
    SessionEvent {
        seq: SessionSeq::new(seq).expect("seq"),
        time,
        data,
        ignorable: None,
        surface_op: None,
        source_event_seqs: None,
    }
}

fn unknown(seq: u64, time: i64, type_name: &str, data: Value) -> SessionEvent {
    let Value::Object(data) = data else {
        panic!("unknown-event data must be an object");
    };
    event(
        seq,
        time,
        SessionEventData::Unknown(UnknownEventData {
            type_name: type_name.to_owned(),
            data,
        }),
    )
}

fn screen(model: &mut Model, width: u16, height: u16, mode: ColorMode, now_ms: i64) -> String {
    let backend = TestBackend::new(width, height);
    let mut terminal = Terminal::new(backend).expect("terminal");
    terminal
        .draw(|frame| ui::draw(frame, model, &Palette::default(), mode, now_ms))
        .expect("draw");
    let buffer = terminal.backend().buffer();
    let mut out = String::new();
    for y in 0..buffer.area.height {
        for x in 0..buffer.area.width {
            out.push_str(buffer[(x, y)].symbol());
        }
        out.push('\n');
    }
    out
}

const fn key(code: KeyCode) -> KeyEvent {
    KeyEvent::new(code, KeyModifiers::NONE)
}

const fn ctrl(ch: char) -> KeyEvent {
    KeyEvent::new(KeyCode::Char(ch), KeyModifiers::CONTROL)
}

fn todo_event(statuses: &[(&str, &str)]) -> SessionEvent {
    unknown(
        1,
        1,
        "todo/write",
        json!({
            "todos": statuses
                .iter()
                .map(|(content, status)| json!({"content": content, "status": status}))
                .collect::<Vec<_>>()
        }),
    )
}

fn job_row(id: &str, status: &str, started: i64, finished: Option<i64>) -> JobRow {
    JobRow {
        id: id.to_owned(),
        kind: "bash".to_owned(),
        label: "build".to_owned(),
        status: status.to_owned(),
        progress: None,
        detail: None,
        started_at: Some(started),
        finished_at: finished,
        output_total: 0,
    }
}

fn notice_message(id: &str, summary: &str, text: &str) -> Message {
    serde_json::from_value(json!({
        "role": "user",
        "id": id,
        "content": [{"type": "text", "text": text}],
        "source": {"kind": "tool-jobs", "form": "notice", "summary": summary},
    }))
    .expect("task notification message")
}

#[test]
fn todo_first_write_auto_expands_and_ctrl_t_collapses_to_strip() {
    let mut model = Model::new("s1", "/work");
    model.apply_event(&todo_event(&[
        ("Inspect TUI model", "completed"),
        ("Design job dock", "in_progress"),
        ("Add tests", "pending"),
    ]));
    assert!(model.task_panel, "the first todo/write auto-expands");
    let frame = screen(&mut model, 80, 24, ColorMode::None, 0);
    assert!(
        frame.contains("tasks · 1/3 done · 1 in progress"),
        "{frame}"
    );
    assert!(frame.contains("● Design job dock"), "{frame}");

    assert_eq!(handle_key(&mut model, ctrl('t'), 0), KeyAction::None);
    assert!(!model.task_panel);
    let frame = screen(&mut model, 80, 24, ColorMode::None, 0);
    assert!(
        frame.contains("● Design job dock  ·  1/3 tasks  ·  ctrl+t expand"),
        "{frame}"
    );

    model.apply_event(&todo_event(&[
        ("Inspect TUI model", "completed"),
        ("Design job dock", "completed"),
        ("Add tests", "completed"),
    ]));
    let frame = screen(&mut model, 80, 24, ColorMode::None, 0);
    assert!(
        frame.contains("✓ all tasks done  ·  3/3 tasks  ·  ctrl+t expand"),
        "{frame}"
    );

    let mut empty = Model::new("s2", "/work");
    assert_eq!(handle_key(&mut empty, ctrl('t'), 0), KeyAction::None);
    assert!(!empty.task_panel);
    empty.apply_event(&todo_event(&[]));
    let frame = screen(&mut empty, 80, 24, ColorMode::None, 0);
    assert!(!frame.contains("tasks ·"), "{frame}");
    assert!(!frame.contains("ctrl+t expand"), "{frame}");
}

#[test]
fn todo_panel_keeps_active_rows_visible_and_summarizes_overflow() {
    let mut model = Model::new("s1", "/work");
    let rows = [
        ("one", "pending"),
        ("two", "pending"),
        ("three", "pending"),
        ("four", "pending"),
        ("five", "pending"),
        ("six", "pending"),
        ("seven", "in_progress"),
        ("eight", "pending"),
    ];
    model.apply_event(&todo_event(&rows));
    let frame = screen(&mut model, 80, 30, ColorMode::None, 0);
    assert!(
        frame.contains("● seven"),
        "active row stays visible: {frame}"
    );
    assert!(frame.contains("… +3 more tasks"), "{frame}");
    assert!(
        frame.contains("tasks · 0/8 done · 1 in progress"),
        "{frame}"
    );
}

#[test]
fn job_events_drive_strip_footer_sorting_and_settled_history() {
    let mut model = Model::new("s1", "/work");
    model.apply_event(&unknown(
        1,
        0,
        "job/registered",
        json!({
            "jobId": "bash-1",
            "owner": "s1",
            "kind": "bash",
            "label": "cargo test",
            "startedAt": 0,
        }),
    ));
    let frame = screen(&mut model, 120, 24, ColorMode::None, 12_000);
    assert!(
        frame.contains("● 1 running · bash cargo test 12s · /jobs manage"),
        "{frame}"
    );
    assert!(frame.contains("jobs 1"), "{frame}");

    model.apply_event(&unknown(
        2,
        4_000,
        "job/settled",
        json!({
            "jobId": "bash-1",
            "owner": "s1",
            "kind": "bash",
            "label": "cargo test",
            "startedAt": 0,
            "finishedAt": 4_000,
            "status": "completed",
            "cause": "producer",
            "producerReported": true,
            "detail": "exit code: 0",
        }),
    ));
    model.job_panel = true;
    let frame = screen(&mut model, 120, 24, ColorMode::None, 8_000);
    assert!(frame.contains("jobs · 1 total"), "{frame}");
    assert!(frame.contains("✓ bash"), "{frame}");
    assert!(frame.contains("completed · 4s ago · exit 0"), "{frame}");
    assert!(!frame.contains("Job ·"), "{frame}");

    let mut sorted = Model::new("s2", "/work");
    let mut running_late = job_row("run-late", "running", 200, None);
    running_late.label = "late".to_owned();
    let mut running_early = job_row("run-early", "running", 100, None);
    running_early.label = "early".to_owned();
    let mut done_old = job_row("done-old", "completed", 0, Some(50));
    done_old.label = "old".to_owned();
    let mut done_new = job_row("done-new", "completed", 0, Some(100));
    done_new.label = "new".to_owned();
    sorted.set_jobs(vec![done_old, running_late, done_new, running_early]);
    let ids: Vec<&str> = sorted.jobs.iter().map(|row| row.id.as_str()).collect();
    assert_eq!(ids, vec!["run-early", "run-late", "done-new", "done-old"]);
}

#[test]
fn jobs_panel_supports_empty_stale_and_kill_alias() {
    let mut model = Model::new("s1", "/work");
    model.job_panel = true;
    let frame = screen(&mut model, 80, 24, ColorMode::None, 0);
    assert!(frame.contains("jobs · 0 total"), "{frame}");
    assert!(frame.contains("No jobs for this session."), "{frame}");
    assert!(frame.contains("esc close"), "{frame}");

    model.set_jobs(vec![job_row("bash-1", "running", 0, None)]);
    model.job_panel_stale = true;
    let frame = screen(&mut model, 80, 24, ColorMode::None, 5_000);
    assert!(frame.contains("(stale)"), "{frame}");
    assert!(frame.contains("running 5s"), "{frame}");
    assert_eq!(
        handle_key(&mut model, key(KeyCode::Char('x')), 0),
        KeyAction::JobKill("bash-1".to_owned())
    );

    let mut settled = Model::new("s2", "/work");
    settled.set_jobs(vec![job_row("bash-2", "completed", 0, Some(1_000))]);
    settled.job_panel = true;
    assert_eq!(
        handle_key(&mut settled, key(KeyCode::Char('k')), 0),
        KeyAction::None,
        "settled rows do not issue a kill"
    );
    assert!(settled.blocks.iter().any(
        |block| matches!(block, fr_tui::model::Block::Notice(notice)
            if notice.text == "Job bash-2 already finished (completed)."
                && notice.level == Level::Info)
    ));
}

#[test]
fn job_output_overlay_follows_pauses_and_reports_live_end() {
    let mut model = Model::new("s1", "/work");
    let mut row = job_row("bash-1", "running", 0, None);
    row.label = "build".to_owned();
    row.progress = Some("42%".to_owned());
    row.output_total = 1_200;
    model.set_jobs(vec![row]);
    model.job_panel = true;
    let frame = screen(&mut model, 120, 30, ColorMode::None, 12_000);
    assert!(frame.contains("jobs · 1 active · 1 total"), "{frame}");
    assert!(
        frame.contains("● bash       build · running 12s · 42% · out 1.2k · bash-1"),
        "{frame}"
    );

    let mut preview = JobOutputPreview::begin_follow("bash-1", model.jobs.first());
    preview.output_total = 1_200;
    preview.append_output("compiling\n");
    preview.append_output("tests passed\n");
    model.job_output = Some(preview);
    let frame = screen(&mut model, 100, 24, ColorMode::None, 12_000);
    assert!(frame.contains("Job · build · running 12s"), "{frame}");
    assert!(
        frame.contains("running 12s · out 1.2k · follow live"),
        "{frame}"
    );
    assert!(
        frame.contains("following live · ctrl+f find · esc close"),
        "{frame}"
    );
    assert!(frame.contains("tests passed"), "{frame}");

    assert_eq!(handle_key(&mut model, key(KeyCode::Up), 0), KeyAction::None);
    let frame = screen(&mut model, 100, 24, ColorMode::None, 12_000);
    assert!(
        frame.contains("scrolled up (End to follow) · ctrl+f find · esc close"),
        "{frame}"
    );
    assert_eq!(
        handle_key(&mut model, key(KeyCode::End), 0),
        KeyAction::None
    );
    let frame = screen(&mut model, 100, 24, ColorMode::None, 12_000);
    assert!(frame.contains("following live"), "{frame}");

    if let Some(preview) = model.job_output.as_mut() {
        preview.status = "completed".to_owned();
        preview.follow_closed = true;
    }
    let frame = screen(&mut model, 100, 24, ColorMode::None, 12_000);
    assert!(frame.contains("Job · build · completed"), "{frame}");
    assert!(
        frame.contains("live ended · completed · esc close"),
        "{frame}"
    );
}

#[test]
fn job_output_keeps_the_newest_5000_lines_and_marks_drops() {
    let mut preview = JobOutputPreview::begin_follow("bash-1", None);
    for index in 0..5_010 {
        preview.append_output(&format!("line {index}\n"));
    }
    assert_eq!(preview.lines.len(), 5_000);
    assert!(preview.dropped);
    assert_eq!(preview.lines.first().map(String::as_str), Some("line 10"));
    assert_eq!(preview.lines.last().map(String::as_str), Some("line 5009"));
}

#[test]
fn job_completion_notice_renders_as_task_card_not_context() {
    let mut model = Model::new("s1", "/work");
    model.apply_event(&unknown(
        1,
        0,
        "job/registered",
        json!({
            "jobId": "bash-3f9a",
            "owner": "s1",
            "kind": "bash",
            "label": "cargo test --all",
            "startedAt": 0,
        }),
    ));
    model.apply_event(&unknown(
        2,
        12_000,
        "job/settled",
        json!({
            "jobId": "bash-3f9a",
            "owner": "s1",
            "kind": "bash",
            "label": "cargo test --all",
            "startedAt": 0,
            "finishedAt": 12_000,
            "status": "completed",
            "detail": "exit code: 0",
            "cause": "producer",
            "producerReported": true,
        }),
    ));
    let message = notice_message(
        "m-1",
        "bash cargo test --all [status: completed, exit code: 0]",
        "background job bash-3f9a (bash: cargo test --all) finished [status: completed, exit code: 0]. Read its output with job_output.",
    );
    model.apply_event(&event(3, 12_000, SessionEventData::UserMessage(message)));
    let frame = screen(&mut model, 120, 24, ColorMode::None, 12_000);
    assert!(!frame.contains("Context · tool-jobs"), "{frame}");
    assert!(
        frame.contains("✓ Task completed · bash \"cargo test --all\" · 12s · exit 0"),
        "{frame}"
    );
    assert!(
        frame.contains("ctrl+o expand · /jobs show bash-3f9a"),
        "{frame}"
    );

    model.toggle_tool_cards();
    let frame = screen(&mut model, 120, 24, ColorMode::None, 12_000);
    assert!(frame.contains("background job bash-3f9a"), "{frame}");

    let failed = notice_message(
        "m-2",
        "bash deploy [status: failed, exited 1]",
        "background job (bash: deploy) finished [status: failed, exited 1].",
    );
    model.apply_event(&event(4, 13_000, SessionEventData::UserMessage(failed)));
    let frame = screen(&mut model, 120, 30, ColorMode::None, 13_000);
    assert!(frame.contains("✕ Task failed · bash \"deploy\""), "{frame}");
    let Some(fr_tui::model::Block::TaskNotification(notice)) = model.blocks.last() else {
        panic!("the failed notice is the last block");
    };
    assert_eq!(notice.id, None, "missing id omits the /jobs hint");
}

#[test]
fn working_directory_change_updates_header_and_resync_keeps_last_cwd() {
    let mut model = Model::new("s1", "/work/project-a");
    model.title = Some("Fix auth".to_owned());
    let change = unknown(
        1,
        1,
        "working-directory/change",
        json!({"cwd": "/work/project-b"}),
    );
    model.apply_event(&change);
    assert_eq!(model.cwd, "/work/project-b");
    let frame = screen(&mut model, 80, 24, ColorMode::None, 0);
    let header = frame.lines().next().expect("header");
    assert!(header.contains("project-b"), "{header}");
    assert!(!header.contains("project-a"), "{header}");

    model.resync(std::slice::from_ref(&change)).expect("resync");
    assert_eq!(model.cwd, "/work/project-b");
}

#[test]
fn goal_strip_shows_rounds_blocker_activation_and_hides_on_complete() {
    let mut model = Model::new("s1", "/work");
    model.apply_event(&unknown(
        1,
        1,
        "goal/change",
        json!({
            "kind": "goal/change",
            "version": 1,
            "operation": "create",
            "goal": {
                "id": "g1",
                "revision": 1,
                "objective": "Ship TUI panel parity work",
                "phase": "active",
                "maxGoalRounds": 5,
            },
            "roundsStarted": 2,
            "createdAt": 1,
            "updatedAt": 1,
        }),
    ));
    let frame = screen(&mut model, 120, 24, ColorMode::None, 0);
    assert!(
        frame.contains("◆ Goal · active · round 2/5 · Ship TUI panel parity work"),
        "{frame}"
    );
    assert!(frame.contains("goal active"), "{frame}");

    model.apply_goal_activation_bus(&json!({
        "sessionId": "s1",
        "goal": {"id": "g1", "revision": 1, "activation": "disarmed"}
    }));
    let frame = screen(&mut model, 120, 24, ColorMode::None, 0);
    assert!(
        frame.contains("◆ Goal · active · round 2/5 · disarmed · Ship TUI panel parity work"),
        "{frame}"
    );

    model.apply_event(&unknown(
        2,
        2,
        "goal/change",
        json!({
            "kind": "goal/change",
            "version": 1,
            "operation": "block",
            "goal": {
                "id": "g1",
                "revision": 2,
                "objective": "Ship TUI panel parity work",
                "phase": "blocked",
                "maxGoalRounds": 5,
                "blockedReason": {
                    "code": "model-reported",
                    "message": "stuck waiting on approval",
                },
            },
            "roundsStarted": 2,
            "createdAt": 1,
            "updatedAt": 2,
        }),
    ));
    let frame = screen(&mut model, 120, 24, ColorMode::None, 0);
    assert!(
        frame.contains(
            "◆ Goal · blocked · stuck waiting on approval (model-reported) · Ship TUI panel parity work"
        ),
        "{frame}"
    );
    assert!(frame.contains("goal blocked"), "{frame}");

    model.apply_event(&unknown(
        3,
        3,
        "goal/change",
        json!({
            "kind": "goal/change",
            "version": 1,
            "operation": "complete",
            "goal": {
                "id": "g1",
                "revision": 3,
                "objective": "Ship TUI panel parity work",
                "phase": "complete",
                "maxGoalRounds": 5,
            },
            "roundsStarted": 2,
            "createdAt": 1,
            "updatedAt": 3,
        }),
    ));
    let frame = screen(&mut model, 120, 24, ColorMode::None, 0);
    assert!(!frame.contains("◆ Goal"), "{frame}");
    assert!(!frame.contains("goal complete"), "{frame}");
    assert_eq!(model.goal_phase.as_deref(), Some("complete"));
}

#[test]
fn plan_overlay_uses_the_frozen_title_and_footer() {
    let mut model = Model::new("s1", "/work");
    model.plan_preview = Some(PlanPreview {
        title: "Ship it".to_owned(),
        markdown: "# Ship it\n\n- one\n- two\n".to_owned(),
        scroll: 0,
    });
    let frame = screen(&mut model, 80, 24, ColorMode::None, 0);
    assert!(frame.contains("Plan · Ship it"), "{frame}");
    assert!(
        frame.contains("ctrl+f find · ctrl+x copy · esc close"),
        "{frame}"
    );
}

#[test]
#[expect(
    clippy::too_many_lines,
    reason = "one scenario covers the full workflow event lifecycle and overlay navigation"
)]
fn workflow_events_fill_list_detail_and_final_status() {
    let mut model = Model::new("s1", "/work");
    let info = json!({
        "id": "wf-1",
        "meta": {
            "name": "audit",
            "description": "audit flow",
            "phases": [
                {"title": "Scan"},
                {"title": "Review"},
            ],
        },
    });
    model.apply_workflow_event("workflow/start", &info, 1_000);
    model.apply_workflow_event(
        "workflow/phase",
        &json!({"info": info, "title": "Review"}),
        2_000,
    );
    model.apply_workflow_event(
        "workflow/agent-start",
        &json!({"info": info, "agent": {"seq": 1, "label": "research", "childId": "c1"}}),
        3_000,
    );
    model.apply_workflow_event(
        "workflow/agent-end",
        &json!({"info": info, "agent": {"seq": 1, "label": "research", "childId": "c1", "outcome": "completed"}}),
        4_000,
    );
    model.workflow_overlay = Some(WorkflowOverlay {
        selected: 0,
        detail: None,
    });
    let frame = screen(&mut model, 120, 30, ColorMode::None, 6_000);
    assert!(frame.contains("Workflows · 1 running · 1 total"), "{frame}");
    assert!(frame.contains("● audit"), "{frame}");
    assert!(frame.contains("running"), "{frame}");
    assert!(frame.contains("phase 2/2: Review"), "{frame}");
    assert!(frame.contains("1/1 agents"), "{frame}");
    assert!(
        frame.contains("↑/↓ select · enter details · esc close"),
        "{frame}"
    );

    assert_eq!(
        handle_key(&mut model, key(KeyCode::Enter), 0),
        KeyAction::None
    );
    assert!(
        model
            .workflow_overlay
            .as_ref()
            .is_some_and(|o| o.detail.is_some())
    );
    let frame = screen(&mut model, 120, 30, ColorMode::None, 6_000);
    assert!(frame.contains("Workflow · audit · running"), "{frame}");
    assert!(frame.contains("── log ──"), "{frame}");
    assert!(frame.contains("agent #1 research started"), "{frame}");
    assert!(frame.contains("esc close"), "{frame}");

    assert_eq!(
        handle_key(&mut model, key(KeyCode::Esc), 0),
        KeyAction::None
    );
    assert!(model.workflow_overlay.is_some());
    assert!(
        model
            .workflow_overlay
            .as_ref()
            .is_some_and(|o| o.detail.is_none())
    );

    model.apply_workflow_event(
        "workflow/end",
        &json!({
            "info": info,
            "result": {"stopReason": "error", "error": "model error", "agentsStarted": 1},
        }),
        8_000,
    );
    let frame = screen(&mut model, 120, 30, ColorMode::None, 10_000);
    assert!(frame.contains("Workflows · 0 running · 1 total"), "{frame}");
    assert!(frame.contains("✕ audit"), "{frame}");
    assert!(frame.contains("failed"), "{frame}");
    assert!(frame.contains("model error"), "{frame}");

    assert_eq!(
        handle_key(&mut model, key(KeyCode::Esc), 0),
        KeyAction::None
    );
    assert!(model.workflow_overlay.is_none());

    let mut empty = Model::new("s2", "/work");
    empty.workflow_overlay = Some(WorkflowOverlay {
        selected: 0,
        detail: Some(WorkflowDetailView {
            run_id: "ghost".to_owned(),
            scroll: 0,
        }),
    });
    empty.workflow_overlay = Some(WorkflowOverlay {
        selected: 0,
        detail: None,
    });
    let frame = screen(&mut empty, 80, 24, ColorMode::None, 0);
    assert!(frame.contains("Workflows · 0 running · 0 total"), "{frame}");
    assert!(
        frame.contains("No workflow runs in this session."),
        "{frame}"
    );
}

#[test]
fn schedule_terminal_changes_and_sandbox_footer_segments() {
    let mut model = Model::new("s1", "/work");
    model.sandbox_mode = Some("workspace-write".to_owned());
    model.approval_policy = Some("ask".to_owned());
    model.schedule_count = 2;
    model.schedule_next_ms = Some(180_000);
    model.terminal_count = 2;
    model.changes_total = Some(3);
    let frame = screen(&mut model, 140, 24, ColorMode::None, 0);
    assert!(frame.contains("perm workspace write"), "{frame}");
    assert!(
        !frame.contains("sandbox workspace write"),
        "a matching sandbox is folded into the permission segment: {frame}"
    );
    assert!(frame.contains("approval ask"), "{frame}");
    assert!(frame.contains("schedule 2 · next 3m"), "{frame}");
    assert!(frame.contains("terminals 2"), "{frame}");
    assert!(frame.contains("changes 3"), "{frame}");
    let perm_at = frame.find("perm workspace write").expect("perm");
    let approval_at = frame.find("approval ask").expect("approval");
    assert!(perm_at < approval_at);

    model.sandbox_mode = Some("read-only".to_owned());
    let frame = screen(&mut model, 140, 24, ColorMode::None, 0);
    assert!(frame.contains("perm custom"), "{frame}");
    assert!(frame.contains("sandbox read only"), "{frame}");
    let perm_at = frame.find("perm custom").expect("perm");
    let sandbox_at = frame.find("sandbox read only").expect("sandbox");
    let approval_at = frame.find("approval ask").expect("approval");
    assert!(perm_at < sandbox_at && sandbox_at < approval_at);

    model.schedule_next_ms = Some(600_000);
    let frame = screen(&mut model, 140, 24, ColorMode::None, 0);
    assert!(frame.contains("schedule 2"), "{frame}");
    assert!(
        !frame.contains("next 10m"),
        "next appears only within 5m: {frame}"
    );

    model.schedule_count = 0;
    model.schedule_next_ms = None;
    model.terminal_count = 0;
    model.changes_total = None;
    model.sandbox_mode = None;
    model.approval_policy = None;
    let frame = screen(&mut model, 140, 24, ColorMode::None, 0);
    for hidden in [
        "schedule ",
        "terminals ",
        "changes ",
        "sandbox ",
        "approval ",
    ] {
        assert!(!frame.contains(hidden), "{hidden} must hide: {frame}");
    }
}

#[test]
fn sandbox_and_approval_events_fold_live_and_resync_last_wins() {
    let mut model = Model::new("s1", "/work");
    let events = [
        unknown(1, 1, "permission/preset", json!({"preset": "standard"})),
        unknown(2, 2, "sandbox/mode", json!({"mode": "workspace-write"})),
        unknown(3, 3, "approval/policy", json!({"policy": "ask"})),
    ];
    for item in &events {
        model.apply_event(item);
    }
    assert_eq!(model.sandbox_mode.as_deref(), Some("workspace-write"));
    assert_eq!(model.approval_policy.as_deref(), Some("ask"));
    let frame = screen(&mut model, 100, 24, ColorMode::None, 0);
    assert!(frame.contains("perm standard"), "{frame}");
    assert!(frame.contains("sandbox workspace write"), "{frame}");
    assert!(frame.contains("approval ask"), "{frame}");

    let replay = [
        unknown(1, 1, "sandbox/mode", json!({"mode": "read-only"})),
        unknown(2, 2, "approval/policy", json!({"policy": "never"})),
        unknown(3, 3, "sandbox/mode", json!({"mode": "danger-full-access"})),
        unknown(4, 4, "approval/policy", json!({"policy": "ask"})),
    ];
    model.resync(&replay).expect("resync");
    assert_eq!(model.sandbox_mode.as_deref(), Some("danger-full-access"));
    assert_eq!(model.approval_policy.as_deref(), Some("ask"));
    let frame = screen(&mut model, 100, 24, ColorMode::None, 0);
    assert!(frame.contains("perm standard"), "{frame}");
    assert!(frame.contains("sandbox full access"), "{frame}");
}

#[test]
fn page_matrix_keeps_the_new_panels_safe_and_readable() {
    for width in [120, 80, 60, 40, 24] {
        for height in [30, 24, 12, 8, 6] {
            for mode in [ColorMode::TrueColor, ColorMode::None] {
                let mut model = Model::new("s1", "/work/project");
                model.title = Some("panel parity".to_owned());
                model.apply_event(&todo_event(&[
                    ("Inspect", "completed"),
                    ("Implement jobs", "in_progress"),
                    ("Add tests", "pending"),
                ]));
                if width >= 80 {
                    handle_key(&mut model, ctrl('t'), 0);
                }
                model.set_jobs(vec![
                    job_row("bash-1", "running", 0, None),
                    job_row("bash-2", "completed", 0, Some(1_000)),
                ]);
                if width == 120 {
                    model.job_panel = true;
                }
                model.apply_event(&unknown(
                    10,
                    1,
                    "goal/change",
                    json!({
                        "kind": "goal/change",
                        "version": 1,
                        "operation": "create",
                        "goal": {
                            "id": "g1",
                            "revision": 1,
                            "objective": "Ship panel parity",
                            "phase": "active",
                            "maxGoalRounds": 5,
                        },
                        "roundsStarted": 1,
                        "createdAt": 1,
                        "updatedAt": 1,
                    }),
                ));
                model.sandbox_mode = Some("workspace-write".to_owned());
                model.approval_policy = Some("ask".to_owned());
                model.schedule_count = 1;
                model.schedule_next_ms = Some(72_000);
                model.terminal_count = 1;
                model.changes_total = Some(2);
                let frame = screen(&mut model, width, height, mode, 12_000);
                assert_ne!(frame, "");
                if height < 8 {
                    assert!(!frame.contains("◆ Goal"), "tight hides strips: {frame}");
                    assert!(
                        !frame.contains("ctrl+t expand"),
                        "tight hides strips: {frame}"
                    );
                }
                if width >= 80 && height >= 24 {
                    assert!(frame.contains("◆ Goal · active"), "{frame}");
                    assert!(frame.contains("jobs 1"), "{frame}");
                    assert!(frame.contains("schedule 1 · next 1m"), "{frame}");
                    assert!(frame.contains("terminals 1"), "{frame}");
                    assert!(frame.contains("changes 2"), "{frame}");
                }
            }
        }
    }

    let mut overlay = Model::new("s1", "/work");
    overlay.job_output = Some(JobOutputPreview::begin_follow("bash-1", None));
    for width in [120, 80, 60, 40, 24] {
        for height in [30, 24, 12, 8, 6] {
            let _ = screen(&mut overlay, width, height, ColorMode::None, 0);
        }
    }
}

#[test]
fn narrow_todo_strip_keeps_counts_and_toggle_hint() {
    for width in [40u16, 30, 24, 20, 14] {
        let mut model = Model::new("s1", "/work");
        model.apply_event(&todo_event(&[
            ("Inspect TUI model", "completed"),
            ("Design job dock", "in_progress"),
            ("Add tests", "pending"),
        ]));
        handle_key(&mut model, ctrl('t'), 0);
        let frame = screen(&mut model, width, 24, ColorMode::None, 0);
        if width >= 14 {
            assert!(frame.contains("1/3"), "width {width}: {frame}");
        }
        if width >= 24 {
            assert!(
                frame.contains("ctrl+t") || frame.contains("^T"),
                "width {width}: {frame}"
            );
        }
    }
}

#[test]
fn jobs_strip_shows_two_live_tokens_and_hidden_overflow() {
    let mut model = Model::new("s1", "/work");
    let mut bash = job_row("bash-1", "running", 0, None);
    bash.label = "cargo test".to_owned();
    let mut workflow = job_row("wf-1", "running", 1_000, None);
    workflow.kind = "workflow".to_owned();
    workflow.label = "audit".to_owned();
    let mut pty = job_row("pty-1", "running", 2_000, None);
    pty.kind = "pty-send".to_owned();
    pty.label = "dev server".to_owned();
    model.set_jobs(vec![bash, workflow, pty]);
    let frame = screen(&mut model, 140, 24, ColorMode::None, 12_000);
    assert!(
        frame
            .contains("● 3 running · bash cargo test 12s · workflow audit 11s · +1 · /jobs manage"),
        "{frame}"
    );
    assert!(frame.contains("jobs 3"), "{frame}");
}

#[test]
fn terminal_attach_title_has_shell_name_short_id_and_detach_hint() {
    let view = fr_tui::terminal_view::TerminalView::from_open(
        "term-a1b2",
        &json!({"stream":{"streamId":"s-1","open":{
            "sequence":1,"screen":"hello","writable":true,
            "info":{"cols":40,"rows":5,"title":"dev server","shell":{"name":"bash"}}
        }}}),
    )
    .expect("open");
    let mut model = Model::new("s1", "/work");
    model.terminal = Some(view);
    let frame = screen(&mut model, 80, 24, ColorMode::None, 0);
    assert!(
        frame.contains("Terminal · bash · dev server · term-a1b2"),
        "{frame}"
    );
    assert!(frame.contains("esc detach"), "{frame}");
    let narrow = screen(&mut model, 40, 12, ColorMode::None, 0);
    assert!(narrow.contains("Terminal · bash"), "{narrow}");
}

#[test]
fn background_subagent_job_row_is_covered_by_the_jobs_panel() {
    let mut model = Model::new("s1", "/work");
    let mut row = job_row("subagent-1", "running", 0, None);
    row.kind = "subagent".to_owned();
    row.label = "research".to_owned();
    row.progress = Some("running".to_owned());
    model.set_jobs(vec![row]);
    model.job_panel = true;
    let frame = screen(&mut model, 100, 24, ColorMode::None, 6_000);
    assert!(frame.contains("subagent"), "{frame}");
    assert!(frame.contains("research"), "{frame}");
    assert!(frame.contains("running 6s"), "{frame}");
    assert!(frame.contains("jobs 1"), "{frame}");
}

#[test]
fn tight_terminal_hides_new_strips_but_keeps_footer_fallback() {
    let mut model = Model::new("s1", "/work");
    model.apply_event(&todo_event(&[("Design", "in_progress")]));
    model.set_jobs(vec![job_row("bash-1", "running", 0, None)]);
    model.apply_event(&unknown(
        2,
        1,
        "goal/change",
        json!({
            "kind": "goal/change",
            "version": 1,
            "operation": "create",
            "goal": {
                "id": "g1",
                "revision": 1,
                "objective": "Ship panel parity",
                "phase": "active",
                "maxGoalRounds": 5,
            },
            "roundsStarted": 1,
            "createdAt": 1,
            "updatedAt": 1,
        }),
    ));
    let frame = screen(&mut model, 140, 6, ColorMode::None, 12_000);
    assert!(!frame.contains("◆ Goal"), "{frame}");
    assert!(!frame.contains("ctrl+t expand"), "{frame}");
    assert!(!frame.contains("/jobs manage"), "{frame}");
    assert!(frame.contains("goal active"), "{frame}");
    assert!(frame.contains("jobs 1"), "{frame}");
}

#[test]
fn todo_collapsed_choice_survives_resync_replay() {
    let mut model = Model::new("s1", "/work");
    let first = todo_event(&[("Inspect", "completed"), ("Design", "in_progress")]);
    model.apply_event(&first);
    assert!(model.task_panel);
    handle_key(&mut model, ctrl('t'), 0);
    assert!(!model.task_panel);
    model.resync(std::slice::from_ref(&first)).expect("resync");
    assert!(
        !model.task_panel,
        "the explicit process-local collapse wins over replay auto-expand"
    );
}

#[test]
fn resync_replays_settled_jobs_and_new_changes_marker_clears_footer_total() {
    let mut model = Model::new("s1", "/work");
    let events = [
        unknown(
            1,
            0,
            "job/registered",
            json!({
                "jobId": "bash-9",
                "owner": "s1",
                "kind": "bash",
                "label": "lint",
                "startedAt": 0,
            }),
        ),
        unknown(
            2,
            4_000,
            "job/settled",
            json!({
                "jobId": "bash-9",
                "owner": "s1",
                "kind": "bash",
                "label": "lint",
                "startedAt": 0,
                "finishedAt": 4_000,
                "status": "completed",
                "detail": "exit code: 0",
                "cause": "producer",
                "producerReported": true,
            }),
        ),
    ];
    model.resync(&events).expect("resync");
    assert_eq!(model.jobs.len(), 1);
    assert_eq!(model.jobs[0].status, "completed");
    assert_eq!(model.jobs[0].label, "lint");
    assert_eq!(model.jobs[0].finished_at, Some(4_000));

    model.apply_event(&unknown(5, 5, "workspace/changes", json!({"turn": 1})));
    assert_eq!(model.changes.expect("marker").seq, 5);
    model.changes_total = Some(3);
    model.apply_event(&unknown(6, 6, "workspace/changes", json!({"turn": 2})));
    assert_eq!(model.changes.expect("marker").seq, 6);
    assert_eq!(
        model.changes_total, None,
        "a new turn clears the stale summary total until the worker replies"
    );
}

#[test]
fn follow_output_preserves_blank_lines_and_caps_line_bytes() {
    let mut preview = JobOutputPreview::begin_follow("bash-1", None);
    preview.append_output("one\n\ntwo\n");
    assert_eq!(
        preview.lines,
        vec!["one".to_owned(), String::new(), "two".to_owned()]
    );
    let long = "x".repeat(100_000);
    preview.append_output(&format!("{long}\n"));
    let last = preview.lines.last().expect("last line");
    assert!(last.len() <= 64 * 1024, "long line capped: {}", last.len());
    assert!(preview.dropped);
}

#[test]
fn foreign_durable_job_events_are_ignored() {
    let mut model = Model::new("s1", "/work");
    model.apply_event(&unknown(
        1,
        0,
        "job/registered",
        json!({
            "jobId": "bash-parent",
            "owner": "parent-session",
            "kind": "bash",
            "label": "parent work",
            "startedAt": 0,
        }),
    ));
    model.apply_event(&unknown(
        2,
        4_000,
        "job/settled",
        json!({
            "jobId": "bash-parent",
            "owner": "parent-session",
            "kind": "bash",
            "label": "parent work",
            "startedAt": 0,
            "finishedAt": 4_000,
            "status": "completed",
            "detail": "exit code: 0",
            "cause": "producer",
            "producerReported": true,
        }),
    ));
    assert!(
        model.jobs.is_empty(),
        "copied-history job records do not transfer ownership: {:?}",
        model.jobs
    );
}

#[test]
fn upsert_job_keeps_the_selected_job_by_id() {
    let mut model = Model::new("s1", "/work");
    let first = job_row("bash-1", "running", 0, None);
    let second = job_row("bash-2", "running", 100, None);
    model.set_jobs(vec![second, first.clone()]);
    assert_eq!(model.jobs[0].id, "bash-1");
    model.job_selected = 0;
    let mut settled = first;
    settled.status = "completed".to_owned();
    settled.finished_at = Some(200);
    model.upsert_job(settled);
    assert_eq!(model.jobs[model.job_selected].id, "bash-1");
    assert_eq!(model.jobs[model.job_selected].status, "completed");
}

#[test]
fn workflow_non_selected_rows_keep_a_single_run_name() {
    let mut model = Model::new("s1", "/work");
    let info = |name: &str| {
        json!({
            "id": format!("wf-{name}"),
            "meta": {"name": name, "description": "flow"},
        })
    };
    model.apply_workflow_event("workflow/start", &info("audit"), 1_000);
    model.apply_workflow_event("workflow/start", &info("lint"), 2_000);
    model.workflow_overlay = Some(WorkflowOverlay {
        selected: 0,
        detail: None,
    });
    let frame = screen(&mut model, 120, 24, ColorMode::None, 3_000);
    assert!(frame.contains("lint · running"), "{frame}");
    assert_eq!(frame.matches("lint").count(), 1, "{frame}");
}

#[test]
fn workflow_overlay_blocks_paste_and_yields_to_approval() {
    let mut model = Model::new("s1", "/work");
    model.workflow_overlay = Some(WorkflowOverlay {
        selected: 0,
        detail: None,
    });
    assert_eq!(
        fr_tui::keys::handle_paste(&mut model, "secret text", 0),
        KeyAction::None
    );
    assert!(
        model.input.is_empty(),
        "paste must not reach the hidden editor"
    );
    model.approval = Some(fr_tui::model::ApprovalDialog {
        tool: "bash".to_owned(),
        kind: "command".to_owned(),
        command: "rm -rf /tmp/x".to_owned(),
        selected: 0,
        queued: 1,
        agent: "s1".to_owned(),
    });
    let frame = screen(&mut model, 80, 24, ColorMode::None, 0);
    assert!(frame.contains("Yes, proceed"), "{frame}");
    assert!(!frame.contains("Workflows ·"), "{frame}");
}

#[test]
fn truncated_notice_summary_still_shows_failed_status() {
    let mut model = Model::new("s1", "/work");
    let label = "deploy-target-".repeat(8);
    let summary = format!("bash {label}\u{2026}");
    let text = format!(
        "background job bash-9 (bash: {label}) finished [status: failed, exit 1]. Read its output with job_output."
    );
    let message = notice_message("m-1", &summary, &text);
    model.apply_event(&event(1, 0, SessionEventData::UserMessage(message)));
    let Some(fr_tui::model::Block::TaskNotification(notice)) = model.blocks.last() else {
        panic!("the notice is the last block");
    };
    assert_eq!(notice.status, "failed");
    assert_eq!(notice.detail.as_deref(), Some("exit 1"));
    let frame = screen(&mut model, 120, 24, ColorMode::None, 0);
    assert!(frame.contains("✕ Task failed"), "{frame}");
}

#[test]
fn todo_panel_auto_closes_when_every_task_is_complete() {
    let mut model = Model::new("s1", "/work");
    model.apply_event(&todo_event(&[("One", "in_progress"), ("Two", "pending")]));
    assert!(model.task_panel, "the active list auto-expands");
    model.apply_event(&todo_event(&[("One", "completed"), ("Two", "completed")]));
    assert!(!model.task_panel, "an all-completed list auto-closes");
    let frame = screen(&mut model, 80, 24, ColorMode::None, 0);
    assert!(
        frame.contains("✓ all tasks done  ·  2/2 tasks  ·  ctrl+t expand"),
        "{frame}"
    );
    assert!(
        !frame.contains("tasks ·"),
        "the boxed card is gone: {frame}"
    );
    model.apply_event(&todo_event(&[("Three", "pending")]));
    assert!(model.task_panel, "a later active list auto-expands again");
}
