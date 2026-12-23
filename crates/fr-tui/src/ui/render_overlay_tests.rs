use super::test_support::{draw_terminal, frame_text, mouse, plain_key, row_text};
use super::*;
use crate::env::ColorMode;
use crate::keys::KeyAction;
use crate::keys::handle_key;
use crate::model::ApprovalDialog;
use crate::model::Block as TimelineBlock;
use crate::model::Model;
use crate::theme::Palette;
use crossterm::event::MouseEventKind;
use ratatui::backend::TestBackend;
use ratatui::style::Modifier;

#[test]
fn terminal_overlay_shows_osc_program_title() {
    let mut view = crate::terminal_view::TerminalView::from_open(
        "term-1",
        &serde_json::json!({"stream":{"streamId":"s-1","open":{
            "sequence":1,"screen":"","writable":true,
            "info":{"cols":40,"rows":5,"title":"bash"}
        }}}),
    )
    .expect("open");
    view.apply_poll(&serde_json::json!({
        "frames":[{"type":"output","sequence":2,"data":"\u{1b}]2;Build shell\u{7}ok"}],
        "cursor":2,"closed":false
    }))
    .expect("poll");
    let mut model = Model::new("s", "/work");
    model.terminal = Some(view);
    let frame = frame_text(&draw_terminal(&mut model, 80, 24));
    assert!(frame.contains("Terminal · bash · Build shell"), "{frame}");
}

#[test]
fn terminal_mouse_selects_text_locally_and_ctrl_shift_c_copies() {
    let mut model = Model::new("s", "/work");
    model.terminal = Some(
        crate::terminal_view::TerminalView::from_open(
            "term-1",
            &serde_json::json!({"stream":{"streamId":"s-1","open":{
                "sequence":1,"screen":"alpha\r\nbeta","writable":true,
                "info":{"cols":20,"rows":4}
            }}}),
        )
        .expect("view"),
    );
    let _ = draw_terminal(&mut model, 80, 24);
    let body = model.frame.terminal_body;
    let down = mouse(
        crossterm::event::MouseEventKind::Down(crossterm::event::MouseButton::Left),
        body.x + 1,
        body.y,
    );
    assert_eq!(
        crate::mouse::handle_mouse_outcome(&mut model, down),
        crate::mouse::MouseOutcome::None
    );
    let drag = mouse(
        crossterm::event::MouseEventKind::Drag(crossterm::event::MouseButton::Left),
        body.x + 2,
        body.y + 1,
    );
    let _ = crate::mouse::handle_mouse_outcome(&mut model, drag);
    let up = mouse(
        crossterm::event::MouseEventKind::Up(crossterm::event::MouseButton::Left),
        body.x + 2,
        body.y + 1,
    );
    let _ = crate::mouse::handle_mouse_outcome(&mut model, up);
    assert_eq!(
        model
            .terminal
            .as_ref()
            .and_then(crate::terminal_view::TerminalView::selected_text)
            .as_deref(),
        Some("lpha\nbet")
    );
    let copy = crossterm::event::KeyEvent::new(
        crossterm::event::KeyCode::Char('C'),
        crossterm::event::KeyModifiers::CONTROL | crossterm::event::KeyModifiers::SHIFT,
    );
    assert_eq!(
        handle_key(&mut model, copy, 0),
        KeyAction::CopySelection("lpha\nbet".to_owned())
    );
}

#[test]
fn terminal_chrome_shows_live_and_scrolled_status() {
    use std::fmt::Write as _;
    let mut screen = String::from("\u{1b}[?1000h");
    for i in 0..40 {
        let _ = write!(screen, "row{i}\r\n");
    }
    let mut model = Model::new("s", "/work");
    model.terminal = Some(
        crate::terminal_view::TerminalView::from_open(
            "term-1",
            &serde_json::json!({"stream":{"streamId":"s-1","open":{
                "sequence":1,
                "screen": screen,
                "writable":true,
                "info":{"cols":20,"rows":3,"title":"bash"}
            }}}),
        )
        .expect("view"),
    );
    let live = frame_text(&draw_terminal(&mut model, 60, 10));
    assert!(live.contains("● LIVE"), "{live}");
    assert!(live.contains("esc detach"), "{live}");
    let up = crossterm::event::KeyEvent::new(
        crossterm::event::KeyCode::PageUp,
        crossterm::event::KeyModifiers::SHIFT,
    );
    let _ = handle_key(&mut model, up, 0);
    let scrolled = frame_text(&draw_terminal(&mut model, 60, 10));
    assert!(scrolled.contains("SCROLL"), "{scrolled}");
    assert!(scrolled.contains("shift+End live"), "{scrolled}");
}

#[test]
fn terminal_mouse_forwards_sgr_and_completion_rows_click_select() {
    let mut model = Model::new("s", "/work");
    model.terminal = Some(
        crate::terminal_view::TerminalView::from_open(
            "term-1",
            &serde_json::json!({"stream":{"streamId":"s-1","open":{
                "sequence":1,"screen":"\u{1b}[?1000h","writable":true
            }}}),
        )
        .expect("view"),
    );
    let outcome = crate::mouse::handle_mouse_outcome(
        &mut model,
        mouse(
            crossterm::event::MouseEventKind::Down(crossterm::event::MouseButton::Left),
            4,
            2,
        ),
    );
    assert_eq!(
        outcome,
        crate::mouse::MouseOutcome::Action(crate::keys::KeyAction::TerminalSend(
            "\u{1b}[<0;5;3M".to_owned()
        ))
    );

    let mut comp = Model::new("s", "/work");
    comp.input = "/".to_owned();
    comp.caret = 1;
    comp.refresh_completion(0);
    let _query = comp.poll_completion(120).expect("query due");
    comp.set_completion(vec![
        crate::complete::CompletionItem {
            label: "/alpha".to_owned(),
            description: String::new(),
        },
        crate::complete::CompletionItem {
            label: "/beta".to_owned(),
            description: String::new(),
        },
    ]);
    let _ = draw_terminal(&mut comp, 60, 20);
    let (row, index) = *comp
        .completion_hits
        .iter()
        .find(|&&(_, index)| index == 1)
        .expect("second completion row");
    let key = crate::mouse::handle_mouse(
        &mut comp,
        mouse(
            crossterm::event::MouseEventKind::Down(crossterm::event::MouseButton::Left),
            2,
            row,
        ),
    )
    .expect("completion click synthesizes Tab");
    assert_eq!(comp.completion.as_ref().expect("menu").selected, 1);
    let _ = crate::keys::handle_key(&mut comp, key, 0);
    assert_eq!(comp.input, "/beta ");
    assert_eq!(index, 1);
}

#[test]
fn footer_shows_git_branch_and_attachment_placeholders_become_cards() {
    let mut model = Model::new("s", "/work");
    model.git_branch = Some("main".to_owned());
    model
        .blocks
        .push(TimelineBlock::User("[image: photo.png 640x480]".to_owned()));
    let terminal = draw_terminal(&mut model, 80, 24);
    let frame = frame_text(&terminal);
    let header = row_text(&terminal, 0);
    assert!(header.contains("work (main)"), "{header}");
    let footer: String = footer_lines(&model, 80, &Palette::default(), ColorMode::None, 0)
        .iter()
        .flat_map(|line| line.spans.iter().map(|span| span.content.as_ref()))
        .collect();
    assert!(
        !footer.contains("work (main)"),
        "workspace moved to the header: {footer}"
    );
    assert!(frame.contains("▣ [image: photo.png 640x480]"), "{frame}");
}

