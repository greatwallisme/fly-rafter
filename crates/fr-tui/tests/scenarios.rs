//! PRD 18.2 `TestBackend` scenarios: the projection fold, band-stack
//! layout, key table, approval/question modals, holdback, color modes,
//! completion, and terminal lifecycle — every assertion reads the rendered
//! buffer or the model the renderer folded.

use std::sync::{Arc, Mutex};

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use fr_tui::complete::CompletionItem;
use fr_tui::env::{
    ColorMode, Mode, TermContext, TerminalControl, TerminalGuard, csi_u_response_supported,
    keyboard_probe_applicable,
};
use fr_tui::keys::{ApprovalChoice, KeyAction, handle_key, handle_paste};
use fr_tui::model::{
    ApprovalDialog, Block, CompletionKind, Level, Model, PlanPreview, QuestionDialog,
    QuestionOptionView, QuestionView, QueueMode, StreamBuffer, ToolCard, ToolStatus,
};
use fr_tui::picker::{Picker, PickerKind, PickerRow};
use fr_tui::plugin_shell::file_completion_items_for_tests;
use fr_tui::theme::Palette;
use fr_tui::ui;
use fr_wire::content::RawObject;
use fr_wire::event::{
    AssistantAttemptData, AssistantMessageData, RequestContextData, SessionEvent, SessionEventData,
    ToolCallData, ToolResultData, TurnEndData, TurnEndReason, TurnEndReasonKind, TurnStartData,
    UnknownEventData,
};
use fr_wire::ids::{SessionSeq, ToolCallId};
use fr_wire::message::Message;
use ratatui::Terminal;
use ratatui::backend::TestBackend;
use ratatui::style::Color;
use serde_json::{Value, json};

fn event(seq: u64, data: SessionEventData) -> SessionEvent {
    event_at(seq, i64::try_from(seq).unwrap_or(0), data)
}

fn event_at(seq: u64, time: i64, data: SessionEventData) -> SessionEvent {
    SessionEvent {
        seq: SessionSeq::new(seq).expect("seq"),
        time,
        data,
        ignorable: None,
        surface_op: None,
        source_event_seqs: None,
    }
}

fn unknown(seq: u64, type_name: &str, data: Value) -> SessionEvent {
    let Value::Object(data) = data else {
        panic!("unknown-event data must be an object");
    };
    event(
        seq,
        SessionEventData::Unknown(UnknownEventData {
            type_name: type_name.to_owned(),
            data,
        }),
    )
}

fn user_message(text: &str) -> Message {
    serde_json::from_value(json!({
        "role": "user",
        "id": format!("m-{text}"),
        "content": [{"type": "text", "text": text}],
        "source": {"kind": "user"},
    }))
    .expect("user message")
}

fn assistant_message(text: &str) -> Message {
    serde_json::from_value(json!({
        "role": "assistant",
        "id": format!("a-{text}"),
        "content": [{"type": "text", "text": text}],
        "source": {"kind": "model", "provider": "deepseek-official", "model": "deepseek-flash"},
    }))
    .expect("assistant message")
}

/// An assistant message whose content carries a reasoning block ahead of
/// the prose (empty `text` builds a pure-reasoning message).
fn assistant_message_with_reasoning(reasoning: &str, text: &str) -> Message {
    let mut content = vec![json!({"type": "reasoning", "text": reasoning})];
    if !text.is_empty() {
        content.push(json!({"type": "text", "text": text}));
    }
    serde_json::from_value(json!({
        "role": "assistant",
        "id": "a-reasoned",
        "content": content,
        "source": {"kind": "model", "provider": "deepseek-official", "model": "deepseek-flash"},
    }))
    .expect("assistant message")
}

