use super::Args;
use super::BusEvent;
use super::DESCRIPTOR;
use super::ExitOutput;
use super::FRAME;
use super::HostLink;
use super::ShellState;
use super::UiCore;
use super::apply_tui_mode;
use super::base64_encode;
use super::coalesce_bus;
use super::decode_event;
use super::frame_spacing;
use super::open_terminal;
use super::parse_args;
use super::persist_tui_setting;
use super::refresh_after_mode_switch;
use super::resolve_alternate_screen;
use super::resolve_autocomplete_max_visible;
use super::resolve_editor_padding_x;
use super::resolve_exit_output;
use super::resolve_exit_transcript;
use super::resolve_output_pad;
use super::resolve_show_hardware_cursor;
use super::resolve_show_reasoning;
use super::resolve_terminal_scrollback;
use super::resolve_theme;
use super::setup;
use super::test_support::*;
use crate::model::Block;
use crate::model::Model;
use crate::theme::Theme;
use fr_wire::content::RawObject;
use fr_wire::event::SessionEvent;
use fr_wire::event::SessionEventData;
use fr_wire::event::ToolCallData;
use fr_wire::ids::SessionSeq;
use fr_wire::ids::ToolCallId;
use serde_json::Value;
use serde_json::json;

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
        serde_json::json!(["tui-startup", "tui-interaction", "tui-view"])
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
    assert!(
        parsed["inject"]
            .as_array()
            .is_some_and(|rows| !rows.iter().any(|row| row == "workflowEngine")),
        "the generic TUI host does not inject workflowEngine"
    );
    assert!(parsed["listen"].get("workflow/start").is_none());
    for service in [
        "settings",
        "pluginInventory",
        "mcp-resources",
        "credentials",
        "terminals",
        "workspaceChanges",
        "ide",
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
fn descriptor_provides_the_generic_view_seam_and_no_workflow_events() {
    let parsed: Value = serde_json::from_slice(DESCRIPTOR).expect("descriptor json");
    assert_eq!(
        parsed["provide"],
        json!(["tui-startup", "tui-interaction", "tui-view"])
    );
    assert!(
        parsed["inject"]
            .as_array()
            .is_some_and(|list| !list.iter().any(|item| item == "workflowEngine"))
    );
    assert_eq!(parsed["listen"]["schedule/changed"], json!(11));
    assert_eq!(parsed["listen"]["goal/activation-changed"], json!(12));
    assert_eq!(parsed["listen"]["ide/selection-changed"], json!(19));
    assert!(parsed["listen"].get("workflow/start").is_none());
    assert!(matches!(
        decode_event(19, b"{}").expect("ide decoded"),
        BusEvent::IdeChanged
    ));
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
            type_name: "workspace-root/change".to_owned(),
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

#[test]
fn desired_program_status_tracks_blocked_working_and_idle() {
    use super::ui_loop_handlers::desired_program_status;
    use crate::env::ProgramStatusState;
    let mut model = Model::new("s", "/w");
    assert_eq!(desired_program_status(&model).0, ProgramStatusState::Idle);
    model.running = true;
    let working = desired_program_status(&model);
    assert_eq!(working.0, ProgramStatusState::Working);
    assert!(working.2.as_deref().is_some_and(|m| m.contains("Working")));
    model.compacting = true;
    assert!(
        desired_program_status(&model)
            .2
            .as_deref()
            .is_some_and(|m| m.contains("Compacting"))
    );
    model.compacting = false;
    model.approval = Some(crate::model::ApprovalDialog {
        tool: "bash".to_owned(),
        kind: "command".to_owned(),
        command: "rm -rf build".to_owned(),
        selected: 0,
        queued: 1,
        agent: "s".to_owned(),
    });
    let blocked = desired_program_status(&model);
    assert_eq!(blocked.0, ProgramStatusState::Blocked);
    assert_eq!(blocked.1, Some("permission"));
    assert!(blocked.2.as_deref().is_some_and(|m| m.contains("bash")));
    model.approval = None;
    model.secret_prompt = Some(crate::model::SecretPrompt {
        reference: "DEEPSEEK_API_KEY".to_owned(),
        value: String::new(),
    });
    let auth = desired_program_status(&model);
    assert_eq!(auth.0, ProgramStatusState::Blocked);
    assert_eq!(auth.1, Some("auth"));
}

#[test]
fn terminal_link_open_rejects_non_http_and_control_urls() {
    use super::open_url;
    assert!(open_url("javascript:alert(1)").is_err());
    assert!(open_url("file:///etc/passwd").is_err());
    assert!(open_url("https://example.com/\x07evil").is_err());
    assert!(open_url("https://example.com/with space").is_err());
}

#[test]
#[expect(
    clippy::too_many_lines,
    reason = "one integration scenario covers modal priority, privacy, done/error and resync"
)]
fn program_status_prefers_question_keeps_prompts_private_and_reports_outcomes() {
    use super::ui_loop_handlers::desired_program_status;
    use crate::env::ProgramStatusState;
    let mut model = Model::new("s", "/w");
    model.approval = Some(crate::model::ApprovalDialog {
        tool: "bash".to_owned(),
        kind: "command".to_owned(),
        command: "rm -rf build".to_owned(),
        selected: 0,
        queued: 1,
        agent: "s".to_owned(),
    });
    model.question = Some(crate::model::QuestionDialog {
        questions: vec![crate::model::QuestionView {
            id: "q".to_owned(),
            header: Some("Choose target\nsecret detail".to_owned()),
            question: "What is the secret token?".to_owned(),
            detail: Some("PRIVATE".to_owned()),
            options: Vec::new(),
            multi_select: false,
            approve: None,
            plan_review: false,
        }],
        page: 0,
        cursor: 0,
        selected: vec![Vec::new()],
        other: vec![String::new()],
        other_edit: Vec::new(),
        editing_other: false,
        review_selected: 0,
        agent: "s".to_owned(),
        call_id: None,
    });
    let blocked = desired_program_status(&model);
    assert_eq!(blocked.0, ProgramStatusState::Blocked);
    assert_eq!(blocked.1, Some("question"));
    let message = blocked.2.as_deref().unwrap_or_default();
    assert!(message.contains("Choose target"), "{message}");
    assert!(
        !message.contains("secret"),
        "prompt body stays private: {message}"
    );
    assert!(!message.contains("PRIVATE"), "{message}");

    model.question = None;
    model.approval = None;
    model.apply_event(&SessionEvent {
        seq: SessionSeq::new(1).expect("seq"),
        time: 1,
        data: SessionEventData::TurnStart(fr_wire::event::TurnStartData {
            turn: 1,
            extra: RawObject::new(),
        }),
        ignorable: None,
        surface_op: None,
        source_event_seqs: None,
    });
    assert_eq!(
        desired_program_status(&model).0,
        ProgramStatusState::Working
    );
    model.apply_event(&SessionEvent {
        seq: SessionSeq::new(2).expect("seq"),
        time: 2,
        data: SessionEventData::TurnEnd(fr_wire::event::TurnEndData {
            turn: 1,
            reason: fr_wire::event::TurnEndReason::Known(
                fr_wire::event::TurnEndReasonKind::Completed,
            ),
            extra: RawObject::new(),
        }),
        ignorable: None,
        surface_op: None,
        source_event_seqs: None,
    });
    assert_eq!(desired_program_status(&model).0, ProgramStatusState::Done);
    model.apply_error("provider failed\nsecond line");
    let error = desired_program_status(&model);
    assert_eq!(error.0, ProgramStatusState::Error);
    assert_eq!(error.2.as_deref(), Some("provider failed"));
    model.apply_event(&SessionEvent {
        seq: SessionSeq::new(3).expect("seq"),
        time: 3,
        data: SessionEventData::TurnEnd(fr_wire::event::TurnEndData {
            turn: 2,
            reason: fr_wire::event::TurnEndReason::Known(
                fr_wire::event::TurnEndReasonKind::Error {
                    error: fr_wire::call_config::Failure {
                        message: "upstream failed\nstack".to_owned(),
                        code: "UPSTREAM".to_owned(),
                        status: None,
                        provider_retry_after_ms: None,
                        request_id: None,
                        offload_images: None,
                        trace_id: None,
                    },
                },
            ),
            extra: RawObject::new(),
        }),
        ignorable: None,
        surface_op: None,
        source_event_seqs: None,
    });
    let turn_error = desired_program_status(&model);
    assert_eq!(turn_error.0, ProgramStatusState::Error);
    assert_eq!(turn_error.2.as_deref(), Some("upstream failed"));
    model.resync(&[]).expect("resync");
    assert_eq!(desired_program_status(&model).0, ProgramStatusState::Idle);
}