#[test]
fn retry_compaction_and_toast_render_in_the_composer_border() {
    let mut model = Model::new("s", "/work");
    model.retry = Some(crate::model::RetryStatus {
        attempt: 2,
        max: Some(5),
        retry_at_ms: 6_000,
    });
    let draw_at = |model: &mut Model, now_ms: i64| -> String {
        let backend = TestBackend::new(80, 20);
        let mut terminal = ratatui::Terminal::new(backend).expect("terminal");
        terminal
            .draw(|frame| {
                draw(frame, model, &Palette::default(), ColorMode::None, now_ms);
            })
            .expect("draw");
        frame_text(&terminal)
    };
    let frame = draw_at(&mut model, 2_000);
    assert!(
        frame.contains("Retrying (2/5) in 4s... (esc to cancel)"),
        "{frame}"
    );
    let frame = draw_at(&mut model, 6_000);
    assert!(frame.contains("Retrying (2/5) in 0s"), "{frame}");
    model.retry = None;
    model.compacting = true;
    model.compaction_reason = Some("threshold".to_owned());
    let frame = draw_at(&mut model, 2_000);
    assert!(frame.contains("compacting · threshold"), "{frame}");
    model.compacting = false;
    model.compaction_reason = None;
    model.set_toast("Tool output: expanded", 1_000);
    let frame = draw_at(&mut model, 1_000);
    assert!(frame.contains("Tool output: expanded"), "{frame}");
    let frame = draw_at(&mut model, 4_000);
    assert!(
        !frame.contains("Tool output: expanded"),
        "an expired toast is cleared: {frame}"
    );
    assert!(model.toast.is_none());
}

#[test]
fn approval_card_shows_hover_scrollbar_and_session_only_note() {
    let mut model = Model::new("s", "/work");
    let command = (1..=30)
        .map(|index| format!("command line {index}"))
        .collect::<Vec<_>>()
        .join("\n");
    model.approval = Some(ApprovalDialog {
        tool: "bash".to_owned(),
        kind: "command".to_owned(),
        command,
        selected: 0,
        queued: 1,
        agent: "s".to_owned(),
    });
    let terminal = draw_terminal(&mut model, 80, 20);
    let frame = frame_text(&terminal);
    assert!(frame.contains("waiting for decision"), "{frame}");
    assert!(frame.contains("a = this TUI session only"), "{frame}");
    assert!(frame.contains("more lines"), "{frame}");
    assert!(
        frame.contains('█'),
        "overflowing command output draws a scrollbar thumb: {frame}"
    );
    let option_row = model
        .approval_hits
        .iter()
        .find(|&&(_, index)| index == 2)
        .map(|&(row, _)| row)
        .expect("the third option row is mapped");
    let moved = crossterm::event::MouseEvent {
        kind: MouseEventKind::Moved,
        column: 4,
        row: option_row,
        modifiers: crossterm::event::KeyModifiers::NONE,
    };
    let _ = crate::mouse::handle_mouse_outcome(&mut model, moved);
    assert_eq!(model.approval_hover, Some(2));
    let terminal = draw_terminal(&mut model, 80, 20);
    let buffer = terminal.backend().buffer();
    let row_text: String = (0..80)
        .map(|x| buffer[(x, option_row)].symbol().to_owned())
        .collect();
    assert!(
        row_text.contains("› No, don't run it (n)"),
        "the hovered option gets a distinct marker: {row_text}"
    );
    let n_column = row_text
        .find("No, don't run it")
        .and_then(|index| u16::try_from(index).ok())
        .expect("option text column");
    assert!(
        buffer[(n_column, option_row)]
            .modifier
            .contains(Modifier::UNDERLINED),
        "the hovered option is underlined"
    );
    let click = crossterm::event::MouseEvent {
        kind: MouseEventKind::Down(crossterm::event::MouseButton::Left),
        column: 4,
        row: option_row,
        modifiers: crossterm::event::KeyModifiers::NONE,
    };
    let outcome = crate::mouse::handle_mouse_outcome(&mut model, click);
    assert!(
        matches!(outcome, crate::mouse::MouseOutcome::Key(key) if key.code == crossterm::event::KeyCode::Enter)
    );
    assert_eq!(model.approval.as_ref().expect("dialog").selected, 2);
}

#[test]
fn drag_selection_copies_screen_text_and_ctrl_x_prefers_selection() {
    let mut model = Model::new("s", "/work");
    model
        .blocks
        .push(TimelineBlock::User("hello world".to_owned()));
    model
        .blocks
        .push(TimelineBlock::Assistant("assistant answer".to_owned()));
    let _ = draw_terminal(&mut model, 70, 24);
    let row_index = model
        .frame_rows
        .iter()
        .rposition(|row| {
            row.iter()
                .map(String::as_str)
                .collect::<String>()
                .contains("hello world")
        })
        .expect("the user row is in the frame");
    let row_text: String = model.frame_rows[row_index]
        .iter()
        .map(String::as_str)
        .collect();
    let cell_of = |byte_index: usize| row_text[..byte_index].chars().count();
    let start_col = cell_of(row_text.find("hello").expect("hello column"));
    let end_col = cell_of(row_text.find("world").expect("world column") + "world".len() - 1);
    let y = u16::try_from(row_index).expect("row fits");
    let x0 = u16::try_from(start_col).expect("col fits");
    let x1 = u16::try_from(end_col).expect("col fits");
    let event = |kind: MouseEventKind, column: u16| crossterm::event::MouseEvent {
        kind,
        column,
        row: y,
        modifiers: crossterm::event::KeyModifiers::NONE,
    };
    let _ = crate::mouse::handle_mouse_outcome(
        &mut model,
        event(
            MouseEventKind::Down(crossterm::event::MouseButton::Left),
            x0,
        ),
    );
    let _ = crate::mouse::handle_mouse_outcome(
        &mut model,
        event(
            MouseEventKind::Drag(crossterm::event::MouseButton::Left),
            x1,
        ),
    );
    let outcome = crate::mouse::handle_mouse_outcome(
        &mut model,
        event(MouseEventKind::Up(crossterm::event::MouseButton::Left), x1),
    );
    assert!(
        matches!(
            outcome,
            crate::mouse::MouseOutcome::Action(KeyAction::CopySelection(ref text))
                if text == "hello world"
        ),
        "copy-on-select returns the dragged text: {outcome:?}"
    );
    let terminal = draw_terminal(&mut model, 70, 24);
    assert!(
        terminal.backend().buffer()[(x0, y)]
            .modifier
            .contains(Modifier::REVERSED),
        "the selection is highlighted in the frame"
    );
    let ctrl_x = crossterm::event::KeyEvent::new(
        crossterm::event::KeyCode::Char('x'),
        crossterm::event::KeyModifiers::CONTROL,
    );
    assert_eq!(
        crate::keys::handle_key(&mut model, ctrl_x, 0),
        KeyAction::CopySelection("hello world".to_owned()),
        "Ctrl+X prefers the active selection"
    );
    // Clicking outside the timeline/input clears the selection so Ctrl+X
    // falls back to the last assistant message.
    let header = crossterm::event::MouseEvent {
        kind: MouseEventKind::Down(crossterm::event::MouseButton::Left),
        column: 1,
        row: 0,
        modifiers: crossterm::event::KeyModifiers::NONE,
    };
    let _ = crate::mouse::handle_mouse_outcome(&mut model, header);
    assert!(model.selection.is_none());
    assert_eq!(
        crate::keys::handle_key(&mut model, ctrl_x, 0),
        KeyAction::CopyText("assistant answer".to_owned())
    );
}