fn tool_result(call_id: &str, text: &str, error: bool) -> Message {
    serde_json::from_value(json!({
        "role": "tool",
        "id": format!("t-{call_id}"),
        "content": [{"type": "text", "text": text}],
        "source": {"kind": "tool", "callId": call_id},
        "toolCallId": call_id,
        "isError": error,
    }))
    .expect("tool message")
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

#[test]
fn header_shows_the_title_when_present() {
    let mut model = Model::new("session-s1", "/work");
    model.title = Some("my session".to_owned());
    model.git_branch = Some("main".to_owned());
    model.running = true;
    model.plan_active = true;
    model.goal_phase = Some("active".to_owned());
    let out = screen(&mut model, 60, 20, ColorMode::None, 0);
    let first_line = out.lines().next().expect("header line");
    assert!(first_line.contains("fly-rafter"), "{first_line}");
    assert!(first_line.contains("work (main)"), "{first_line}");
    assert!(first_line.contains("my session"), "{first_line}");
    assert!(
        !first_line.contains("session-s1"),
        "the opaque session id stays out of the header: {first_line}"
    );
    for redundant in ["running", "plan", "goal"] {
        assert!(
            !first_line.contains(redundant),
            "header keeps only brand, workspace, and identity ({redundant}): {first_line}"
        );
    }
}

#[test]
fn header_falls_back_to_the_first_prompt_without_a_title() {
    let mut model = Model::new("session-s1", "/work");
    model.apply_event(&event(
        1,
        SessionEventData::UserMessage(user_message("Fix the header display")),
    ));
    let out = screen(&mut model, 80, 20, ColorMode::None, 0);
    let first_line = out.lines().next().expect("header line");
    assert!(first_line.contains("fly-rafter"), "{first_line}");
    assert!(first_line.contains("work"), "{first_line}");
    assert!(
        first_line.contains("Fix the header display"),
        "{first_line}"
    );
    assert!(!first_line.contains("session-s1"), "{first_line}");
}

#[test]
fn header_shows_workspace_without_identity_before_conversation() {
    let mut model = Model::new("session-s1", "/work");
    let out = screen(&mut model, 60, 20, ColorMode::None, 0);
    let first_line = out.lines().next().expect("header line");
    assert!(first_line.contains("fly-rafter"), "{first_line}");
    assert!(first_line.contains("work"), "{first_line}");
    assert_eq!(
        first_line.matches("work").count(),
        1,
        "the workspace appears once without repeating it as a title fallback: {first_line}"
    );
    assert!(!first_line.contains("session-s1"), "{first_line}");
}

#[test]
fn live_session_title_event_updates_the_header() {
    let mut model = Model::new("session-s1", "/work");
    model.apply_event(&event(
        1,
        SessionEventData::UserMessage(user_message("Fix the header display")),
    ));
    model.apply_event(&unknown(2, "session/title", json!({"title": "Header fix"})));
    assert_eq!(model.title.as_deref(), Some("Header fix"));
    let out = screen(&mut model, 80, 20, ColorMode::None, 0);
    let first_line = out.lines().next().expect("header line");
    assert!(first_line.contains("work"), "{first_line}");
    assert!(first_line.contains("Header fix"), "{first_line}");
    assert!(!first_line.contains("session-s1"), "{first_line}");
}

const fn key(code: KeyCode) -> KeyEvent {
    KeyEvent::new(code, KeyModifiers::NONE)
}

const fn ctrl(ch: char) -> KeyEvent {
    KeyEvent::new(KeyCode::Char(ch), KeyModifiers::CONTROL)
}

const fn alt(code: KeyCode) -> KeyEvent {
    KeyEvent::new(code, KeyModifiers::ALT)
}

fn approval(command: &str, selected: usize) -> ApprovalDialog {
    ApprovalDialog {
        tool: "bash".to_owned(),
        kind: "command".to_owned(),
        command: command.to_owned(),
        selected,
        queued: 1,
        agent: "s1".to_owned(),
    }
}

fn option(label: &str) -> QuestionOptionView {
    QuestionOptionView {
        label: label.to_owned(),
        description: None,
    }
}

fn question_dialog(questions: Vec<QuestionView>) -> QuestionDialog {
    QuestionDialog {
        selected: questions
            .iter()
            .map(|question| vec![false; question.options.len()])
            .collect(),
        other: vec![String::new(); questions.len()],
        other_edit: Vec::new(),
        questions,
        page: 0,
        cursor: 0,
        editing_other: false,
        review_selected: 0,
        agent: "s1".to_owned(),
        call_id: None,
    }
}

fn question(id: &str, options: Vec<QuestionOptionView>) -> QuestionView {
    QuestionView {
        id: id.to_owned(),
        header: None,
        question: format!("Pick {id}"),
        detail: None,
        options,
        multi_select: false,
        approve: None,
        plan_review: false,
    }
}

// ---------------------------------------------------------------------------
// Projection and band-stack
// ---------------------------------------------------------------------------

#[test]
fn event_fold_renders_only_from_the_event_sequence() {
    let mut first = Model::new("s1", "/work");
    first.apply_event(&event(
        1,
        SessionEventData::UserMessage(user_message("hello")),
    ));
    first.apply_event(&event(
        2,
        SessionEventData::AssistantMessage(AssistantMessageData {
            turn: 1,
            step: 1,
            message: assistant_message("**answer**"),
            stream: Vec::new(),
            usage: None,
            interrupted: None,
            extra: RawObject::new(),
        }),
    ));
    let blocks = first.blocks.clone();
    let rendered = screen(&mut first, 60, 30, ColorMode::None, 0);
    assert!(rendered.contains("hello"));
    assert!(rendered.contains("answer"));
    assert_eq!(first.blocks, blocks, "draw is read-only over the fold");

    let mut second = Model::new("s1", "/work");
    second.apply_event(&event(
        1,
        SessionEventData::UserMessage(user_message("different")),
    ));
    let other = screen(&mut second, 60, 30, ColorMode::None, 0);
    assert_ne!(rendered, other, "the event sequence decides the frame");
}

#[test]
fn short_terminal_degrades_in_order_without_panicking() {
    for height in 1..8 {
        let mut model = Model::new("s1", "/work");
        model.input = "typed".to_owned();
        model.caret = 5;
        model.help = true;
        model.queue.push(fr_tui::model::QueuedPrompt {
            id: "m1".to_owned(),
            text: "queued".to_owned(),
            full_text: "queued".to_owned(),
            mode: QueueMode::Steer,
            claimed: false,
        });
        let frame = screen(&mut model, 40, height, ColorMode::None, 0);
        if height < 8 {
            assert!(!frame.contains("queued"), "queue yields first at {height}");
        }
        if height < 7 {
            assert!(
                !frame.contains(ui::HELP_ROWS[0]),
                "help yields second at {height}"
            );
        }
        if height < 6 {
            assert!(!frame.contains("idle"), "activity yields third at {height}");
        }
        if height < 5 {
            assert!(!frame.contains("typed"), "input yields last at {height}");
        }
    }
}

#[test]
fn footer_packs_segments_greedily_into_rows() {
    let mut model = Model::new("s1", "/very/long/working/directory/project");
    model.model = Some("deepseek-flash".to_owned());
    model.provider = Some("deepseek-official".to_owned());
    model.usage_in = 1234;
    model.usage_out = 567;
    // The percentage renders only against a declared route window — a
    // fabricated default must never back the segment.
    model.ctx_used = 42_000;
    model.ctx_window = 100_000;
    let frame = screen(&mut model, 28, 30, ColorMode::None, 0);
    // The workspace segment moved to the header and shows only the leaf
    // folder name, not the whole path (the user's 2026-11-29/12-19 requests).
    let header = frame.lines().next().expect("header line");
    assert!(header.contains("project"), "{header}");
    assert!(!frame.contains("/very/long"), "only the leaf renders");
    assert!(frame.contains("ctx 42%"));
    let ctx_row = frame
        .lines()
        .find(|line| line.contains("ctx 42%"))
        .expect("the ctx row");
    assert!(
        !ctx_row.contains("perm workspace write"),
        "the footer wrapped to another row"
    );
}

#[test]
fn the_jobs_panel_and_output_preview_render() {
    let mut model = Model::new("s1", "/work");
    model.jobs = vec![
        fr_tui::model::JobRow {
            id: "bash-1".to_owned(),
            kind: "bash".to_owned(),
            label: "build".to_owned(),
            status: "running".to_owned(),
            progress: Some("50%".to_owned()),
            detail: None,
            started_at: None,
            finished_at: None,
            output_total: 0,
        },
        fr_tui::model::JobRow {
            id: "bash-2".to_owned(),
            kind: "bash".to_owned(),
            label: "test".to_owned(),
            status: "completed".to_owned(),
            progress: None,
            detail: Some("exit 0".to_owned()),
            started_at: None,
            finished_at: None,
            output_total: 0,
        },
    ];
    model.job_selected = 1;
    model.job_panel = true;
    let frame = screen(&mut model, 70, 30, ColorMode::None, 0);
    assert!(frame.contains("jobs · 1 active · 2 total"), "{frame}");
    assert!(frame.contains("›  ✓ bash"), "{frame}");
    assert!(frame.contains("enter output"), "{frame}");
    model.job_output = Some(fr_tui::model::JobOutputPreview::snapshot(
        "bash-2",
        "test",
        vec!["compiled".to_owned(), "tests passed".to_owned()],
    ));
    let frame = screen(&mut model, 70, 24, ColorMode::None, 0);
    assert!(frame.contains("Job · test · completed"), "{frame}");
    assert!(frame.contains("tests passed"), "{frame}");
    let _ = screen(&mut model, 1, 1, ColorMode::None, 0);
}

#[test]
fn the_file_preview_renders_text_and_clips_degenerate_frames() {
    let mut model = Model::new("s1", "/work");
    model.file_preview = Some(fr_tui::model::FilePreview {
        path: "/work/README.md".to_owned(),
        lines: vec!["# Readme".to_owned(), "body line".to_owned()],
        scroll: 0,
    });
    let frame = screen(&mut model, 70, 24, ColorMode::None, 0);
    assert!(frame.contains("File · /work/README.md"), "{frame}");
    assert!(frame.contains("body line"), "{frame}");
    assert!(frame.contains("esc close"), "{frame}");
    let _ = screen(&mut model, 1, 1, ColorMode::None, 0);
}

#[test]
fn plan_overlay_renders_markdown_and_scrolls() {
    let mut model = Model::new("s1", "/work");
    model.plan_preview = Some(PlanPreview {
        title: "A plan".to_owned(),
        markdown: "# A plan\n\nfirst paragraph\nsecond paragraph".to_owned(),
        scroll: 1,
    });
    let frame = screen(&mut model, 60, 24, ColorMode::None, 0);
    assert!(frame.contains("Plan · A plan"), "{frame}");
    assert!(frame.contains("first paragraph"), "{frame}");
    assert!(frame.contains("esc close"), "{frame}");
    // A degenerate frame must not panic with the overlay open.
    let _ = screen(&mut model, 1, 1, ColorMode::None, 0);
}

#[test]
fn footer_shows_plan_and_goal_state() {
    let mut model = Model::new("s1", "/work");
    model.plan_active = true;
    model.goal_phase = Some("active".to_owned());
    let frame = screen(&mut model, 120, 30, ColorMode::None, 0);
    assert!(frame.contains("plan on"), "{frame}");
    assert!(frame.contains("goal active"), "{frame}");
}

#[test]
fn footer_shows_only_the_project_folder_name() {
    let mut model = Model::new("s1", "/home/me/projects/fly-rafter/");
    model.model = Some("deepseek-flash".to_owned());
    model.provider = Some("deepseek-official".to_owned());
    let frame = screen(&mut model, 80, 30, ColorMode::None, 0);
    let header = frame.lines().next().expect("header line");
    assert!(header.contains("fly-rafter"), "{header}");
    assert!(
        !frame.contains("/home/me/projects"),
        "the full path must not render"
    );
    // A bare "/" cwd keeps its own label rather than collapsing to empty.
    let mut root = Model::new("s2", "/");
    root.model = Some("deepseek-flash".to_owned());
    root.provider = Some("deepseek-official".to_owned());
    let frame = screen(&mut root, 80, 30, ColorMode::None, 0);
    let header = frame.lines().next().expect("header line");
    assert!(
        header.contains('/'),
        "the root cwd still has a label: {header}"
    );
}

#[test]
fn footer_hides_context_percent_without_a_declared_window() {
    let mut model = Model::new("s1", "/work");
    model.model = Some("deepseek-flash".to_owned());
    model.provider = Some("deepseek-official".to_owned());
    model.ctx_used = 42_000;
    let frame = screen(&mut model, 28, 30, ColorMode::None, 0);
    assert!(!frame.contains("ctx "), "no declared window, no percentage");
}

#[test]
fn footer_shows_the_default_model_provider_and_context() {
    let mut model = Model::new("s1", "/work");
    model.model = Some("deepseek-flash".to_owned());
    model.provider = Some("deepseek-official".to_owned());
    model.reasoning_effort = Some("high".to_owned());
    model.ctx_used = 42_000;
    model.ctx_window = 100_000;
    let frame = screen(&mut model, 80, 30, ColorMode::None, 0);
    assert!(frame.contains("ctx 42%"), "{frame}");
    assert!(
        frame.contains("deepseek-official·deepseek-flash·high"),
        "{frame}"
    );

    model.model = Some("deepseek-pro".to_owned());
    let frame = screen(&mut model, 80, 30, ColorMode::None, 0);
    assert!(frame.contains("ctx 42%"), "{frame}");
    assert!(
        frame.contains("deepseek-official·deepseek-pro·high"),
        "{frame}"
    );
}

#[test]
fn footer_ctx_renders_from_request_context_and_usage_events() {
    let mut model = Model::new("s1", "/work");
    model.apply_event(&event(
        1,
        SessionEventData::RequestContext(RequestContextData {
            provider: "p".to_owned(),
            model: "m".to_owned(),
            context_window: Some(200_000),
            system_prompt_update: None,
            extra: RawObject::new(),
        }),
    ));
    model.apply_event(&event(
        2,
        SessionEventData::AssistantMessage(AssistantMessageData {
            turn: 1,
            step: 0,
            message: assistant_message("done"),
            stream: Vec::new(),
            usage: Some(fr_wire::call_config::TokenUsage {
                input_tokens: 50_000,
                ..fr_wire::call_config::TokenUsage::default()
            }),
            interrupted: None,
            extra: RawObject::new(),
        }),
    ));
    let frame = screen(&mut model, 80, 30, ColorMode::None, 0);
    assert!(frame.contains("ctx 25%"), "{frame}");
}

#[test]
fn footer_shows_the_settled_token_rate_and_cache_hit() {
    let mut model = Model::new("s1", "/work");
    // A ten-second turn producing 100 output tokens settles at 10 tok/s;
    // 900 cached reads over 100 uncached input settle the hit at 90%.
    model.apply_event(&event_at(
        1,
        0,
        SessionEventData::TurnStart(TurnStartData {
            turn: 1,
            extra: RawObject::new(),
        }),
    ));
    model.apply_event(&event_at(
        2,
        500,
        SessionEventData::AssistantMessage(AssistantMessageData {
            turn: 1,
            step: 0,
            message: assistant_message("done"),
            stream: Vec::new(),
            usage: Some(fr_wire::call_config::TokenUsage {
                input_tokens: 100,
                output_tokens: 100,
                cache_read_tokens: Some(900),
                ..fr_wire::call_config::TokenUsage::default()
            }),
            interrupted: None,
            extra: RawObject::new(),
        }),
    ));
    model.apply_event(&event_at(
        3,
        10_000,
        SessionEventData::TurnEnd(TurnEndData {
            turn: 1,
            reason: TurnEndReason::Known(TurnEndReasonKind::Completed),
            extra: RawObject::new(),
        }),
    ));
    let frame = screen(&mut model, 40, 30, ColorMode::None, 10_000);
    assert!(frame.contains("10 t/s"));
    assert!(frame.contains("hit 90.0%"));
}

#[test]
fn footer_shows_the_live_token_rate_while_running() {
    let mut model = Model::new("s1", "/work");
    model.apply_event(&event_at(
        1,
        0,
        SessionEventData::TurnStart(TurnStartData {
            turn: 1,
            extra: RawObject::new(),
        }),
    ));
    model.apply_event(&event_at(
        2,
        500,
        SessionEventData::AssistantMessage(AssistantMessageData {
            turn: 1,
            step: 0,
            message: assistant_message("streaming"),
            stream: Vec::new(),
            usage: Some(fr_wire::call_config::TokenUsage {
                output_tokens: 100,
                ..fr_wire::call_config::TokenUsage::default()
            }),
            interrupted: None,
            extra: RawObject::new(),
        }),
    ));
    // 100 output tokens over the turn's 2.5 elapsed seconds while it runs.
    let frame = screen(&mut model, 40, 30, ColorMode::None, 2_500);
    assert!(frame.contains("40 t/s"));
}

#[test]
fn manual_scroll_pauses_and_resumes_auto_follow() {
    let mut model = Model::new("s1", "/work");
    for index in 0..40 {
        model.blocks.push(Block::User(format!("row {index}")));
    }
    let _ = screen(&mut model, 40, 20, ColorMode::None, 0);
    assert!(model.max_scroll > 0);
    assert!(model.follow);
    model.scroll_by(-5);
    assert!(!model.follow, "leaving the bottom pauses follow");
    let paused = model.scroll;
    model.blocks.push(Block::User("new row".to_owned()));
    let _ = screen(&mut model, 40, 20, ColorMode::None, 0);
    assert_eq!(
        model.scroll, paused,
        "content arrival does not yank the viewport"
    );
    model.scroll_by(i32::try_from(model.max_scroll).unwrap_or(i32::MAX));
    assert!(model.follow, "scrolling back to the bottom re-arms follow");
    model.blocks.push(Block::User("another row".to_owned()));
    let _ = screen(&mut model, 40, 20, ColorMode::None, 0);
    assert_eq!(model.scroll, model.max_scroll);
}

#[test]
fn docked_cards_do_not_cover_the_timeline() {
    let mut model = Model::new("s1", "/work");
    model
        .blocks
        .push(Block::User("timeline stays visible".to_owned()));
    model.todos.push(fr_tui::model::TodoRow {
        content: "first task".to_owned(),
        status: "in_progress".to_owned(),
    });
    model.task_panel = true;
    let frame = screen(&mut model, 60, 30, ColorMode::None, 0);
    assert!(frame.contains("timeline stays visible"));
    assert!(frame.contains("first task"));
    assert!(frame.contains("tasks"));
    assert!(model.approval.is_none(), "only the modals overlay");
}

#[test]
fn subagent_catalog_folds_into_the_ctrl_r_panel() {
    let mut model = Model::new("s1", "/work");
    model.apply_event(&unknown(
        1,
        "subagent/catalog",
        json!({
            "version": 0,
            "childId": "child-1",
            "childCreatedAt": 5,
            "mode": "one-shot",
            "label": "research",
        }),
    ));
    assert_eq!(model.subagents.len(), 1);
    model.apply_event(&unknown(
        2,
        "subagent/catalog",
        json!({
            "version": 0,
            "childId": "child-1",
            "childCreatedAt": 5,
            "mode": "continuable",
            "label": "research",
        }),
    ));
    assert_eq!(model.subagents.len(), 1, "the row upserts by child id");
    assert_eq!(
        model.subagents[0],
        fr_tui::model::SubagentRow {
            id: "child-1".to_owned(),
            label: Some("research".to_owned()),
            mode: "continuable".to_owned(),
            created_at: 5,
        }
    );
    assert_eq!(handle_key(&mut model, ctrl('r'), 0), KeyAction::None);
    assert!(model.subagent_panel);
    let frame = screen(&mut model, 60, 30, ColorMode::None, 0);
    assert!(frame.contains("subagents"));
    assert!(frame.contains("child-1"));
    assert!(frame.contains("continuable"));
    assert!(frame.contains("enter transcript"), "{frame}");
    assert!(
        frame.contains("› ○ research"),
        "the selected row is marked label-first: {frame}"
    );
}

#[test]
fn subagent_preview_and_message_overlays_render() {
    let mut model = Model::new("s1", "/work");
    model.subagent_preview = Some(fr_tui::model::SubagentPreview {
        heading: "Subagent".to_owned(),
        id: "child-1".to_owned(),
        title: "research".to_owned(),
        lines: vec!["user: go".to_owned(), "assistant: working".to_owned()],
        scroll: 0,
        follow_tail: true,
    });
    let frame = screen(&mut model, 60, 24, ColorMode::None, 0);
    assert!(frame.contains("Subagent · research"), "{frame}");
    assert!(frame.contains("assistant: working"), "{frame}");
    assert!(frame.contains("esc close"), "{frame}");
    let _ = screen(&mut model, 1, 1, ColorMode::None, 0);
    model.subagent_preview = Some(fr_tui::model::SubagentPreview {
        heading: "Session".to_owned(),
        id: "session-2".to_owned(),
        title: "candidate".to_owned(),
        lines: vec!["user: resume me".to_owned()],
        scroll: 0,
        follow_tail: false,
    });
    let frame = screen(&mut model, 60, 24, ColorMode::None, 0);
    assert!(frame.contains("Session · candidate"), "{frame}");
    assert!(frame.contains("user: resume me"), "{frame}");
    model.subagent_preview = None;
    model.subagent_prompt = Some(fr_tui::model::SubagentPrompt {
        target: "child-1".to_owned(),
        text: "hello child".to_owned(),
    });
    let frame = screen(&mut model, 60, 24, ColorMode::None, 0);
    assert!(frame.contains("message → child-1"), "{frame}");
    assert!(frame.contains("hello child"), "{frame}");
    let _ = screen(&mut model, 1, 1, ColorMode::None, 0);
}

#[test]
fn the_fixed_subagent_card_shows_running_delegations() {
    let mut model = Model::new("s1", "/work");
    // The delegation call's own lifetime is not the card's: the tool
    // settles at activation while the child keeps running.
    model.apply_event(&event_at(
        1,
        1_000,
        SessionEventData::ToolCall(ToolCallData {
            turn: 1,
            step: 0,
            call_id: ToolCallId("call-1".to_owned()),
            name: "subagent".to_owned(),
            arguments: r#"{"description":"research","prompt":"survey the crate layout"}"#
                .to_owned(),
            extra: RawObject::new(),
        }),
    ));
    model.apply_event(&event_at(
        2,
        1_100,
        SessionEventData::ToolResult(ToolResultData {
            turn: 1,
            step: 0,
            message: tool_result("call-1", "activation id", false),
            error: None,
            meta: None,
            extra: RawObject::new(),
        }),
    ));
    assert_eq!(model.running_delegations(), Vec::new());
    let frame = screen(&mut model, 80, 30, ColorMode::None, 2_000);
    assert!(!frame.contains(" subagents "));

    // The catalog row names the child; the start edge opens the row and
    // anchors its duration at the child creation time.
    model.apply_event(&unknown(
        3,
        "subagent/catalog",
        json!({
            "version": 0,
            "childId": "child-1",
            "childCreatedAt": 5_000,
            "mode": "continuable",
            "label": "research",
        }),
    ));
    model.apply_subagent_start(&json!({
        "runId": "run-1",
        "provider": "spawn",
        "id": "child-1",
        "local": true,
        "parent": "s1",
    }));
    let rows = model.running_delegations();
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].id, "child-1");
    assert_eq!(rows[0].label, "research");
    assert_eq!(rows[0].task, "survey the crate layout");
    assert_eq!(rows[0].started_ms, 5_000);
    let frame = screen(&mut model, 80, 30, ColorMode::None, 65_000);
    assert!(frame.contains("subagents"));
    assert!(frame.contains("research"));
    assert!(frame.contains("survey the crate layout"));
    assert!(frame.contains("60.0s"));

    // A grandchild edge never mounts on the parent's card.
    model.apply_subagent_start(&json!({
        "id": "grand-1",
        "parent": "child-1",
        "local": true,
    }));
    assert_eq!(model.running_delegations().len(), 1);

    // The end edge retires the row; the band hides.
    model.apply_subagent_end(&json!({
        "id": "child-1",
        "parent": "s1",
        "local": true,
    }));
    assert_eq!(model.running_delegations(), Vec::new());
    let frame = screen(&mut model, 80, 30, ColorMode::None, 66_000);
    assert!(!frame.contains(" subagents "));
}