#[test]
fn dragging_inside_a_tool_card_selects_without_toggling_it() {
    let mut model = Model::new("s", "/work");
    model
        .blocks
        .push(TimelineBlock::Tool(crate::model::ToolCard {
            call_id: "c1".to_owned(),
            name: "bash".to_owned(),
            arguments: "echo hi".to_owned(),
            created_ms: 0,
            started_ms: Some(0),
            finished_ms: Some(1),
            error: Some(false),
            result: Some("line one\nline two".to_owned()),
            expanded: true,
        }));
    let _ = draw_terminal(&mut model, 70, 24);
    let hit = model.block_hits.first().copied().expect("tool card hit");
    let y = hit.rect.y;
    let event = |kind: MouseEventKind, column: u16| crossterm::event::MouseEvent {
        kind,
        column,
        row: y,
        modifiers: crossterm::event::KeyModifiers::NONE,
    };
    let _ = crate::mouse::handle_mouse_outcome(
        &mut model,
        event(
            MouseEventKind::Down(crossterm::event::MouseButton::Left),
            hit.rect.x + 2,
        ),
    );
    let _ = crate::mouse::handle_mouse_outcome(
        &mut model,
        event(
            MouseEventKind::Drag(crossterm::event::MouseButton::Left),
            hit.rect.x + 6,
        ),
    );
    let outcome = crate::mouse::handle_mouse_outcome(
        &mut model,
        event(
            MouseEventKind::Up(crossterm::event::MouseButton::Left),
            hit.rect.x + 6,
        ),
    );
    assert!(
        matches!(
            outcome,
            crate::mouse::MouseOutcome::Action(KeyAction::CopySelection(_))
        ),
        "{outcome:?}"
    );
    let TimelineBlock::Tool(card) = &model.blocks[0] else {
        panic!("tool card");
    };
    assert!(card.expanded, "dragging must not collapse the card");
}

#[test]
fn drag_selection_inside_the_composer_copies_the_draft_slice() {
    let mut model = Model::new("s", "/work");
    model.input = "draft text".to_owned();
    model.caret = model.input.len();
    let _ = draw_terminal(&mut model, 70, 24);
    let y = model.frame.input.y;
    let row_text: String = model.frame_rows[usize::from(y)]
        .iter()
        .map(String::as_str)
        .collect();
    let start = row_text.find("draft").expect("draft column");
    let end = start + "draft".len() - 1;
    let x0 = u16::try_from(start).expect("col fits");
    let x1 = u16::try_from(end).expect("col fits");
    let event = |kind: MouseEventKind, column: u16| crossterm::event::MouseEvent {
        kind,
        column,
        row: y,
        modifiers: crossterm::event::KeyModifiers::NONE,
    };
    let _ = crate::mouse::handle_mouse_outcome(
        &mut model,
        event(
            MouseEventKind::Down(crossterm::event::MouseButton::Left),
            x0,
        ),
    );
    let _ = crate::mouse::handle_mouse_outcome(
        &mut model,
        event(
            MouseEventKind::Drag(crossterm::event::MouseButton::Left),
            x1,
        ),
    );
    let outcome = crate::mouse::handle_mouse_outcome(
        &mut model,
        event(MouseEventKind::Up(crossterm::event::MouseButton::Left), x1),
    );
    assert!(
        matches!(
            outcome,
            crate::mouse::MouseOutcome::Action(KeyAction::CopySelection(ref text))
                if text == "draft"
        ),
        "composer selection copies the visible draft slice: {outcome:?}"
    );
}

#[test]
#[expect(
    clippy::too_many_lines,
    reason = "one test exercises settings filtering, value cycling, theme and tui-mode submenus"
)]
fn settings_overlay_cycles_values_and_theme_menu_switches_theme() {
    let mut model = Model::new("s", "/work");
    model.settings = Some(crate::model::SettingsOverlay::default());
    let frame = frame_text(&draw_terminal(&mut model, 80, 24));
    assert!(frame.contains("Settings"), "{frame}");
    assert!(frame.contains("Theme"), "{frame}");
    assert!(frame.contains("Show reasoning"), "{frame}");
    assert!(frame.contains("type to search"), "{frame}");
    assert!(frame.contains("enter/space to change"), "{frame}");
    for character in "theme".chars() {
        let _ = crate::keys::handle_key(
            &mut model,
            crossterm::event::KeyEvent::new(
                crossterm::event::KeyCode::Char(character),
                crossterm::event::KeyModifiers::NONE,
            ),
            0,
        );
    }
    assert_eq!(model.filtered_settings().len(), 1);
    let enter = crossterm::event::KeyEvent::new(
        crossterm::event::KeyCode::Enter,
        crossterm::event::KeyModifiers::NONE,
    );
    assert_eq!(
        crate::keys::handle_key(&mut model, enter, 0),
        KeyAction::None
    );
    assert_eq!(
        model.settings.as_ref().expect("settings").theme_menu,
        Some(0)
    );
    let frame = frame_text(&draw_terminal(&mut model, 80, 24));
    assert!(frame.contains("Theme"), "{frame}");
    assert!(frame.contains("auto ✓"), "{frame}");
    assert!(frame.contains("dark"), "{frame}");
    assert!(frame.contains("light"), "{frame}");
    assert!(frame.contains("go back"), "{frame}");
    let down = crossterm::event::KeyEvent::new(
        crossterm::event::KeyCode::Down,
        crossterm::event::KeyModifiers::NONE,
    );
    let _ = crate::keys::handle_key(&mut model, down, 0);
    let action = crate::keys::handle_key(&mut model, enter, 0);
    assert_eq!(
        action,
        KeyAction::SettingChanged {
            key: "theme".to_owned(),
            value: serde_json::json!("dark")
        }
    );
    assert_eq!(model.theme, crate::theme::Theme::Dark);
    assert!(
        model
            .settings
            .as_ref()
            .expect("settings")
            .theme_menu
            .is_none()
    );

    let ctrl_u = crossterm::event::KeyEvent::new(
        crossterm::event::KeyCode::Char('u'),
        crossterm::event::KeyModifiers::CONTROL,
    );
    let _ = crate::keys::handle_key(&mut model, ctrl_u, 0);
    for character in "reasoning".chars() {
        let _ = crate::keys::handle_key(
            &mut model,
            crossterm::event::KeyEvent::new(
                crossterm::event::KeyCode::Char(character),
                crossterm::event::KeyModifiers::NONE,
            ),
            0,
        );
    }
    let action = crate::keys::handle_key(&mut model, enter, 0);
    assert_eq!(
        action,
        KeyAction::SettingChanged {
            key: "show-reasoning".to_owned(),
            value: serde_json::json!(false)
        }
    );
    assert!(!model.show_reasoning);
    let _ = crate::keys::handle_key(&mut model, ctrl_u, 0);
    for character in "tui-mode".chars() {
        let _ = crate::keys::handle_key(
            &mut model,
            crossterm::event::KeyEvent::new(
                crossterm::event::KeyCode::Char(character),
                crossterm::event::KeyModifiers::NONE,
            ),
            0,
        );
    }
    assert_eq!(model.filtered_settings().len(), 1);
    let action = crate::keys::handle_key(&mut model, enter, 0);
    assert_eq!(
        action,
        KeyAction::SettingChanged {
            key: "tui-mode".to_owned(),
            value: serde_json::json!("regular")
        }
    );
    assert_eq!(model.tui_mode, "regular");
}

#[test]
fn subagent_tree_auto_summary_and_clear_finished_subtree() {
    let mut model = Model::new("s", "/work");
    model.apply_descendant_rows(&[
        serde_json::json!({"kind":"child","id":"child-1","label":"research","status":"inactive","parent":"s","depth":1}),
        serde_json::json!({"kind":"child","id":"child-2","label":"review","status":"running","parent":"s","depth":1}),
        serde_json::json!({"kind":"child","id":"grand-1","label":"nested","status":"running","parent":"child-1","depth":2}),
    ]);
    let ids: Vec<&str> = model.subagents.iter().map(|row| row.id.as_str()).collect();
    assert_eq!(ids, vec!["child-1", "grand-1", "child-2"]);
    assert_eq!(model.subagent_descendant_count("child-1"), 1);
    model.apply_subagent_start(&serde_json::json!({
        "id": "child-1",
        "parent": "s",
        "local": true,
    }));
    let frame = frame_text(&draw_terminal(&mut model, 80, 32));
    assert!(frame.contains("● subagents · 3 running"), "{frame}");
    let input_at = frame.find("Type a message").expect("input row");
    let summary_at = frame
        .find("● subagents · 2 running")
        .or_else(|| frame.find("● subagents · 3 running"));
    assert!(summary_at.is_some_and(|at| at > 0));
    assert!(
        input_at < frame.find("nested").expect("nested activity"),
        "the running summary sits below the input: {frame}"
    );
    model.subagent_panel = true;
    let frame = frame_text(&draw_terminal(&mut model, 80, 32));
    assert!(frame.contains("subagents (1/3)"), "{frame}");
    assert!(frame.contains("└─ "), "{frame}");
    assert!(frame.contains("(+1)"), "{frame}");
    assert!(frame.contains("nested"), "{frame}");

    model.apply_subagent_end(&serde_json::json!({
        "id": "child-1",
        "parent": "s",
        "stopReason": "completed",
    }));
    assert!(!model.clear_finished_subagent("child-1"));
    model.apply_subagent_end(&serde_json::json!({
        "id": "grand-1",
        "parent": "child-1",
        "stopReason": "aborted",
    }));
    model.subagent_selected = 0;
    assert_eq!(
        handle_key(
            &mut model,
            plain_key(crossterm::event::KeyCode::Char('x')),
            0
        ),
        KeyAction::None
    );
    assert_eq!(model.subagents.len(), 1);
    assert_eq!(model.subagents[0].id, "child-2");
    let frame = frame_text(&draw_terminal(&mut model, 80, 32));
    assert!(frame.contains("subagents (1/1)"), "{frame}");
}

#[test]
fn subagent_preview_keys_message_and_interrupt() {
    let mut model = Model::new("s", "/work");
    model.apply_descendant_rows(&[serde_json::json!({
        "kind":"child","id":"child-2","label":"review","status":"running","parent":"s","depth":1
    })]);
    model.subagent_preview = Some(crate::model::SubagentPreview {
        heading: "Subagent".to_owned(),
        id: "child-2".to_owned(),
        title: "review".to_owned(),
        lines: vec!["user: go".to_owned()],
        scroll: 0,
        follow_tail: true,
    });
    let frame = frame_text(&draw_terminal(&mut model, 70, 24));
    assert!(frame.contains("Subagent · review"), "{frame}");
    assert!(frame.contains("running"), "{frame}");
    assert!(frame.contains("p msg"), "{frame}");
    assert!(frame.contains("esc close"), "{frame}");
    assert_eq!(
        handle_key(
            &mut model,
            plain_key(crossterm::event::KeyCode::Char('p')),
            0
        ),
        KeyAction::None
    );
    assert_eq!(
        model.subagent_prompt.as_ref().map(|p| p.target.as_str()),
        Some("child-2")
    );
    model.subagent_prompt = None;
    assert_eq!(
        handle_key(
            &mut model,
            plain_key(crossterm::event::KeyCode::Char('i')),
            0
        ),
        KeyAction::None
    );
    assert_eq!(model.subagent_interrupt_confirm.as_deref(), Some("child-2"));
    let frame = frame_text(&draw_terminal(&mut model, 90, 24));
    assert!(frame.contains("interrupt? i/y confirm"), "{frame}");
    assert_eq!(
        handle_key(
            &mut model,
            plain_key(crossterm::event::KeyCode::Char('i')),
            0
        ),
        KeyAction::SubagentInterrupt("child-2".to_owned())
    );
}

#[test]
fn subagent_panel_shows_interrupt_confirmation_hint() {
    let mut model = Model::new("s", "/work");
    model.subagents.push(crate::model::SubagentRow {
        id: "child-1".to_owned(),
        label: Some("research".to_owned()),
        mode: "continuable".to_owned(),
        created_at: 1,
    });
    model.subagent_panel = true;
    model.apply_subagent_start(&serde_json::json!({
        "id": "child-1",
        "parent": "s",
        "local": true,
    }));
    assert_eq!(
        handle_key(
            &mut model,
            plain_key(crossterm::event::KeyCode::Char('i')),
            0
        ),
        KeyAction::None
    );
    let frame = frame_text(&draw_terminal(&mut model, 90, 28));
    assert!(frame.contains("Interrupt subagent?"), "{frame}");
    assert!(frame.contains("i/y/enter confirm"), "{frame}");
}