// ---------------------------------------------------------------------------
// Key table
// ---------------------------------------------------------------------------

#[test]
fn enter_sends_and_question_mark_opens_help() {
    let mut model = Model::new("s1", "/work");
    model.input = "hello".to_owned();
    model.caret = 5;
    assert_eq!(
        handle_key(&mut model, key(KeyCode::Enter), 0),
        KeyAction::Submit("hello".to_owned())
    );
    model.input.clear();
    model.caret = 0;
    assert_eq!(
        handle_key(&mut model, key(KeyCode::Char('?')), 0),
        KeyAction::None
    );
    assert!(model.help);
    let frame = screen(&mut model, 80, 30, ColorMode::None, 0);
    assert!(frame.contains(ui::HELP_ROWS[0]));
    assert_eq!(
        handle_key(&mut model, key(KeyCode::Char('?')), 0),
        KeyAction::None
    );
    assert!(!model.help);
    model.input = "text".to_owned();
    model.caret = 4;
    assert_eq!(
        handle_key(&mut model, key(KeyCode::Char('?')), 0),
        KeyAction::None
    );
    assert_eq!(model.input, "text?", "a non-empty input types the literal");
}

#[test]
fn multiline_keys_and_whole_paste() {
    let mut model = Model::new("s1", "/work");
    handle_key(&mut model, ctrl('j'), 0);
    assert_eq!(model.input, "\n");
    let shift_enter = KeyEvent::new(KeyCode::Enter, KeyModifiers::SHIFT);
    handle_key(&mut model, shift_enter, 0);
    assert_eq!(model.input, "\n\n");
    model.input.clear();
    model.caret = 0;
    model.input = "abc\\".to_owned();
    model.caret = 4;
    assert_eq!(
        handle_key(&mut model, key(KeyCode::Enter), 0),
        KeyAction::None
    );
    assert_eq!(model.input, "abc\n", "the trailing backslash is consumed");
    handle_paste(&mut model, "line one\nline two", 0);
    assert!(model.input.contains("line one\nline two"));
    assert_eq!(model.input.lines().count(), 3);
    assert_eq!(ui::measure_input_rows(&model.input, 40), 3);
    let frame = screen(&mut model, 40, 30, ColorMode::None, 0);
    assert!(frame.contains("line one"));
    assert!(frame.contains("line two"));
}

#[test]
fn readline_editing_moves_the_caret() {
    let mut model = Model::new("s1", "/work");
    model.input = "hello".to_owned();
    model.caret = 5;
    handle_key(&mut model, key(KeyCode::Home), 0);
    assert_eq!(model.caret, 0);
    handle_key(&mut model, key(KeyCode::End), 0);
    assert_eq!(model.caret, 5);
    handle_key(&mut model, key(KeyCode::Left), 0);
    assert_eq!(model.caret, 4);
    handle_key(&mut model, key(KeyCode::Right), 0);
    assert_eq!(model.caret, 5);
    handle_key(&mut model, ctrl('a'), 0);
    assert_eq!(model.caret, 0);
    handle_key(&mut model, ctrl('e'), 0);
    assert_eq!(model.caret, 5);
    handle_key(&mut model, key(KeyCode::Backspace), 0);
    assert_eq!(model.input, "hell");
    model.caret = 0;
    handle_key(&mut model, key(KeyCode::Delete), 0);
    assert_eq!(model.input, "ell");
    model.input = "abc".to_owned();
    model.caret = 3;
    handle_key(&mut model, ctrl('u'), 0);
    assert_eq!(model.input, "");
}

#[test]
fn history_flips_only_on_the_first_and_last_lines() {
    let mut model = Model::new("s1", "/work");
    model.history = vec!["one".to_owned(), "two".to_owned()];
    model.input = "draft".to_owned();
    model.caret = 5;
    handle_key(&mut model, key(KeyCode::Up), 0);
    handle_key(&mut model, key(KeyCode::Up), 0);
    assert_eq!(model.input, "one");
    handle_key(&mut model, key(KeyCode::Down), 0);
    handle_key(&mut model, key(KeyCode::Down), 0);
    assert_eq!(model.input, "draft", "the draft is restored");
    model.input = "a\nb".to_owned();
    model.caret = 3;
    assert_eq!(handle_key(&mut model, key(KeyCode::Up), 0), KeyAction::None);
    assert_eq!(model.input, "a\nb", "not on the first line");
    model.caret = 0;
    assert_eq!(
        handle_key(&mut model, key(KeyCode::Down), 0),
        KeyAction::None
    );
    assert_eq!(model.input, "a\nb", "not on the last line");
}