#[test]
fn subagent_panel_empty_state_status_overflow_and_preview_markdown() {
    let mut model = Model::new("s", "/work");
    model.subagent_panel = true;
    let frame = frame_text(&draw_terminal(&mut model, 80, 24));
    assert!(
        frame.contains("No subagents — use the subagent tool to delegate."),
        "{frame}"
    );
    assert!(frame.contains("enter transcript"), "{frame}");
    assert!(frame.contains("x clear"), "{frame}");
    for index in 0..8 {
        model.subagents.push(crate::model::SubagentRow {
            id: format!("child-{index}-abcdefghijklmnop"),
            label: Some(format!("worker {index}")),
            mode: "continuable".to_owned(),
            created_at: 1_000,
        });
    }
    model.apply_subagent_start(&serde_json::json!({
        "id": "child-0-abcdefghijklmnop",
        "parent": "s",
        "local": true,
    }));
    let frame = frame_text(&draw_terminal(&mut model, 80, 24));
    assert!(frame.contains("subagents (1/8)"), "{frame}");
    assert!(frame.contains("worker 0"), "{frame}");
    assert!(frame.contains("· running"), "{frame}");
    assert!(frame.contains("… +4 more subagents"), "{frame}");
    model.subagent_preview = Some(crate::model::SubagentPreview {
        heading: "Subagent".to_owned(),
        id: "child-0-abcdefghijklmnop".to_owned(),
        title: "research".to_owned(),
        lines: vec!["assistant: **bold** result".to_owned()],
        scroll: 0,
        follow_tail: true,
    });
    let frame = frame_text(&draw_terminal(&mut model, 80, 24));
    assert!(frame.contains("Subagent · research"), "{frame}");
    assert!(frame.contains("bold result"), "{frame}");
    assert!(
        !frame.contains("**bold**"),
        "preview renders markdown: {frame}"
    );
}

#[test]
fn subagent_progress_renders_on_panel_and_delegation_card() {
    let mut model = Model::new("s", "/work");
    model.subagents.push(crate::model::SubagentRow {
        id: "child-1".to_owned(),
        label: Some("research".to_owned()),
        mode: "continuable".to_owned(),
        created_at: 1_000,
    });
    model.apply_subagent_start(&serde_json::json!({
        "id": "child-1",
        "parent": "s",
        "local": true,
    }));
    model.subagent_panel = true;
    model.apply_child_event(
        "child-1",
        &fr_wire::event::SessionEvent {
            seq: fr_wire::ids::SessionSeq::new(1).expect("seq"),
            time: 2_000,
            data: fr_wire::event::SessionEventData::ToolCall(fr_wire::event::ToolCallData {
                turn: 1,
                step: 1,
                call_id: fr_wire::ids::ToolCallId("c1".to_owned()),
                name: "bash".to_owned(),
                arguments: serde_json::json!({"command": "cargo test"}).to_string(),
                extra: fr_wire::content::RawObject::new(),
            }),
            ignorable: None,
            surface_op: None,
            source_event_seqs: None,
        },
    );
    let message =
        fr_wire::message::Message::Known(Box::new(fr_wire::message::KnownMessage::Assistant {
            id: fr_wire::ids::MessageId::new("m-1"),
            content: vec![fr_wire::content::ContentBlock::Known(
                fr_wire::content::KnownContentBlock::Text {
                    text: "all green".to_owned(),
                },
            )],
            source: fr_wire::message::MessageSource::Known(
                fr_wire::message::KnownMessageSource::Model {
                    provider: "deepseek-official".to_owned(),
                    model: "deepseek-flash".to_owned(),
                    replay_state: None,
                    extra: fr_wire::content::RawObject::new(),
                },
            ),
            extra: fr_wire::content::RawObject::new(),
        }));
    model.apply_child_event(
        "child-1",
        &fr_wire::event::SessionEvent {
            seq: fr_wire::ids::SessionSeq::new(2).expect("seq"),
            time: 2_500,
            data: fr_wire::event::SessionEventData::AssistantMessage(
                fr_wire::event::AssistantMessageData {
                    turn: 1,
                    step: 1,
                    message,
                    stream: Vec::new(),
                    usage: Some(fr_wire::call_config::TokenUsage {
                        input_tokens: 120,
                        output_tokens: 30,
                        cache_read_tokens: Some(40),
                        cache_write_tokens: Some(7),
                        ..fr_wire::call_config::TokenUsage::default()
                    }),
                    interrupted: None,
                    extra: fr_wire::content::RawObject::new(),
                },
            ),
            ignorable: None,
            surface_op: None,
            source_event_seqs: None,
        },
    );
    let frame = frame_text(&draw_terminal(&mut model, 140, 30));
    assert!(frame.contains("↑120 ↓30 R40 W7"), "{frame}");
    assert!(frame.contains("assistant: all green"), "{frame}");
    assert!(frame.contains("research"), "{frame}");
}

#[test]
fn subagent_tool_card_shows_live_child_progress() {
    let mut model = Model::new("s", "/work");
    model
        .blocks
        .push(TimelineBlock::Tool(crate::model::ToolCard {
            call_id: "call-1".to_owned(),
            name: "subagent".to_owned(),
            arguments: serde_json::json!({
                "description": "research",
                "prompt": "check the tests"
            })
            .to_string(),
            created_ms: 1_000,
            started_ms: Some(1_000),
            finished_ms: Some(1_100),
            error: Some(false),
            result: Some("started subagent child-1".to_owned()),
            expanded: false,
        }));
    model.subagents.push(crate::model::SubagentRow {
        id: "child-1".to_owned(),
        label: Some("research".to_owned()),
        mode: "continuable".to_owned(),
        created_at: 1_000,
    });
    model.apply_subagent_start(&serde_json::json!({
        "id": "child-1",
        "parent": "s",
        "local": true,
    }));
    model.apply_child_event(
        "child-1",
        &fr_wire::event::SessionEvent {
            seq: fr_wire::ids::SessionSeq::new(1).expect("seq"),
            time: 2_000,
            data: fr_wire::event::SessionEventData::ToolCall(fr_wire::event::ToolCallData {
                turn: 1,
                step: 1,
                call_id: fr_wire::ids::ToolCallId("c1".to_owned()),
                name: "bash".to_owned(),
                arguments: serde_json::json!({"command": "cargo test"}).to_string(),
                extra: fr_wire::content::RawObject::new(),
            }),
            ignorable: None,
            surface_op: None,
            source_event_seqs: None,
        },
    );
    let frame = frame_text(&draw_terminal(&mut model, 120, 30));
    assert!(frame.contains("↳ · bash: cargo test"), "{frame}");
}

#[test]
fn approval_card_uses_keymap_hints_and_waiting_clock() {
    let mut model = Model::new("s", "/work");
    model.approval = Some(ApprovalDialog {
        tool: "bash".to_owned(),
        kind: "command".to_owned(),
        command: "cargo test".to_owned(),
        selected: 0,
        queued: 1,
        agent: "s".to_owned(),
    });
    model.approval_opened_ms = 1_000;
    model.interaction_timeout_ms = 10_000;
    let backend = TestBackend::new(80, 24);
    let mut terminal = ratatui::Terminal::new(backend).expect("terminal");
    terminal
        .draw(|frame| {
            draw(
                frame,
                &mut model,
                &Palette::default(),
                ColorMode::None,
                4_500,
            );
        })
        .expect("draw");
    let frame = frame_text(&terminal);
    assert!(
        frame.contains("waiting for decision · waiting 3s"),
        "{frame}"
    );
    assert!(frame.contains("auto-delegate in 7s"), "{frame}");
    model.keybindings.insert(
        "approval-confirm".to_owned(),
        crate::keymap::parse_chord("ctrl+y").expect("chord"),
    );
    let backend = TestBackend::new(80, 24);
    let mut terminal = ratatui::Terminal::new(backend).expect("terminal");
    terminal
        .draw(|frame| {
            draw(
                frame,
                &mut model,
                &Palette::default(),
                ColorMode::None,
                4_500,
            );
        })
        .expect("draw");
    let frame = frame_text(&terminal);
    assert!(frame.contains("ctrl+y confirm"), "{frame}");
    assert!(frame.contains("a/n decide"), "{frame}");
}

#[test]
fn shift_arrows_select_composer_text_and_ctrl_x_copies_it() {
    let mut model = Model::new("s", "/work");
    model.input = "hello".to_owned();
    model.caret = model.input.len();
    let _ = draw_terminal(&mut model, 70, 24);
    let shift_left = crossterm::event::KeyEvent::new(
        crossterm::event::KeyCode::Left,
        crossterm::event::KeyModifiers::SHIFT,
    );
    let _ = crate::keys::handle_key(&mut model, shift_left, 0);
    let _ = crate::keys::handle_key(&mut model, shift_left, 0);
    assert!(
        model.selection.is_some(),
        "Shift+Left starts a screen selection"
    );
    let ctrl_x = crossterm::event::KeyEvent::new(
        crossterm::event::KeyCode::Char('x'),
        crossterm::event::KeyModifiers::CONTROL,
    );
    assert_eq!(
        crate::keys::handle_key(&mut model, ctrl_x, 0),
        KeyAction::CopySelection("lo".to_owned())
    );
    // A plain edit clears the selection.
    let _ = crate::keys::handle_key(
        &mut model,
        crossterm::event::KeyEvent::new(
            crossterm::event::KeyCode::Char('!'),
            crossterm::event::KeyModifiers::NONE,
        ),
        0,
    );
    assert!(model.selection.is_none());
}

#[test]
fn ctrl_up_down_jump_between_user_prompts() {
    let mut model = Model::new("s", "/work");
    for index in 0..30 {
        model
            .blocks
            .push(TimelineBlock::User(format!("prompt {index}\nline")));
    }
    let _ = draw_terminal(&mut model, 60, 12);
    let bottom = model.scroll;
    assert!(bottom > 0);
    let ctrl_up = crossterm::event::KeyEvent::new(
        crossterm::event::KeyCode::Up,
        crossterm::event::KeyModifiers::CONTROL,
    );
    let _ = crate::keys::handle_key(&mut model, ctrl_up, 0);
    assert!(model.scroll < bottom, "Ctrl+Up jumps to an earlier prompt");
    let after_up = model.scroll;
    let ctrl_down = crossterm::event::KeyEvent::new(
        crossterm::event::KeyCode::Down,
        crossterm::event::KeyModifiers::CONTROL,
    );
    let _ = crate::keys::handle_key(&mut model, ctrl_down, 0);
    assert!(model.scroll >= after_up, "Ctrl+Down moves forward");
    let alt_up = crossterm::event::KeyEvent::new(
        crossterm::event::KeyCode::Up,
        crossterm::event::KeyModifiers::ALT,
    );
    assert_eq!(
        crate::keys::handle_key(&mut model, alt_up, 0),
        KeyAction::RestoreQueue,
        "Alt+Up is the queue restore gesture"
    );
}

#[test]
#[expect(
    clippy::too_many_lines,
    reason = "one test covers per-block clicks, global toggles and the toast"
)]
fn ctrl_o_toggles_all_cards_and_clicks_expand_old_blocks() {
    let mut model = Model::new("s", "/work");
    let tool = |call: &str, command: &str, result: &str| {
        TimelineBlock::Tool(crate::model::ToolCard {
            call_id: call.to_owned(),
            name: "grep".to_owned(),
            arguments: format!("{{\"pattern\":\"{command}\"}}"),
            created_ms: 0,
            started_ms: Some(0),
            finished_ms: Some(1),
            error: Some(false),
            result: Some(result.to_owned()),
            expanded: false,
        })
    };
    model
        .blocks
        .push(tool("old", "echo old", "OLD-TOOL-RESULT"));
    model
        .blocks
        .push(TimelineBlock::Assistant("between".to_owned()));
    model
        .blocks
        .push(tool("new", "echo new", "NEW-TOOL-RESULT"));
    model
        .blocks
        .push(TimelineBlock::Context(crate::model::ContextCard {
            label: "ctx".to_owned(),
            text: "CONTEXT-BODY".to_owned(),
            expanded: false,
        }));
    let frame = frame_text(&draw_terminal(&mut model, 80, 24));
    assert!(!frame.contains("OLD-TOOL-RESULT"), "{frame}");
    assert!(!frame.contains("NEW-TOOL-RESULT"), "{frame}");
    assert!(!frame.contains("CONTEXT-BODY"), "{frame}");

    // Click the OLD card (not the newest one): only that card expands.
    let first = model
        .block_hits
        .iter()
        .find(|hit| hit.block_index == 0)
        .copied()
        .expect("the old card is visible");
    let click = |rect: crate::model::CellRect| crossterm::event::MouseEvent {
        kind: MouseEventKind::Down(crossterm::event::MouseButton::Left),
        column: rect.x + 2,
        row: rect.y,
        modifiers: crossterm::event::KeyModifiers::NONE,
    };
    let release = |rect: crate::model::CellRect| crossterm::event::MouseEvent {
        kind: MouseEventKind::Up(crossterm::event::MouseButton::Left),
        column: rect.x + 2,
        row: rect.y,
        modifiers: crossterm::event::KeyModifiers::NONE,
    };
    let _ = crate::mouse::handle_mouse_outcome(&mut model, click(first.rect));
    let _ = crate::mouse::handle_mouse_outcome(&mut model, release(first.rect));
    let TimelineBlock::Tool(card) = &model.blocks[0] else {
        panic!("old tool card");
    };
    assert!(card.expanded, "clicking the old card expands it");
    let frame = frame_text(&draw_terminal(&mut model, 80, 24));
    assert!(frame.contains("OLD-TOOL-RESULT"), "{frame}");
    assert!(
        !frame.contains("NEW-TOOL-RESULT"),
        "the newest card stays collapsed: {frame}"
    );
    let second = model
        .block_hits
        .iter()
        .find(|hit| hit.block_index == 2)
        .copied()
        .expect("the new card is visible");
    let _ = crate::mouse::handle_mouse_outcome(&mut model, click(second.rect));
    let _ = crate::mouse::handle_mouse_outcome(&mut model, release(second.rect));
    let TimelineBlock::Tool(card) = &model.blocks[2] else {
        panic!("new tool card");
    };
    assert!(card.expanded);
    let frame = frame_text(&draw_terminal(&mut model, 80, 24));
    assert!(frame.contains("NEW-TOOL-RESULT"), "{frame}");

    let ctrl_o = crossterm::event::KeyEvent::new(
        crossterm::event::KeyCode::Char('o'),
        crossterm::event::KeyModifiers::CONTROL,
    );
    // Any collapsed card expands all cards (the context card was closed).
    let _ = crate::keys::handle_key(&mut model, ctrl_o, 0);
    let TimelineBlock::Context(ctx) = &model.blocks[3] else {
        panic!("context card");
    };
    assert!(ctx.expanded, "Ctrl+O expands the remaining collapsed card");
    let frame = frame_text(&draw_terminal(&mut model, 80, 24));
    assert!(frame.contains("CONTEXT-BODY"), "{frame}");
    // Every card is open now, so the next Ctrl+O collapses all of them.
    let _ = crate::keys::handle_key(&mut model, ctrl_o, 0);
    for (index, block) in model.blocks.iter().enumerate() {
        match block {
            TimelineBlock::Tool(card) => assert!(!card.expanded, "tool {index} collapses"),
            TimelineBlock::Context(card) => assert!(!card.expanded, "context collapses"),
            _ => {}
        }
    }
    // And one more Ctrl+O expands every card again with a transient toast.
    let _ = crate::keys::handle_key(&mut model, ctrl_o, 1_000);
    assert_eq!(
        model.toast_text(1_000),
        Some("Tool output: expanded"),
        "the toggle leaves a transient bottom toast"
    );
    let frame = frame_text(&draw_terminal(&mut model, 80, 24));
    assert!(frame.contains("OLD-TOOL-RESULT"), "{frame}");
    assert!(frame.contains("NEW-TOOL-RESULT"), "{frame}");
    assert!(frame.contains("CONTEXT-BODY"), "{frame}");
}