#[test]
fn pageup_pagedown_and_wheel_scroll_by_viewport_and_one() {
    let mut model = Model::new("s1", "/work");
    for index in 0..60 {
        model.blocks.push(Block::User(format!("row {index}")));
    }
    let _ = screen(&mut model, 40, 20, ColorMode::None, 0);
    let bottom = model.max_scroll;
    let page = usize::from(model.timeline_viewport_height())
        .saturating_sub(4)
        .max(1);
    handle_key(&mut model, key(KeyCode::PageUp), 0);
    assert_eq!(model.scroll, bottom.saturating_sub(page));
    handle_key(&mut model, key(KeyCode::PageDown), 0);
    assert_eq!(model.scroll, bottom);
    model.scroll_by(-1);
    assert_eq!(
        model.scroll,
        bottom.saturating_sub(1),
        "the wheel moves one row"
    );
}

#[test]
fn ctrl_c_interrupts_while_running_and_double_tap_exits_idle() {
    let mut model = Model::new("s1", "/work");
    model.running = true;
    model.input = "draft".to_owned();
    model.caret = 5;
    assert_eq!(handle_key(&mut model, ctrl('c'), 0), KeyAction::Interrupt);
    assert_eq!(model.input, "draft", "the draft survives the interrupt");
    model.running = false;
    assert_eq!(
        handle_key(&mut model, ctrl('c'), 0),
        KeyAction::None,
        "idle Ctrl+C clears the draft before arming exit"
    );
    assert_eq!(model.input, "");
    assert_eq!(handle_key(&mut model, ctrl('c'), 0), KeyAction::ArmExit);
    model.exit_armed = true;
    assert_eq!(handle_key(&mut model, ctrl('c'), 0), KeyAction::Exit(0));
}

#[test]
fn shift_tab_cycles_while_running_and_idle() {
    let mut model = Model::new("s1", "/work");
    model.running = true;
    assert_eq!(
        handle_key(&mut model, key(KeyCode::BackTab), 0),
        KeyAction::CyclePreset
    );
    model.running = false;
    assert_eq!(
        handle_key(&mut model, key(KeyCode::BackTab), 0),
        KeyAction::CyclePreset
    );
}

#[test]
fn ctrl_o_t_r_toggle_the_three_panels() {
    let mut model = Model::new("s1", "/work");
    model.blocks.push(Block::Tool(ToolCard {
        call_id: "c1".to_owned(),
        name: "bash".to_owned(),
        arguments: "{\"command\":\"ls\"}".to_owned(),
        created_ms: 0,
        started_ms: None,
        finished_ms: None,
        error: None,
        result: None,
        expanded: false,
    }));
    assert_eq!(handle_key(&mut model, ctrl('o'), 0), KeyAction::None);
    let Block::Tool(card) = &model.blocks[0] else {
        panic!("the first block must be a tool card");
    };
    assert!(card.expanded);
    model.todos.push(fr_tui::model::TodoRow {
        content: "task".to_owned(),
        status: "pending".to_owned(),
    });
    assert_eq!(handle_key(&mut model, ctrl('t'), 0), KeyAction::None);
    assert!(model.task_panel);
    assert_eq!(handle_key(&mut model, ctrl('r'), 0), KeyAction::None);
    assert!(model.subagent_panel);
}

#[test]
fn dsh_pi_tui_controls_are_not_fr_acceptance() {
    let mut model = Model::new("s1", "/work");
    // The deleted dsh TUI bound Ctrl+L to a repaint and cycled the tool
    // card on Ctrl+O; the fr key table binds neither.
    assert_eq!(handle_key(&mut model, ctrl('l'), 0), KeyAction::None);
    assert_eq!(model.input, "");
    model.blocks.push(Block::Tool(ToolCard {
        call_id: "c1".to_owned(),
        name: "bash".to_owned(),
        arguments: String::new(),
        created_ms: 0,
        started_ms: None,
        finished_ms: None,
        error: None,
        result: None,
        expanded: false,
    }));
    assert_eq!(handle_key(&mut model, ctrl('o'), 0), KeyAction::None);
    let Block::Tool(card) = &model.blocks[0] else {
        panic!("the first block must be a tool card");
    };
    assert!(card.expanded, "Ctrl+O is the PRD latest-card toggle");
}

#[test]
fn kitty_probe_degrades_to_the_legacy_key_encoding() {
    assert!(!keyboard_probe_applicable(false, false));
    assert!(keyboard_probe_applicable(true, true));
    assert!(csi_u_response_supported(b"\x1b[?1;2$u"));
    assert!(!csi_u_response_supported(b""));
    let mut model = Model::new("s1", "/work");
    let ctrl_enter = KeyEvent::new(KeyCode::Enter, KeyModifiers::CONTROL);
    assert_eq!(handle_key(&mut model, ctrl_enter, 0), KeyAction::None);
    assert_eq!(model.input, "\n", "Ctrl+Enter still inserts a newline");
}

#[test]
fn enter_submits_the_input() {
    let mut model = Model::new("s1", "/work");
    model.input = "run it".to_owned();
    model.caret = 6;
    assert_eq!(
        handle_key(&mut model, key(KeyCode::Enter), 0),
        KeyAction::Submit("run it".to_owned())
    );
}

#[test]
fn ctrl_enter_inserts_a_newline_and_alt_enter_queues_follow_up_while_running() {
    let mut model = Model::new("s1", "/work");
    let ctrl_enter = KeyEvent::new(KeyCode::Enter, KeyModifiers::CONTROL);
    assert_eq!(handle_key(&mut model, ctrl_enter, 0), KeyAction::None);
    assert_eq!(model.input, "\n");
    model.input = "next task".to_owned();
    model.caret = model.input.len();
    model.running = true;
    assert_eq!(
        handle_key(&mut model, alt(KeyCode::Enter), 0),
        KeyAction::FollowUp("next task".to_owned()),
        "running Alt+Enter queues a follow-up"
    );
    model.running = false;
    assert_eq!(
        handle_key(&mut model, alt(KeyCode::Enter), 0),
        KeyAction::Submit("next task".to_owned()),
        "idle Alt+Enter equals plain Enter"
    );
}

#[test]
fn ctrl_j_inserts_a_newline() {
    let mut model = Model::new("s1", "/work");
    handle_key(&mut model, ctrl('j'), 0);
    assert_eq!(model.input, "\n");
}

#[test]
fn trailing_backslash_enter_inserts_a_newline() {
    let mut model = Model::new("s1", "/work");
    model.input = "line\\".to_owned();
    model.caret = model.input.len();
    assert_eq!(
        handle_key(&mut model, key(KeyCode::Enter), 0),
        KeyAction::None
    );
    assert_eq!(model.input, "line\n");
}

#[test]
fn backspace_and_delete_remove_characters() {
    let mut model = Model::new("s1", "/work");
    model.input = "abc".to_owned();
    model.caret = 3;
    handle_key(&mut model, key(KeyCode::Backspace), 0);
    assert_eq!(model.input, "ab");
    model.caret = 0;
    handle_key(&mut model, key(KeyCode::Delete), 0);
    assert_eq!(model.input, "b");
}

#[test]
fn left_and_right_move_the_caret() {
    let mut model = Model::new("s1", "/work");
    model.input = "abc".to_owned();
    model.caret = 3;
    handle_key(&mut model, key(KeyCode::Left), 0);
    assert_eq!(model.caret, 2);
    handle_key(&mut model, key(KeyCode::Right), 0);
    assert_eq!(model.caret, 3);
}

#[test]
fn home_and_end_move_within_the_line() {
    let mut model = Model::new("s1", "/work");
    model.input = "ab\ncd".to_owned();
    model.caret = 5;
    handle_key(&mut model, key(KeyCode::Home), 0);
    assert_eq!(model.caret, 3);
    handle_key(&mut model, key(KeyCode::End), 0);
    assert_eq!(model.caret, 5);
}

#[test]
fn ctrl_a_and_e_move_the_caret() {
    let mut model = Model::new("s1", "/work");
    model.input = "abc".to_owned();
    model.caret = 3;
    handle_key(&mut model, ctrl('a'), 0);
    assert_eq!(model.caret, 0);
    handle_key(&mut model, ctrl('e'), 0);
    assert_eq!(model.caret, 3);
}

#[test]
fn ctrl_u_clears_the_line() {
    let mut model = Model::new("s1", "/work");
    model.input = "abc".to_owned();
    model.caret = 3;
    handle_key(&mut model, ctrl('u'), 0);
    assert_eq!(model.input, "");
}

#[test]
fn up_and_down_browse_prompt_history() {
    let mut model = Model::new("s1", "/work");
    model.history = vec!["one".to_owned(), "two".to_owned()];
    model.input = "draft".to_owned();
    model.caret = 5;
    handle_key(&mut model, key(KeyCode::Up), 0);
    assert_eq!(model.input, "two");
    handle_key(&mut model, key(KeyCode::Down), 0);
    assert_eq!(model.input, "draft");
}

#[test]
fn question_mark_toggles_help_on_empty_input() {
    let mut model = Model::new("s1", "/work");
    handle_key(&mut model, key(KeyCode::Char('?')), 0);
    assert!(model.help);
    handle_key(&mut model, key(KeyCode::Char('?')), 0);
    assert!(!model.help);
}

#[test]
fn wheel_scrolls_one_row() {
    let mut model = Model::new("s1", "/work");
    for index in 0..40 {
        model.blocks.push(Block::User(format!("row {index}")));
    }
    let _ = screen(&mut model, 40, 20, ColorMode::None, 0);
    let bottom = model.max_scroll;
    model.scroll_by(-1);
    assert_eq!(model.scroll, bottom.saturating_sub(1));
}

#[test]
fn pageup_pagedown_page_by_viewport() {
    let mut model = Model::new("s1", "/work");
    for index in 0..60 {
        model.blocks.push(Block::User(format!("row {index}")));
    }
    let _ = screen(&mut model, 40, 20, ColorMode::None, 0);
    let bottom = model.max_scroll;
    let viewport = usize::from(model.timeline_viewport_height());
    let page = viewport.saturating_sub(4).max(1);
    assert!(viewport > 5, "the fixture must exercise viewport paging");
    handle_key(&mut model, key(KeyCode::PageUp), 0);
    assert_eq!(model.scroll, bottom.saturating_sub(page));
    assert!(!model.follow);
    handle_key(&mut model, key(KeyCode::PageDown), 0);
    assert_eq!(model.scroll, bottom);
    assert!(model.follow);
}

#[test]
fn shift_tab_signals_the_preset_cycle() {
    let mut model = Model::new("s1", "/work");
    model.running = true;
    assert_eq!(
        handle_key(&mut model, key(KeyCode::BackTab), 0),
        KeyAction::CyclePreset
    );
    model.running = false;
    assert_eq!(
        handle_key(&mut model, key(KeyCode::BackTab), 0),
        KeyAction::CyclePreset
    );
}

#[test]
fn ctrl_c_interrupts_or_arms_exit() {
    let mut model = Model::new("s1", "/work");
    model.running = true;
    assert_eq!(handle_key(&mut model, ctrl('c'), 0), KeyAction::Interrupt);
    model.running = false;
    assert_eq!(handle_key(&mut model, ctrl('c'), 0), KeyAction::ArmExit);
    model.exit_armed = true;
    assert_eq!(handle_key(&mut model, ctrl('c'), 0), KeyAction::Exit(0));
}

#[test]
fn esc_interrupts_a_running_turn() {
    let mut model = Model::new("s1", "/work");
    model.running = true;
    assert_eq!(
        handle_key(&mut model, key(KeyCode::Esc), 0),
        KeyAction::Interrupt
    );
}

#[test]
fn ctrl_o_toggles_the_latest_tool() {
    let mut model = Model::new("s1", "/work");
    model.blocks.push(Block::Tool(ToolCard {
        call_id: "c1".to_owned(),
        name: "bash".to_owned(),
        arguments: String::new(),
        created_ms: 0,
        started_ms: None,
        finished_ms: None,
        error: None,
        result: None,
        expanded: false,
    }));
    handle_key(&mut model, ctrl('o'), 0);
    let Block::Tool(card) = &model.blocks[0] else {
        panic!("the first block must be a tool card");
    };
    assert!(card.expanded);
}

#[test]
fn ctrl_t_toggles_the_task_panel() {
    let mut model = Model::new("s1", "/work");
    handle_key(&mut model, ctrl('t'), 0);
    assert!(!model.task_panel, "an empty list has no visible toggle");
    model.todos.push(fr_tui::model::TodoRow {
        content: "task".to_owned(),
        status: "pending".to_owned(),
    });
    handle_key(&mut model, ctrl('t'), 0);
    assert!(model.task_panel);
    handle_key(&mut model, ctrl('t'), 0);
    assert!(!model.task_panel);
}

#[test]
fn ctrl_r_toggles_the_subagent_panel() {
    let mut model = Model::new("s1", "/work");
    handle_key(&mut model, ctrl('r'), 0);
    assert!(model.subagent_panel);
}

// ---------------------------------------------------------------------------
// Approval and question dialogs
// ---------------------------------------------------------------------------

#[test]
fn approval_y_a_n_are_single_key_decisions() {
    let mut model = Model::new("s1", "/work");
    model.approval = Some(approval("cargo test", 0));
    assert_eq!(
        handle_key(&mut model, key(KeyCode::Char('y')), 0),
        KeyAction::AnswerApproval(ApprovalChoice::AllowedOnce)
    );
    assert!(model.approval.is_none());
    model.approval = Some(approval("cargo test", 0));
    assert_eq!(
        handle_key(&mut model, key(KeyCode::Char('a')), 0),
        KeyAction::AnswerApproval(ApprovalChoice::AllowedSession)
    );
    assert_eq!(model.allow_session, vec!["cargo test".to_owned()]);
    model.approval = Some(approval("cargo test", 0));
    assert_eq!(
        handle_key(&mut model, key(KeyCode::Char('n')), 0),
        KeyAction::AnswerApproval(ApprovalChoice::Rejected)
    );
    model.approval = Some(approval("cargo test", 0));
    handle_key(&mut model, key(KeyCode::Down), 0);
    assert_eq!(
        handle_key(&mut model, key(KeyCode::Enter), 0),
        KeyAction::AnswerApproval(ApprovalChoice::AllowedSession)
    );
}

#[test]
fn esc_and_ctrl_c_always_close_the_approval_modal() {
    let mut model = Model::new("s1", "/work");
    model.approval = Some(approval("cargo test", 0));
    assert_eq!(
        handle_key(&mut model, key(KeyCode::Esc), 0),
        KeyAction::AnswerApproval(ApprovalChoice::Rejected)
    );
    assert!(model.approval.is_none());
    model.approval = Some(approval("cargo test", 0));
    // Ctrl+C withdraws the ask (the card footer's "ctrl+c cancel request"):
    // the answerer settles `cancelled`, which the tool pipeline turns into a
    // cancellation rather than a denial — the audit pair must not claim a
    // refusal the user never made.
    assert_eq!(
        handle_key(&mut model, ctrl('c'), 0),
        KeyAction::AnswerApproval(ApprovalChoice::Cancelled)
    );
    assert!(model.approval.is_none());
    assert!(!model.running, "Ctrl+C cancels the ask, not the turn");
}

#[test]
fn approval_card_renders_meta_and_the_three_options() {
    let mut model = Model::new("s1", "/work");
    model.approval = Some(approval("cargo test", 0));
    let frame = screen(&mut model, 80, 30, ColorMode::None, 0);
    assert!(frame.contains("tool: bash"));
    assert!(frame.contains("kind: command"));
    assert!(frame.contains("> Yes, proceed (y)"));
    assert!(frame.contains("Yes, and don't ask again this session (a)"));
    assert!(frame.contains("No, don't run it (n)"));
    assert!(frame.contains("esc deny"));
}

#[test]
fn the_activity_row_renders_the_idle_marker() {
    // Regression pin: a new chrome band must not clobber the activity
    // row (the 2026-11-13 delegation band left a stale literal section
    // index that overwrote `· idle`, hanging every tmux smoke wait).
    let mut model = Model::new("s1", "/work");
    let frame = screen(&mut model, 80, 30, ColorMode::None, 0);
    assert!(frame.contains("· idle"), "the idle marker renders");
    model.apply_event(&event_at(
        1,
        0,
        SessionEventData::TurnStart(TurnStartData {
            turn: 1,
            extra: RawObject::new(),
        }),
    ));
    let frame = screen(&mut model, 80, 30, ColorMode::None, 0);
    assert!(
        frame.contains("running"),
        "the running marker renders in the composer border"
    );
    // An open compaction transaction shows the compacting marker instead of
    // the idle/running word, so a manual `/compact`'s long summarize is
    // visible above the editor.
    model.apply_event(&unknown(
        2,
        "compaction/start",
        json!({"compactionId": "c1", "turn": null}),
    ));
    let frame = screen(&mut model, 80, 30, ColorMode::None, 0);
    assert!(frame.contains("compacting · 0s"), "{frame}");
    assert!(!frame.contains("● running"), "compacting outranks running");
    model.apply_event(&unknown(
        3,
        "compaction/end",
        json!({"compactionId": "c1", "turn": null}),
    ));
    assert!(!model.compacting, "the end event clears the flag");
}

#[test]
fn cards_render_sharp_corners_not_rounded() {
    // The 2026-11-13 visual ruling: every card's four corners are plain
    // (┌ ┐ └ ┘), never rounded (╭ ╮ ╰ ╯).
    let mut model = Model::new("s1", "/work");
    model.approval = Some(approval("cargo test", 0));
    model.todos = vec![fr_tui::model::TodoRow {
        content: "task".to_owned(),
        status: "pending".to_owned(),
    }];
    model.task_panel = true;
    let frame = screen(&mut model, 80, 30, ColorMode::None, 0);
    for rounded in ['╭', '╮', '╰', '╯'] {
        assert!(!frame.contains(rounded), "rounded corner {rounded} renders");
    }
    for sharp in ['┌', '┐', '└', '┘'] {
        assert!(frame.contains(sharp), "sharp corner {sharp} renders");
    }
}

#[test]
fn long_approval_command_keeps_the_tail_visible() {
    let mut model = Model::new("s1", "/work");
    let command = (1..=30)
        .map(|line| format!("command-line-{line:02}"))
        .collect::<Vec<_>>()
        .join("\n");
    model.approval = Some(approval(&command, 0));
    let frame = screen(&mut model, 80, 20, ColorMode::None, 0);
    assert!(frame.contains("command-line-30"), "the tail is visible");
    assert!(!frame.contains("command-line-01"), "the head is elided");
    assert!(frame.contains("more lines"), "the elision is labelled");
}

#[test]
fn question_digits_select_and_single_questions_submit() {
    let mut model = Model::new("s1", "/work");
    model.question = Some(question_dialog(vec![question(
        "q1",
        vec![option("Red"), option("Blue")],
    )]));
    let action = handle_key(&mut model, key(KeyCode::Char('1')), 0);
    let KeyAction::AnswerQuestion(batch) = action else {
        panic!("a single-select key must submit the answer");
    };
    assert_eq!(batch.pointer("/answers/0/selected/0"), Some(&json!("Red")));
    assert!(model.question.is_none());
    let frame = {
        let mut view = Model::new("s1", "/work");
        view.question = Some(question_dialog(vec![question(
            "q1",
            vec![option("Red"), option("Blue")],
        )]));
        screen(&mut view, 80, 30, ColorMode::None, 0)
    };
    assert!(frame.contains("AskUserQuestion"));
    assert!(frame.contains("1. Red"));
    assert!(frame.contains("2. Blue"));
    assert!(frame.contains("Other"));
    assert!(frame.contains("1-9 select"));
}

#[test]
fn question_pages_space_and_review() {
    let mut first = question("q1", vec![option("A")]);
    first.multi_select = true;
    let second = question("q2", vec![option("C")]);
    let mut model = Model::new("s1", "/work");
    model.question = Some(question_dialog(vec![first, second]));

    handle_key(&mut model, key(KeyCode::Char(' ')), 0);
    let dialog = model.question.as_ref().expect("open");
    assert!(dialog.selected[0][0], "space toggles the multi-select row");
    handle_key(&mut model, key(KeyCode::Tab), 0);
    assert_eq!(model.question.as_ref().expect("open").page, 1);
    handle_key(&mut model, key(KeyCode::BackTab), 0);
    assert_eq!(model.question.as_ref().expect("open").page, 0);
    handle_key(&mut model, key(KeyCode::Right), 0);
    handle_key(&mut model, key(KeyCode::Char('1')), 0);
    let dialog = model.question.as_ref().expect("open");
    assert!(dialog.on_review(), "two questions end on the review page");
    let action = handle_key(&mut model, key(KeyCode::Enter), 0);
    let KeyAction::AnswerQuestion(batch) = action else {
        panic!("the review enter key must submit the answers");
    };
    assert_eq!(batch.pointer("/answers/0/selected/0"), Some(&json!("A")));
    assert_eq!(batch.pointer("/answers/1/selected/0"), Some(&json!("C")));
}

#[test]
fn question_other_row_takes_free_text() {
    let mut model = Model::new("s1", "/work");
    model.question = Some(question_dialog(vec![question("q1", vec![option("A")])]));
    handle_key(&mut model, key(KeyCode::Char('2')), 0);
    assert!(model.question.as_ref().expect("open").editing_other);
    for ch in "custom".chars() {
        handle_key(&mut model, key(KeyCode::Char(ch)), 0);
    }
    let action = handle_key(&mut model, key(KeyCode::Enter), 0);
    let KeyAction::AnswerQuestion(batch) = action else {
        panic!("the other row must submit the custom answer");
    };
    assert_eq!(batch.pointer("/answers/0/custom"), Some(&json!("custom")));
}

#[test]
fn question_escape_rejects() {
    let mut model = Model::new("s1", "/work");
    model.question = Some(question_dialog(vec![question("q1", vec![option("A")])]));
    assert_eq!(
        handle_key(&mut model, key(KeyCode::Esc), 0),
        KeyAction::CancelQuestion
    );
    assert!(model.question.is_none());
}