#[test]
fn hidden_reasoning_label_expands_on_click_and_renders_markdown() {
    let mut model = Model::new("s", "/work");
    model.blocks.push(TimelineBlock::Reasoning(
        "**bold** thought\n\n- item one".to_owned(),
    ));
    model.show_reasoning = false;
    let frame = frame_text(&draw_terminal(&mut model, 60, 20));
    assert!(frame.contains("Thinking..."), "{frame}");
    assert!(
        !frame.contains("bold"),
        "hidden body is not rendered: {frame}"
    );
    let hit = model
        .block_hits
        .iter()
        .find(|hit| hit.block_index == 0)
        .copied()
        .expect("the hidden reasoning block is clickable");
    let click = crossterm::event::MouseEvent {
        kind: MouseEventKind::Down(crossterm::event::MouseButton::Left),
        column: hit.rect.x + 1,
        row: hit.rect.y,
        modifiers: crossterm::event::KeyModifiers::NONE,
    };
    let release = crossterm::event::MouseEvent {
        kind: MouseEventKind::Up(crossterm::event::MouseButton::Left),
        column: hit.rect.x + 1,
        row: hit.rect.y,
        modifiers: crossterm::event::KeyModifiers::NONE,
    };
    let _ = crate::mouse::handle_mouse_outcome(&mut model, click);
    let _ = crate::mouse::handle_mouse_outcome(&mut model, release);
    assert_eq!(model.reasoning_overrides.get(&0), Some(&true));
    let frame = frame_text(&draw_terminal(&mut model, 60, 20));
    assert!(frame.contains("Reasoning"), "{frame}");
    assert!(frame.contains("bold thought"), "{frame}");
    assert!(
        !frame.contains("**bold**"),
        "thinking uses markdown rendering: {frame}"
    );
    assert!(frame.contains("item one"), "{frame}");
    let hit = model
        .block_hits
        .iter()
        .find(|hit| hit.block_index == 0)
        .copied()
        .expect("the expanded block stays clickable");
    let click = crossterm::event::MouseEvent {
        kind: MouseEventKind::Down(crossterm::event::MouseButton::Left),
        column: hit.rect.x + 1,
        row: hit.rect.y,
        modifiers: crossterm::event::KeyModifiers::NONE,
    };
    let release = crossterm::event::MouseEvent {
        kind: MouseEventKind::Up(crossterm::event::MouseButton::Left),
        column: hit.rect.x + 1,
        row: hit.rect.y,
        modifiers: crossterm::event::KeyModifiers::NONE,
    };
    let _ = crate::mouse::handle_mouse_outcome(&mut model, click);
    let _ = crate::mouse::handle_mouse_outcome(&mut model, release);
    assert_eq!(model.reasoning_overrides.get(&0), Some(&false));
    let frame = frame_text(&draw_terminal(&mut model, 60, 20));
    assert!(frame.contains("Thinking..."), "{frame}");
    assert!(!frame.contains("bold thought"), "{frame}");
}

#[test]
fn ctrl_o_toggles_per_block_reasoning_visibility() {
    let mut model = Model::new("s", "/work");
    model
        .blocks
        .push(TimelineBlock::Reasoning("hidden thought".to_owned()));
    model.show_reasoning = false;
    let frame = frame_text(&draw_terminal(&mut model, 60, 20));
    assert!(!frame.contains("hidden thought"), "{frame}");
    let ctrl_o = crossterm::event::KeyEvent::new(
        crossterm::event::KeyCode::Char('o'),
        crossterm::event::KeyModifiers::CONTROL,
    );
    let _ = crate::keys::handle_key(&mut model, ctrl_o, 0);
    let frame = frame_text(&draw_terminal(&mut model, 60, 20));
    assert!(frame.contains("hidden thought"), "{frame}");
    let _ = crate::keys::handle_key(&mut model, ctrl_o, 0);
    let frame = frame_text(&draw_terminal(&mut model, 60, 20));
    assert!(!frame.contains("hidden thought"), "{frame}");
}

#[test]
fn subagent_preview_opens_on_the_latest_rows_and_leaves_tail_on_scroll_up() {
    let mut model = Model::new("s", "/work");
    model.subagent_preview = Some(crate::model::SubagentPreview {
        heading: "Subagent".to_owned(),
        id: "child-1".to_owned(),
        title: "research".to_owned(),
        lines: (0..80).map(|index| format!("line-{index:03}")).collect(),
        scroll: 0,
        follow_tail: true,
    });
    let frame = frame_text(&draw_terminal(&mut model, 80, 24));
    assert!(frame.contains("line-079"), "{frame}");
    assert!(!frame.contains("line-000"), "{frame}");
    let bottom = model.subagent_preview.as_ref().expect("open").scroll;
    assert!(
        bottom > 0,
        "the follow viewport records its effective bottom"
    );
    assert_eq!(
        handle_key(&mut model, plain_key(crossterm::event::KeyCode::Up), 0),
        KeyAction::None
    );
    let preview = model.subagent_preview.as_ref().expect("open");
    assert!(!preview.follow_tail);
    assert_eq!(preview.scroll, bottom.saturating_sub(1));
    assert_eq!(
        handle_key(&mut model, plain_key(crossterm::event::KeyCode::End), 0),
        KeyAction::None
    );
    let preview = model.subagent_preview.as_ref().expect("open");
    assert!(preview.follow_tail);
    let frame = frame_text(&draw_terminal(&mut model, 80, 24));
    assert!(frame.contains("line-079"), "{frame}");
    let wheel_up = mouse(crossterm::event::MouseEventKind::ScrollUp, 10, 10);
    let _ = crate::mouse::handle_mouse_outcome(&mut model, wheel_up);
    let preview = model.subagent_preview.as_ref().expect("open");
    assert!(
        !preview.follow_tail,
        "a wheel-up leaves the tail-follow view"
    );
    assert_eq!(preview.scroll, bottom.saturating_sub(1));
    assert_eq!(
        handle_key(&mut model, plain_key(crossterm::event::KeyCode::End), 0),
        KeyAction::None
    );
    assert!(model.subagent_preview.as_ref().expect("open").follow_tail);
}