#[test]
fn plan_review_approve_and_reject() {
    let build = || {
        let mut review = question(
            "plan-review",
            vec![option("Approve"), option("Keep planning")],
        );
        review.plan_review = true;
        review.approve = Some("Approve".to_owned());
        question_dialog(vec![review])
    };

    let mut model = Model::new("s1", "/work");
    model.question = Some(build());
    let action = handle_key(&mut model, key(KeyCode::Char('1')), 0);
    let KeyAction::AnswerQuestion(batch) = action else {
        panic!("the approve digit must submit the answer");
    };
    assert_eq!(
        batch.pointer("/answers/0/selected/0"),
        Some(&json!("Approve"))
    );

    let mut model = Model::new("s1", "/work");
    model.question = Some(build());
    assert_eq!(
        handle_key(&mut model, key(KeyCode::Char('2')), 0),
        KeyAction::CancelQuestion,
        "request changes cancels the review"
    );

    let mut model = Model::new("s1", "/work");
    model.question = Some(build());
    assert_eq!(
        handle_key(&mut model, key(KeyCode::Esc), 0),
        KeyAction::CancelQuestion
    );

    let mut model = Model::new("s1", "/work");
    model.question = Some(build());
    handle_key(&mut model, key(KeyCode::Char('3')), 0);
    for ch in "change".chars() {
        handle_key(&mut model, key(KeyCode::Char(ch)), 0);
    }
    assert_eq!(
        handle_key(&mut model, key(KeyCode::Enter), 0),
        KeyAction::CancelQuestion,
        "a custom plan-review answer is also a rejection"
    );
}

// ---------------------------------------------------------------------------
// Rendering: holdback, color, cards, queues
// ---------------------------------------------------------------------------

#[test]
fn unclosed_table_is_held_back_until_closed() {
    let mut model = Model::new("s1", "/work");
    model.stream = Some(StreamBuffer {
        attempt_id: "a1".to_owned(),
        text: "before the table\n| head | value |\n| --- | --- |\n| half | hidden".to_owned(),
        reasoning: String::new(),
    });
    let held = screen(&mut model, 60, 30, ColorMode::None, 0);
    assert!(held.contains("before the table"));
    assert!(!held.contains("hidden"), "the half table stays off screen");
    // A header row streamed before its `|---|` separator never enters
    // pulldown-cmark's table mode; the raw `|`-prefixed line must still be
    // withheld so it never flashes mid-stream.
    model.stream = Some(StreamBuffer {
        attempt_id: "a1".to_owned(),
        text: "before the table\n| head | value".to_owned(),
        reasoning: String::new(),
    });
    let header_only = screen(&mut model, 60, 30, ColorMode::None, 0);
    assert!(header_only.contains("before the table"));
    assert!(
        !header_only.contains("| head | value"),
        "the header-only half table stays off screen"
    );
    model.stream = Some(StreamBuffer {
        attempt_id: "a1".to_owned(),
        text: "before the table\n| head | value |\n| --- | --- |\n| a | b |\n".to_owned(),
        reasoning: String::new(),
    });
    let closed = screen(&mut model, 60, 30, ColorMode::None, 0);
    assert!(closed.contains("head"));
    assert!(closed.contains('a'));
}

#[test]
fn no_color_mode_renders_without_any_foreground() {
    let mut model = Model::new("s1", "/work");
    model.blocks.push(Block::User("prompt".to_owned()));
    model.blocks.push(Block::Notice(fr_tui::model::Notice {
        text: "notice".to_owned(),
        level: Level::Warn,
    }));
    let backend = TestBackend::new(60, 20);
    let mut terminal = Terminal::new(backend).expect("terminal");
    terminal
        .draw(|frame| ui::draw(frame, &mut model, &Palette::default(), ColorMode::None, 0))
        .expect("draw");
    let buffer = terminal.backend().buffer();
    for y in 0..buffer.area.height {
        for x in 0..buffer.area.width {
            assert_eq!(
                buffer[(x, y)].fg,
                Color::Reset,
                "cell ({x},{y}) carries no color"
            );
        }
    }
}

#[test]
fn tool_card_renders_queued_running_and_settled_states() {
    let mut model = Model::new("s1", "/work");
    model.apply_event(&event(
        1,
        SessionEventData::ToolCall(ToolCallData {
            turn: 1,
            step: 1,
            call_id: ToolCallId("c1".to_owned()),
            name: "bash".to_owned(),
            arguments: "{\"command\":\"ls\"}".to_owned(),
            extra: RawObject::new(),
        }),
    ));
    let queued = screen(&mut model, 60, 30, ColorMode::None, 0);
    assert!(queued.contains('◌'));
    model.running = true;
    model.tick(2_000);
    let running_a = screen(&mut model, 60, 30, ColorMode::None, 2_000);
    let running_b = screen(&mut model, 60, 30, ColorMode::None, 2_500);
    assert_ne!(running_a, running_b, "the running glyph blinks");
    assert!(running_a.contains('●') || running_a.contains('◉'));
    model.running = false;
    model.apply_event(&event_at(
        2,
        3_000,
        SessionEventData::ToolResult(ToolResultData {
            turn: 1,
            step: 1,
            message: tool_result("c1", "ok", false),
            error: None,
            meta: None,
            extra: RawObject::new(),
        }),
    ));
    let settled = screen(&mut model, 60, 30, ColorMode::None, 3_000);
    assert!(settled.contains('✓'));
    assert!(settled.contains("1.0s"), "the elapsed time is shown");
    let Block::Tool(card) = &model.blocks[0] else {
        panic!("the first block must be a tool card");
    };
    assert_eq!(model.tool_status(card, 3_000), ToolStatus::Ok(1_000));
}

#[test]
fn queue_preview_shows_the_count_and_latest_text() {
    let mut model = Model::new("s1", "/work");
    model.enqueue("m1", "first");
    model.queue.push(fr_tui::model::QueuedPrompt {
        id: "m2".to_owned(),
        text: "second".to_owned(),
        full_text: "second\nfolded".to_owned(),
        mode: QueueMode::FollowUp,
        claimed: false,
    });
    let frame = screen(&mut model, 60, 30, ColorMode::None, 0);
    assert!(frame.contains("Steering: first"), "{frame}");
    assert!(frame.contains("Follow-up: second | folded"), "{frame}");
}

#[test]
fn command_rows_render_run_and_done_from_the_log() {
    let mut model = Model::new("s1", "/work");
    model.apply_event(&unknown(
        1,
        "command/run",
        json!({"commandId": "c1", "name": "compact"}),
    ));
    model.apply_event(&unknown(
        2,
        "command/done",
        json!({"commandId": "c1", "kind": "success", "text": "Compacted 4 history items (~240000 tokens)."}),
    ));
    // A manual compaction summary with the same source command must not add a
    // second marker: the text already renders inside the command row.
    model.apply_event(&unknown(
        3,
        "compaction/summary",
        json!({
            "compactionId": "k1",
            "sourceCommandId": "c1",
            "shadowedSeqs": [1, 2, 3, 4],
            "shadowedTokenCount": 240_000,
        }),
    ));
    let frame = screen(&mut model, 80, 30, ColorMode::None, 0);
    assert!(frame.contains("/compact"));
    assert_eq!(
        frame.matches("Compacted 4 history items").count(),
        1,
        "the manual compaction text renders exactly once"
    );
}

#[test]
fn automatic_compaction_renders_its_own_marker() {
    let mut model = Model::new("s1", "/work");
    // An automatic compaction carries no source command; it gets the
    // standalone marker (the dsh compaction node, distinct from any command).
    model.apply_event(&unknown(
        1,
        "compaction/summary",
        json!({"compactionId": "k1", "shadowedSeqs": [1, 2], "shadowedTokenCount": 12}),
    ));
    let frame = screen(&mut model, 80, 30, ColorMode::None, 0);
    assert_eq!(frame.matches("Compacted 2 history items").count(), 1);
}

// ---------------------------------------------------------------------------
// Completion
// ---------------------------------------------------------------------------

#[test]
fn completion_debounce_ranks_command_and_file_candidates() {
    let mut model = Model::new("s1", "/work");
    model.input = "/co".to_owned();
    model.caret = 3;
    model.refresh_completion(1_000);
    assert_eq!(
        model.poll_completion(1_050),
        None,
        "the debounce has not elapsed"
    );
    let query = model.poll_completion(1_120).expect("due after 120ms");
    assert_eq!(query.kind, fr_tui::model::CompletionKind::Command);
    assert_eq!(query.query, "co");
    model.set_completion(vec![
        CompletionItem {
            label: "/compact".to_owned(),
            description: "Compact older conversation history".to_owned(),
        },
        CompletionItem {
            label: "/copy".to_owned(),
            description: "Copy".to_owned(),
        },
    ]);
    let frame = screen(&mut model, 60, 30, ColorMode::None, 0);
    assert!(frame.contains("/compact"));
    assert!(frame.contains("/copy"));
    assert_eq!(
        handle_key(&mut model, key(KeyCode::Down), 0),
        KeyAction::None
    );
    assert_eq!(
        handle_key(&mut model, key(KeyCode::Tab), 0),
        KeyAction::None
    );
    assert_eq!(model.input, "/copy ");

    model.input = "see @src/comp".to_owned();
    model.caret = model.input.len();
    model.refresh_completion(2_000);
    let query = model.poll_completion(2_120).expect("file query due");
    assert_eq!(query.kind, fr_tui::model::CompletionKind::File);
    model.set_completion(vec![CompletionItem {
        label: "src/compact.rs".to_owned(),
        description: String::new(),
    }]);
    assert!(model.apply_completion().is_some());
    assert_eq!(model.input, "see @src/compact.rs ");
}

/// The `/` menu must stay navigable past its first page.
///
/// A real session's catalog is the built-in commands plus N skills, which is
/// wider than the eight-row menu. Rendering only the first page made every
/// skill unreachable with no indication they existed — the operator saw
/// exactly the command list and nothing else. This pins both halves: the
/// selection past row eight scrolls into view, and the selected label is what
/// Tab applies.
#[test]
fn the_slash_menu_scrolls_past_its_first_page() {
    let mut model = Model::new("s1", "/work");
    model.input = "/".to_owned();
    model.caret = 1;
    // Eight commands (the built-in block) followed by three skills, i.e. the
    // real shape of a composed catalog.
    let mut items: Vec<CompletionItem> = [
        "clear",
        "compact",
        "details",
        "exit",
        "export",
        "feedback",
        "goal",
        "permission",
    ]
    .into_iter()
    .map(|name| CompletionItem {
        label: format!("/{name}"),
        description: format!("the {name} command"),
    })
    .collect();
    items.extend(
        [
            "rust-concurrency",
            "rust-design-patterns",
            "rust-guidelines",
        ]
        .into_iter()
        .map(|name| CompletionItem {
            label: format!("/{name}"),
            description: format!("the {name} skill"),
        }),
    );
    // Drive the real query path so Tab has a replacement range to apply.
    model.refresh_completion(1_000);
    let _query = model
        .poll_completion(1_120)
        .expect("the slash query is due");
    model.set_completion(items);

    // First page (the default five visible rows): the first commands, and
    // none of the skills.
    let frame = screen(&mut model, 100, 30, ColorMode::None, 0);
    assert!(frame.contains("/export"), "{frame}");
    assert!(
        !frame.contains("/rust-guidelines"),
        "the first page has no skill row: {frame}"
    );
    assert!(
        !frame.contains("/permission"),
        "rows past the visible window wait for scrolling: {frame}"
    );

    // Walk the selection to the last item; the window must follow it.
    for _ in 0..10 {
        assert_eq!(
            handle_key(&mut model, key(KeyCode::Down), 0),
            KeyAction::None
        );
    }
    let frame = screen(&mut model, 100, 30, ColorMode::None, 0);
    assert!(
        frame.contains("> /rust-guidelines"),
        "the last candidate scrolls into view: {frame}"
    );
    assert!(
        !frame.contains("/clear"),
        "the first page scrolled away: {frame}"
    );

    // Tab applies the scrolled-to row, not the first page's top row.
    assert_eq!(
        handle_key(&mut model, key(KeyCode::Tab), 0),
        KeyAction::None
    );
    assert_eq!(model.input, "/rust-guidelines ");
}

// ---------------------------------------------------------------------------
// Terminal lifecycle
// ---------------------------------------------------------------------------

#[derive(Debug, Default, Clone)]
struct RecordingControl {
    calls: Arc<Mutex<Vec<&'static str>>>,
}

impl TerminalControl for RecordingControl {
    fn enable_raw_mode(&mut self) -> std::io::Result<()> {
        self.calls.lock().expect("calls").push("raw-on");
        Ok(())
    }
    fn disable_raw_mode(&mut self) -> std::io::Result<()> {
        self.calls.lock().expect("calls").push("raw-off");
        Ok(())
    }
    fn enter_alternate_screen(&mut self) -> std::io::Result<()> {
        self.calls.lock().expect("calls").push("alt-on");
        Ok(())
    }
    fn leave_alternate_screen(&mut self) -> std::io::Result<()> {
        self.calls.lock().expect("calls").push("alt-off");
        Ok(())
    }
    fn enable_bracketed_paste(&mut self) -> std::io::Result<()> {
        self.calls.lock().expect("calls").push("paste-on");
        Ok(())
    }
    fn disable_bracketed_paste(&mut self) -> std::io::Result<()> {
        self.calls.lock().expect("calls").push("paste-off");
        Ok(())
    }
    fn enable_keyboard_enhancement(&mut self) -> std::io::Result<()> {
        self.calls.lock().expect("calls").push("kitty-on");
        Ok(())
    }
    fn disable_keyboard_enhancement(&mut self) -> std::io::Result<()> {
        self.calls.lock().expect("calls").push("kitty-off");
        Ok(())
    }
    fn enable_mouse_capture(&mut self) -> std::io::Result<()> {
        self.calls.lock().expect("calls").push("mouse-on");
        Ok(())
    }
    fn disable_mouse_capture(&mut self) -> std::io::Result<()> {
        self.calls.lock().expect("calls").push("mouse-off");
        Ok(())
    }
}

#[test]
fn terminal_guard_restores_every_mode_in_reverse_order() {
    let control = RecordingControl::default();
    let probe = control.clone();
    let mut guard = TerminalGuard::enter(control, true, true, true, true).expect("enter");
    assert!(guard.raw_mode_active());
    assert!(guard.alternate_screen_active());
    assert!(guard.bracketed_paste_active());
    assert!(guard.keyboard_enhancement_active());
    guard.restore().expect("restore");
    guard.restore().expect("restore is idempotent");
    assert_eq!(
        probe.calls.lock().expect("calls").clone(),
        vec![
            "raw-on",
            "alt-on",
            "paste-on",
            "kitty-on",
            "mouse-on",
            "kitty-off",
            "paste-off",
            "mouse-off",
            "alt-off",
            "raw-off",
        ]
    );
}

#[test]
fn terminal_guard_drop_restores_after_a_panic_path() {
    let control = RecordingControl::default();
    let probe = control.clone();
    let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        let _guard = TerminalGuard::enter(control, true, false, false, false).expect("enter");
        std::panic::panic_any("simulated renderer failure");
    }));
    assert!(result.is_err());
    let calls = probe.calls.lock().expect("calls").clone();
    assert_eq!(calls, vec!["raw-on", "alt-on", "alt-off", "raw-off"]);
}

#[test]
fn ci_and_non_tty_environments_degrade() {
    let headless = TermContext::new(
        false,
        false,
        Some("xterm".to_owned()),
        None,
        false,
        false,
        false,
    );
    assert_eq!(headless.mode(), Mode::Headless);
    assert!(!headless.is_interactive());
    let dumb = TermContext::new(
        true,
        true,
        Some("dumb".to_owned()),
        None,
        false,
        false,
        false,
    );
    assert_eq!(dumb.mode(), Mode::Plain);
    assert_eq!(dumb.color_mode(), ColorMode::None);
    let no_color = TermContext::new(
        true,
        true,
        Some("xterm-256color".to_owned()),
        None,
        true,
        false,
        false,
    );
    assert_eq!(no_color.mode(), Mode::Tui);
    assert_eq!(no_color.color_mode(), ColorMode::None);
    let truecolor = TermContext::new(
        true,
        true,
        Some("xterm".to_owned()),
        Some("truecolor".to_owned()),
        false,
        false,
        false,
    );
    assert_eq!(truecolor.color_mode(), ColorMode::TrueColor);
}

#[test]
fn ported_modules_keep_their_provenance_headers() {
    for source in [
        include_str!("../src/complete.rs"),
        include_str!("../src/render/markdown.rs"),
        include_str!("../src/render/diff.rs"),
        include_str!("../src/env/mod.rs"),
        include_str!("../src/env/lifecycle.rs"),
        include_str!("../src/env/keyboard.rs"),
        include_str!("../src/env/signal.rs"),
    ] {
        let first = source.lines().next().unwrap_or("");
        assert!(
            first.contains("Ported from shadow-tui"),
            "missing provenance header: {first}"
        );
    }
    let manifest = include_str!("../Cargo.toml");
    assert!(
        !manifest.contains("shadow"),
        "the crate must not depend on shadow-tui"
    );
    let workspace = include_str!("../../../Cargo.toml");
    assert!(
        !workspace.contains("shadow"),
        "the workspace must not depend on shadow-tui"
    );
}

// -------------------------------------------------------------------------
// Reasoning display (PRD 18.2, PRD 19.2 item 52)
// -------------------------------------------------------------------------

#[test]
fn settled_reasoning_renders_as_a_reasoning_block() {
    let mut model = Model::new("s1", "/work");
    model.apply_event(&event(
        1,
        SessionEventData::AssistantMessage(AssistantMessageData {
            turn: 1,
            step: 1,
            message: assistant_message_with_reasoning("thinking hard", "the answer"),
            stream: Vec::new(),
            usage: None,
            interrupted: None,
            extra: RawObject::new(),
        }),
    ));
    let rendered = screen(&mut model, 60, 30, ColorMode::None, 0);
    assert!(rendered.contains("Reasoning"));
    assert!(rendered.contains("thinking hard"));
    assert!(rendered.contains("the answer"));
    let header = rendered.find("Reasoning").expect("header");
    let prose = rendered.find("the answer").expect("prose");
    assert!(
        header < prose,
        "the reasoning header sits ahead of the prose"
    );

    // A pure-reasoning message still produces its block.
    let mut pure = Model::new("s1", "/work");
    pure.apply_event(&event(
        1,
        SessionEventData::AssistantMessage(AssistantMessageData {
            turn: 1,
            step: 1,
            message: assistant_message_with_reasoning("only thoughts", ""),
            stream: Vec::new(),
            usage: None,
            interrupted: None,
            extra: RawObject::new(),
        }),
    ));
    let rendered = screen(&mut pure, 60, 30, ColorMode::None, 0);
    assert!(rendered.contains("Reasoning"));
    assert!(rendered.contains("only thoughts"));
    let has_reasoning = pure
        .blocks
        .iter()
        .any(|block| matches!(block, Block::Reasoning(_)));
    let has_prose = pure
        .blocks
        .iter()
        .any(|block| matches!(block, Block::Assistant(_)));
    assert!(has_reasoning && !has_prose);
}

#[test]
fn discarded_attempts_never_render() {
    let mut model = Model::new("s1", "/work");
    model.apply_event(&event(
        1,
        SessionEventData::AssistantAttempt(AssistantAttemptData {
            turn: 1,
            step: 1,
            stream: Vec::new(),
            extra: RawObject::new(),
        }),
    ));
    assert!(
        model.blocks.is_empty(),
        "a discarded attempt folds into nothing"
    );
    let rendered = screen(&mut model, 60, 30, ColorMode::None, 0);
    assert!(!rendered.contains("Reasoning"));
}

#[test]
fn show_reasoning_false_hides_settled_and_streamed_reasoning() {
    let mut model = Model::new("s1", "/work");
    model.apply_event(&event(
        1,
        SessionEventData::AssistantMessage(AssistantMessageData {
            turn: 1,
            step: 1,
            message: assistant_message_with_reasoning("thinking hard", "the answer"),
            stream: Vec::new(),
            usage: None,
            interrupted: None,
            extra: RawObject::new(),
        }),
    ));
    // The gate off hides the settled block without touching the fold.
    model.show_reasoning = false;
    let hidden = screen(&mut model, 60, 30, ColorMode::None, 0);
    assert!(!hidden.contains("Reasoning"));
    assert!(!hidden.contains("thinking hard"));
    assert!(hidden.contains("the answer"), "prose stays visible");
    model.show_reasoning = true;
    let shown = screen(&mut model, 60, 30, ColorMode::None, 0);
    assert!(shown.contains("Reasoning"));
    assert!(shown.contains("thinking hard"));
    // The live stream obeys the same gate.
    model.stream = Some(StreamBuffer {
        attempt_id: "a1".to_owned(),
        text: String::new(),
        reasoning: "live thought".to_owned(),
    });
    let streamed_on = screen(&mut model, 60, 30, ColorMode::None, 0);
    assert!(streamed_on.contains("live thought"));
    model.show_reasoning = false;
    let streamed_off = screen(&mut model, 60, 30, ColorMode::None, 0);
    assert!(!streamed_off.contains("live thought"));
    assert!(streamed_off.contains("the answer"), "prose stays visible");
}