#[test]
fn session_preview_end_scrolls_to_the_latest_rows() {
    let mut model = Model::new("s", "/work");
    model.subagent_preview = Some(crate::model::SubagentPreview {
        heading: "Session".to_owned(),
        id: "s-2".to_owned(),
        title: "Two".to_owned(),
        lines: (0..80).map(|index| format!("line-{index:03}")).collect(),
        scroll: 0,
        follow_tail: false,
    });
    let frame = frame_text(&draw_terminal(&mut model, 80, 24));
    assert!(frame.contains("line-000"), "{frame}");
    assert_eq!(
        handle_key(&mut model, plain_key(crossterm::event::KeyCode::End), 0),
        KeyAction::None
    );
    let preview = model.subagent_preview.as_ref().expect("open");
    assert!(
        !preview.follow_tail,
        "a stored-session preview has no tail-follow"
    );
    let frame = frame_text(&draw_terminal(&mut model, 80, 24));
    assert!(frame.contains("line-079"), "{frame}");
    assert!(!frame.contains("line-000"), "{frame}");
    let bottom = model.subagent_preview.as_ref().expect("open").scroll;
    assert!(
        bottom > 0 && bottom < 1000,
        "End clamps to the tail: {bottom}"
    );
    for _ in 0..5 {
        assert_eq!(
            handle_key(&mut model, plain_key(crossterm::event::KeyCode::Down), 0),
            KeyAction::None
        );
    }
    let _ = frame_text(&draw_terminal(&mut model, 80, 24));
    assert_eq!(
        model.subagent_preview.as_ref().expect("open").scroll,
        bottom,
        "rendering clamps scroll past the bottom"
    );
    assert_eq!(
        handle_key(&mut model, plain_key(crossterm::event::KeyCode::Up), 0),
        KeyAction::None
    );
    assert_eq!(
        model.subagent_preview.as_ref().expect("open").scroll,
        bottom - 1,
        "Up moves immediately after End or overscroll"
    );
}

#[test]
fn deep_subagent_preview_follow_tail_exceeds_u16_scroll() {
    let mut model = Model::new("s", "/work");
    model.subagent_preview = Some(crate::model::SubagentPreview {
        heading: "Subagent".to_owned(),
        id: "child-1".to_owned(),
        title: "deep".to_owned(),
        lines: (0..66_000).map(|index| format!("row-{index:05}")).collect(),
        scroll: 0,
        follow_tail: true,
    });
    let _ = frame_text(&draw_terminal(&mut model, 80, 24));
    let bottom = model.subagent_preview.as_ref().expect("open").scroll;
    assert!(
        bottom > 65_535,
        "the tail position must not saturate at u16: {bottom}"
    );
    assert_eq!(
        handle_key(&mut model, plain_key(crossterm::event::KeyCode::Up), 0),
        KeyAction::None
    );
    let preview = model.subagent_preview.as_ref().expect("open");
    assert!(!preview.follow_tail);
    assert_eq!(preview.scroll, bottom - 1);
}

#[test]
fn deep_job_output_scroll_exceeds_u16() {
    let mut model = Model::new("s", "/work");
    model.job_output = Some(crate::model::JobOutputPreview::snapshot(
        "j1",
        "deep",
        (0..66_000).map(|index| format!("row-{index:05}")).collect(),
    ));
    let _ = frame_text(&draw_terminal(&mut model, 80, 24));
    let preview = model.job_output.as_ref().expect("open");
    let bottom = preview.scroll;
    assert!(
        preview.max_scroll > 65_535 && bottom == preview.max_scroll,
        "job scroll must not saturate at u16: max={} bottom={bottom}",
        preview.max_scroll
    );
    assert_eq!(
        handle_key(&mut model, plain_key(crossterm::event::KeyCode::Up), 0),
        KeyAction::None
    );
    let preview = model.job_output.as_ref().expect("open");
    assert!(!preview.follow_live);
    assert_eq!(preview.scroll, bottom - 1);
}

#[test]
fn file_plan_and_info_previews_end_then_scroll_up() {
    let mut model = Model::new("s", "/work");
    model.file_preview = Some(crate::model::FilePreview {
        path: "log.txt".to_owned(),
        lines: (0..80).map(|index| format!("line-{index:03}")).collect(),
        scroll: 0,
    });
    let _ = draw_terminal(&mut model, 80, 24);
    assert_eq!(
        handle_key(&mut model, plain_key(crossterm::event::KeyCode::End), 0),
        KeyAction::None
    );
    let _ = draw_terminal(&mut model, 80, 24);
    let bottom = model.file_preview.as_ref().expect("file preview").scroll;
    assert!(bottom > 0 && bottom < 1000, "file End clamps: {bottom}");
    assert_eq!(
        handle_key(&mut model, plain_key(crossterm::event::KeyCode::Up), 0),
        KeyAction::None
    );
    assert_eq!(
        model.file_preview.as_ref().expect("file preview").scroll,
        bottom - 1
    );
    model.file_preview = None;

    model.plan_preview = Some(crate::model::PlanPreview {
        title: "Plan".to_owned(),
        markdown: (0..80)
            .map(|index| format!("line-{index:03}"))
            .collect::<Vec<_>>()
            .join("\n"),
        scroll: 0,
    });
    let _ = draw_terminal(&mut model, 80, 24);
    assert_eq!(
        handle_key(&mut model, plain_key(crossterm::event::KeyCode::End), 0),
        KeyAction::None
    );
    let _ = draw_terminal(&mut model, 80, 24);
    let bottom = model.plan_preview.as_ref().expect("plan preview").scroll;
    assert!(bottom > 0 && bottom < 1000, "plan End clamps: {bottom}");
    assert_eq!(
        handle_key(&mut model, plain_key(crossterm::event::KeyCode::Up), 0),
        KeyAction::None
    );
    assert_eq!(
        model.plan_preview.as_ref().expect("plan preview").scroll,
        bottom - 1
    );
    model.plan_preview = None;

    model.info_panel = Some(crate::model::InfoPanel {
        title: "Info".to_owned(),
        lines: (0..80).map(|index| format!("line-{index:03}")).collect(),
        scroll: 0,
    });
    let _ = draw_terminal(&mut model, 80, 24);
    assert_eq!(
        handle_key(&mut model, plain_key(crossterm::event::KeyCode::End), 0),
        KeyAction::None
    );
    let _ = draw_terminal(&mut model, 80, 24);
    let bottom = model.info_panel.as_ref().expect("info panel").scroll;
    assert!(bottom > 0 && bottom < 1000, "info End clamps: {bottom}");
    assert_eq!(
        handle_key(&mut model, plain_key(crossterm::event::KeyCode::Up), 0),
        KeyAction::None
    );
    assert_eq!(
        model.info_panel.as_ref().expect("info panel").scroll,
        bottom - 1
    );
}