#[test]
fn help_panel_carries_the_local_command_hints() {
    let mut model = Model::new("s1", "/work");
    model.help = true;
    let rendered = screen(&mut model, 80, 30, ColorMode::None, 0);
    // The one help row that names the local slash commands: it must keep
    // mentioning every command the menu advertises, or an operator reading
    // the help panel cannot discover them.
    for command in [
        "/details",
        "/clear",
        "/export",
        "/exit",
        "/preset",
        "/model",
        "/status",
        "/resume",
        "/rename",
        "/schedule",
        "/queue",
        "/attach",
        "/pin",
        "/archive",
        "/tree",
    ] {
        assert!(
            rendered.contains(command),
            "help row must name {command}: {rendered}"
        );
    }
}

/// `draw` never panics on a degenerate frame.
///
/// `CLAUDE.md` lists this as an invariant and `ui.rs` opens with it in the
/// module doc, but no test exercised it: every existing case draws into a
/// normal 60x20 buffer. A terminal resized to 0 columns or 1x1 must render
/// (or render nothing) rather than unwind, since the draw runs on the UI
/// thread and a panic there ends the session.
#[test]
fn draw_survives_degenerate_frames() {
    for (width, height) in [(0_u16, 0_u16), (1, 1), (1, 20), (60, 1), (2, 2)] {
        let mut model = Model::new("session-degenerate", "/work");
        model.title = Some("a title that will not fit".to_owned());
        // The assertion is that the draw completes: `screen` panics if the
        // terminal draw or the buffer walk does.
        let out = screen(&mut model, width, height, ColorMode::None, 0);
        // `screen` appends one newline per buffer row, so the row count is
        // exactly the frame height.
        assert_eq!(
            out.lines().count(),
            usize::from(height),
            "the frame is exactly {width}x{height}: {out:?}"
        );
    }
}

/// The approval card floats with a preferred floor (8 rows / 20 columns);
/// on a frame smaller than that floor the rect must be clipped to the frame
/// instead of handed to `Clear`/`Block`. The 2026-12-03 live crash: a pane
/// resized to 158x2 while an approval was pending panicked in `Clear` at
/// buffer index (34, 2) because the card kept its 8-row floor.
#[test]
fn approval_overlay_is_clipped_to_a_degenerate_frame() {
    for (width, height) in [(158_u16, 2_u16), (40, 1), (10, 2), (1, 1), (0, 0)] {
        let mut model = Model::new("session-degenerate", "/work");
        model.approval = Some(approval("cargo test", 0));
        let out = screen(&mut model, width, height, ColorMode::None, 0);
        assert_eq!(
            out.lines().count(),
            usize::from(height),
            "the approval card stays inside {width}x{height}"
        );
    }
}

/// Typing with the menu open must keep the menu on screen (marked stale)
/// and keep every band in place: the menu is an overlay above the input,
/// so its open/close cycle cannot resize the content band or bounce the
/// frame. The keystrokes run through the real `handle_key` path — a key
/// edit keeps the open menu (marked stale via the edit arm), Tab on a
/// stale menu applies nothing, and the recompute restores applicability.
#[test]
fn typing_keeps_the_menu_and_the_band_layout_stable() {
    let mut model = Model::new("s1", "/work");
    model.input = "@doc/".to_owned();
    model.caret = model.input.len();
    model.refresh_completion(1_000);
    let query = model.poll_completion(1_120).expect("due after debounce");
    assert_eq!(query.kind, CompletionKind::File);
    model.set_completion(vec![
        CompletionItem {
            label: "doc/prd.md".to_owned(),
            description: String::new(),
        },
        CompletionItem {
            label: "doc/review/".to_owned(),
            description: String::new(),
        },
    ]);
    assert!(!model.completion_stale);

    // The operator keeps typing through the REAL key router: the menu must
    // stay (marked stale), the input and footer must sit on the SAME rows.
    assert_eq!(
        handle_key(&mut model, key(KeyCode::Char('p')), 1_200),
        KeyAction::None
    );
    assert_eq!(model.input, "@doc/p");
    assert_eq!(model.caret, model.input.len());
    assert!(
        model.completion_stale,
        "an edit with an open menu marks it stale"
    );
    assert!(
        model.completion.is_some(),
        "the menu never disappears mid-word"
    );
    let frame_stale = screen(&mut model, 80, 30, ColorMode::None, 1_200);
    assert!(
        frame_stale.contains("doc/prd.md"),
        "the stale menu keeps rendering its rows: {frame_stale}"
    );
    // Tab on a stale menu applies nothing.
    assert_eq!(
        handle_key(&mut model, key(KeyCode::Tab), 1_250),
        KeyAction::None
    );
    assert_eq!(model.input, "@doc/p");
    // The recompute replaces the stale rows and restores applicability. The
    // loop face is: keystroke re-armed the debounce (due = edit+120), the
    // next tick publishes the new query with a fresh window, and the poll
    // answers once THAT window elapses.
    model.refresh_completion(1_250);
    assert_eq!(model.poll_completion(1_300), None, "still debouncing");
    let query = model
        .poll_completion(1_371)
        .expect("the stale menu no longer blocks the recompute");
    assert_eq!(query.query, "doc/p");
    model.set_completion(vec![CompletionItem {
        label: "doc/prd.md".to_owned(),
        description: String::new(),
    }]);
    assert!(!model.completion_stale);
    assert_eq!(
        handle_key(&mut model, key(KeyCode::Tab), 1_350),
        KeyAction::None
    );
    assert_eq!(model.input, "@doc/prd.md ");

    // Band stability: with the menu open the footer row sits exactly where
    // it sits with the menu closed (the overlay owns no band-stack row).
    let mut closed = Model::new("s1", "/work");
    closed.input = "plain text".to_owned();
    closed.caret = closed.input.len();
    let frame_closed = screen(&mut closed, 80, 30, ColorMode::None, 0);
    let footer_of = |frame: &str| frame.lines().next_back().unwrap_or("").to_owned();
    assert_eq!(
        footer_of(&frame_stale),
        footer_of(&frame_closed),
        "the footer row must not move when the menu opens: {frame_stale}"
    );
}

/// The bare-route hidden gate: a bare word never ranks a path carrying a
/// hidden segment; a query that itself starts with a dot opts in (the dsh
/// `visibleForGlobalQuery` contract).
#[test]
fn a_bare_query_hides_hidden_segments_unless_it_opts_in() {
    struct TempRoot(std::path::PathBuf);
    impl Drop for TempRoot {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }
    let root = std::env::temp_dir().join(format!("fr-tui-at-hidden-{}", uuid::Uuid::new_v4()));
    let _root_guard = TempRoot(root.clone());
    std::fs::create_dir_all(root.join(".secret")).expect("hidden dir");
    std::fs::write(root.join(".secret/keys.env"), "k").expect("hidden file");
    std::fs::write(root.join("README.md"), "r").expect("open file");

    let bare = file_completion_items_for_tests(&root, "keys");
    assert!(
        bare.is_empty(),
        "a bare word never surfaces a hidden segment: {:?}",
        bare.iter().map(|item| &item.label).collect::<Vec<_>>()
    );
    let opted = file_completion_items_for_tests(&root, ".secret/k");
    assert!(
        opted.iter().any(|item| item.label == ".secret/keys.env"),
        "a dot-prefixed query opts into hidden segments: {opted:?}"
    );
}

/// The opaque-id interaction: a picker is filtered and confirmed with
/// ordinary typing and Enter, never by retyping a session UUID.
#[test]
fn a_picker_filters_and_confirms_without_typing_an_id() {
    let mut model = Model::new("s1", "/work");
    model.open_picker(Picker::new(
        PickerKind::Resume,
        "Resume a session",
        vec![
            PickerRow::new("session-a", "Fix the parser", "2m ago · session-a"),
            PickerRow::new("session-b", "Write the docs", "3h ago · session-b"),
        ],
    ));
    for character in "docs".chars() {
        assert_eq!(
            handle_key(&mut model, key(KeyCode::Char(character)), 0),
            KeyAction::None
        );
    }
    assert_eq!(
        model.picker.as_ref().map(|picker| picker.rows.len()),
        Some(1)
    );
    assert_eq!(
        handle_key(&mut model, key(KeyCode::Enter), 0),
        KeyAction::PickerConfirm(fr_tui::picker::PickerChoice {
            kind: PickerKind::Resume,
            value: "session-b".to_owned(),
            target: None,
        })
    );
    assert!(model.picker.is_none(), "confirmation closes the overlay");
}

/// Esc cancels the picker without touching the editor behind it.
#[test]
fn esc_cancels_the_picker_and_keeps_the_draft() {
    let mut model = Model::new("s1", "/work");
    model.input = "draft".to_owned();
    model.caret = model.input.len();
    model.open_picker(Picker::new(
        PickerKind::Model,
        "Select a model route",
        vec![PickerRow::new("p/m", "Model", "provider p")],
    ));
    assert_eq!(
        handle_key(&mut model, key(KeyCode::Esc), 0),
        KeyAction::None
    );
    assert!(model.picker.is_none());
    assert_eq!(model.input, "draft");
}

/// A paste while a picker owns the keyboard filters the picker and never
/// leaks into the editor behind it.
#[test]
fn a_paste_while_the_picker_is_open_routes_to_its_filter() {
    let mut model = Model::new("s1", "/work");
    model.open_picker(Picker::new(
        PickerKind::Resume,
        "Resume a session",
        vec![PickerRow::new("session-a", "Fix the parser", "session-a")],
    ));
    handle_paste(&mut model, "pasted text", 0);
    assert_eq!(model.input, "");
    let picker = model.picker.as_ref().expect("picker");
    assert_eq!(picker.filter, "pasted text");
    assert_eq!(picker.rows.len(), 0);
}

/// The picker renders its title, rows, filter line, and key hint; a
/// degenerate frame still renders without unwinding.
#[test]
fn the_picker_overlay_renders_rows_filter_and_hint() {
    let mut model = Model::new("s1", "/work");
    model.open_picker(Picker::new(
        PickerKind::Resume,
        "Resume a session",
        vec![
            PickerRow::new("session-a", "Fix the parser", "2m ago · session-a"),
            PickerRow::new("session-b", "Write the docs", "3h ago · session-b").current(),
        ],
    ));
    let frame = screen(&mut model, 80, 24, ColorMode::None, 0);
    assert!(frame.contains("Resume a session"), "{frame}");
    assert!(frame.contains("Fix the parser"), "{frame}");
    assert!(frame.contains("Write the docs *"), "{frame}");
    assert!(frame.contains("(type to narrow)"), "{frame}");
    assert!(frame.contains("enter confirm"), "{frame}");
    // The filter narrows the visible rows.
    for character in "docs".chars() {
        let _ = handle_key(&mut model, key(KeyCode::Char(character)), 0);
    }
    let frame = screen(&mut model, 80, 24, ColorMode::None, 0);
    assert!(frame.contains("Write the docs"), "{frame}");
    assert!(!frame.contains("Fix the parser"), "{frame}");
    assert!(
        frame.contains("1 of 2"),
        "the match count is visible: {frame}"
    );
    // A frame smaller than the overlay must neither panic nor leave the
    // cursor in the editor.
    let _ = screen(&mut model, 2, 2, ColorMode::None, 0);
}
