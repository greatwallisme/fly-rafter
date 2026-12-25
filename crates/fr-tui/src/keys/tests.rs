use super::{ApprovalChoice, KeyAction, handle_key, handle_paste};
use crate::model::{ApprovalDialog, Model, QueueMode, SubagentPrompt};
use crate::paste;
use crate::picker::{Picker, PickerChoice, PickerKind, PickerRow};
use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

fn key(code: KeyCode) -> KeyEvent {
    KeyEvent::new(code, KeyModifiers::NONE)
}

fn ctrl(ch: char) -> KeyEvent {
    KeyEvent::new(KeyCode::Char(ch), KeyModifiers::CONTROL)
}

fn tree_row(
    value: &str,
    parent: Option<&str>,
    prefix: &str,
    title: &str,
    named: bool,
    fork: bool,
    subagent: bool,
) -> PickerRow {
    PickerRow::new(value, title, "now").with_tree(crate::picker::TreeMeta {
        parent: parent.map(str::to_owned),
        prefix: prefix.to_owned(),
        title: title.to_owned(),
        named,
        fork,
        subagent,
    })
}

#[test]
fn enter_submits_and_slash_lines_become_commands() {
    let mut model = Model::new("s", "/w");
    model.input = "hello".to_owned();
    model.caret = 5;
    assert_eq!(
        handle_key(&mut model, key(KeyCode::Enter), 0),
        KeyAction::Submit("hello".to_owned())
    );
    model.input = "/compact".to_owned();
    model.caret = 8;
    assert_eq!(
        handle_key(&mut model, key(KeyCode::Enter), 0),
        KeyAction::Command("/compact".to_owned())
    );
}

#[test]
fn idle_ctrl_c_arms_then_exits_and_running_ctrl_c_interrupts() {
    let mut model = Model::new("s", "/w");
    let ctrl_c = KeyEvent::new(KeyCode::Char('c'), KeyModifiers::CONTROL);
    assert_eq!(handle_key(&mut model, ctrl_c, 0), KeyAction::ArmExit);
    model.exit_armed = true;
    assert_eq!(handle_key(&mut model, ctrl_c, 0), KeyAction::Exit(0));
    model.running = true;
    assert_eq!(handle_key(&mut model, ctrl_c, 0), KeyAction::Interrupt);
}

#[test]
fn approval_y_a_n_are_single_key_decisions() {
    let mut model = Model::new("s", "/w");
    model.approval = Some(ApprovalDialog {
        tool: "bash".to_owned(),
        kind: "command".to_owned(),
        command: "cargo test".to_owned(),
        selected: 0,
        queued: 1,
        agent: "s".to_owned(),
    });
    assert_eq!(
        handle_key(&mut model, key(KeyCode::Char('a')), 0),
        KeyAction::AnswerApproval(ApprovalChoice::AllowedSession)
    );
    assert_eq!(model.allow_session, vec!["cargo test".to_owned()]);
    assert!(model.approval.is_none());
}

#[test]
fn history_restores_the_draft() {
    let mut model = Model::new("s", "/w");
    model.history = vec!["one".to_owned(), "two".to_owned()];
    model.input = "draft".to_owned();
    model.caret = 5;
    handle_key(&mut model, key(KeyCode::Up), 0);
    assert_eq!(model.input, "two");
    handle_key(&mut model, key(KeyCode::Up), 0);
    assert_eq!(model.input, "one");
    handle_key(&mut model, key(KeyCode::Down), 0);
    handle_key(&mut model, key(KeyCode::Down), 0);
    assert_eq!(model.input, "draft");
}

#[test]
fn a_plan_review_question_opens_and_scrolls_the_full_plan_overlay() {
    let mut model = Model::new("s", "/w");
    model.question = Some(crate::model::QuestionDialog {
        questions: vec![crate::model::QuestionView {
            id: "plan-review".to_owned(),
            header: Some("Plan review".to_owned()),
            question: "Approve this plan?".to_owned(),
            detail: Some("# Plan\n\nline one\nline two".to_owned()),
            options: vec![
                crate::model::QuestionOptionView {
                    label: "Approve".to_owned(),
                    description: None,
                },
                crate::model::QuestionOptionView {
                    label: "Keep planning".to_owned(),
                    description: None,
                },
            ],
            multi_select: false,
            approve: Some("Approve".to_owned()),
            plan_review: true,
        }],
        page: 0,
        cursor: 0,
        selected: vec![vec![false, false]],
        other: vec![String::new()],
        other_edit: Vec::new(),
        editing_other: false,
        review_selected: 0,
        agent: "s".to_owned(),
        call_id: None,
    });
    let ctrl_p = KeyEvent::new(KeyCode::Char('p'), KeyModifiers::CONTROL);
    assert_eq!(handle_key(&mut model, ctrl_p, 0), KeyAction::None);
    let preview = model.plan_preview.as_ref().expect("overlay opens");
    assert_eq!(preview.title, "Plan review");
    assert!(preview.markdown.contains("line two"));
    assert_eq!(
        handle_key(&mut model, key(KeyCode::Down), 0),
        KeyAction::None
    );
    assert_eq!(model.plan_preview.as_ref().expect("still open").scroll, 1);
    assert_eq!(
        handle_key(&mut model, key(KeyCode::Esc), 0),
        KeyAction::None
    );
    assert!(model.plan_preview.is_none(), "esc closes the overlay");
    assert!(
        model.question.is_some(),
        "the question survives the overlay"
    );
}

#[test]
fn the_subagent_panel_opens_interrupts_and_composes_messages() {
    let mut model = Model::new("s", "/w");
    model.subagents = vec![
        crate::model::SubagentRow {
            id: "child-1".to_owned(),
            label: Some("first".to_owned()),
            mode: "continuable".to_owned(),
            created_at: 1,
        },
        crate::model::SubagentRow {
            id: "child-2".to_owned(),
            label: Some("second".to_owned()),
            mode: "one-shot".to_owned(),
            created_at: 2,
        },
    ];
    model.subagent_panel = true;
    model.apply_subagent_start(&serde_json::json!({
        "id": "child-2",
        "parent": "s",
        "local": true,
    }));
    assert_eq!(
        handle_key(&mut model, key(KeyCode::Down), 0),
        KeyAction::None
    );
    assert_eq!(model.subagent_selected, 1);
    assert_eq!(
        handle_key(&mut model, key(KeyCode::Enter), 0),
        KeyAction::SubagentOpen("child-2".to_owned())
    );
    assert_eq!(
        handle_key(&mut model, key(KeyCode::Char('i')), 0),
        KeyAction::None,
        "the first i only arms confirmation"
    );
    assert_eq!(model.subagent_interrupt_confirm.as_deref(), Some("child-2"));
    assert_eq!(
        handle_key(&mut model, key(KeyCode::Char('i')), 0),
        KeyAction::SubagentInterrupt("child-2".to_owned())
    );
    assert!(model.subagent_interrupt_confirm.is_none());
    assert_eq!(
        handle_key(&mut model, key(KeyCode::Char('p')), 0),
        KeyAction::None
    );
    assert_eq!(
        model.subagent_prompt.as_ref().expect("composer").target,
        "child-2"
    );
    for ch in "hello".chars() {
        handle_key(&mut model, key(KeyCode::Char(ch)), 0);
    }
    assert_eq!(
        handle_key(&mut model, key(KeyCode::Enter), 0),
        KeyAction::SubagentSend {
            target: "child-2".to_owned(),
            text: "hello".to_owned(),
            mode: QueueMode::Steer,
        }
    );
    assert!(model.subagent_prompt.is_none());
    assert_eq!(
        handle_key(&mut model, key(KeyCode::Esc), 0),
        KeyAction::None
    );
    assert!(!model.subagent_panel);
}

#[test]
fn picker_ctrl_y_copies_the_selected_row_value() {
    let mut model = Model::new("s", "/work");
    model.picker = Some(crate::picker::Picker::new(
        crate::picker::PickerKind::Tree,
        "Session tree",
        vec![
            crate::picker::PickerRow::new("s-parent", "Parent *", "1s ago"),
            crate::picker::PickerRow::new("s-child", "Child", "1s ago · [fork]"),
        ],
    ));
    let ctrl_y = KeyEvent::new(KeyCode::Char('y'), KeyModifiers::CONTROL);
    assert_eq!(
        handle_key(&mut model, ctrl_y, 0),
        KeyAction::CopyPicker("s-parent".to_owned())
    );
    handle_key(&mut model, key(KeyCode::Down), 0);
    assert_eq!(
        handle_key(&mut model, ctrl_y, 0),
        KeyAction::CopyPicker("s-child".to_owned())
    );
}

#[test]
fn a_child_preview_closes_and_scrolls_without_changing_the_session() {
    let mut model = Model::new("s", "/w");
    model.subagent_preview = Some(crate::model::SubagentPreview {
        heading: "Subagent".to_owned(),
        id: "child-1".to_owned(),
        title: "first".to_owned(),
        lines: (0..30).map(|index| format!("line {index}")).collect(),
        scroll: 0,
        follow_tail: false,
    });
    assert_eq!(
        handle_key(&mut model, key(KeyCode::Down), 0),
        KeyAction::None
    );
    assert_eq!(model.subagent_preview.as_ref().expect("open").scroll, 1);
    assert_eq!(
        handle_key(&mut model, key(KeyCode::PageDown), 0),
        KeyAction::None
    );
    assert_eq!(model.subagent_preview.as_ref().expect("open").scroll, 11);
    assert_eq!(
        handle_key(&mut model, key(KeyCode::Esc), 0),
        KeyAction::None
    );
    assert!(model.subagent_preview.is_none());
    assert_eq!(model.session_id, "s");
}

#[test]
fn the_jobs_panel_opens_output_and_kills_without_the_input_line() {
    let mut model = Model::new("s", "/w");
    model.jobs = vec![
        crate::model::JobRow {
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
        crate::model::JobRow {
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
    model.job_panel = true;
    assert_eq!(
        handle_key(&mut model, key(KeyCode::Down), 0),
        KeyAction::None
    );
    assert_eq!(model.job_selected, 1);
    assert_eq!(
        handle_key(&mut model, key(KeyCode::Enter), 0),
        KeyAction::JobShow("bash-2".to_owned())
    );
    assert_eq!(
        handle_key(&mut model, key(KeyCode::Char('k')), 0),
        KeyAction::None,
        "settled rows only report the already-finished notice"
    );
    assert_eq!(
        handle_key(&mut model, key(KeyCode::Char('d')), 0),
        KeyAction::JobRemove("bash-2".to_owned())
    );
    assert_eq!(
        handle_key(&mut model, key(KeyCode::Esc), 0),
        KeyAction::None
    );
    assert!(!model.job_panel);
    model.job_output = Some(crate::model::JobOutputPreview::snapshot(
        "bash-2",
        "test",
        (0..30).map(|index| format!("line {index}")).collect(),
    ));
    assert_eq!(handle_key(&mut model, key(KeyCode::Up), 0), KeyAction::None);
    assert_eq!(
        handle_key(&mut model, key(KeyCode::PageDown), 0),
        KeyAction::None
    );
    assert_eq!(model.job_output.as_ref().expect("open").scroll, 10);
    assert_eq!(
        handle_key(&mut model, key(KeyCode::Esc), 0),
        KeyAction::None
    );
    assert!(model.job_output.is_none());
}

#[test]
fn a_file_preview_scrolls_and_closes() {
    let mut model = Model::new("s", "/w");
    model.file_preview = Some(crate::model::FilePreview {
        path: "/w/README.md".to_owned(),
        lines: (0..30).map(|index| format!("line {index}")).collect(),
        scroll: 0,
    });
    assert_eq!(
        handle_key(&mut model, key(KeyCode::PageDown), 0),
        KeyAction::None
    );
    assert_eq!(model.file_preview.as_ref().expect("open").scroll, 10);
    assert_eq!(
        handle_key(&mut model, key(KeyCode::Esc), 0),
        KeyAction::None
    );
    assert!(model.file_preview.is_none());
}

#[test]
fn paste_routes_to_the_focused_input_and_normalizes_newlines() {
    let mut model = Model::new("s", "/work");
    model.input = "keep".to_owned();
    model.caret = 4;

    model.subagent_panel = true;
    model.subagent_prompt = Some(SubagentPrompt {
        target: "child".to_owned(),
        text: String::new(),
    });
    handle_paste(&mut model, "one\r\ntwo\rthree", 0);
    assert_eq!(model.input, "keep", "the hidden editor is untouched");
    assert_eq!(
        model.subagent_prompt.as_ref().expect("prompt").text,
        "one\ntwo\nthree"
    );
    model.subagent_prompt = None;
    model.subagent_panel = false;

    model.info_panel = Some(crate::model::InfoPanel {
        title: "Info".to_owned(),
        lines: vec!["row".to_owned()],
        scroll: 0,
    });
    handle_paste(&mut model, "ignored", 0);
    assert_eq!(model.input, "keep", "read-only overlays swallow paste");
    model.info_panel = None;

    model.secret_prompt = Some(crate::model::SecretPrompt {
        reference: "ref".to_owned(),
        value: String::new(),
    });
    handle_paste(&mut model, "sec\r\nret", 0);
    assert_eq!(
        model.secret_prompt.as_ref().expect("secret").value,
        "sec\nret"
    );
    assert_eq!(model.input, "keep");
    model.secret_prompt = None;

    model.question = Some(crate::model::QuestionDialog {
        questions: vec![crate::model::QuestionView {
            id: "q1".to_owned(),
            header: None,
            question: "Q".to_owned(),
            detail: None,
            options: vec![crate::model::QuestionOptionView {
                label: "A".to_owned(),
                description: None,
            }],
            multi_select: false,
            approve: None,
            plan_review: false,
        }],
        page: 0,
        cursor: 1,
        selected: vec![vec![false]],
        other: vec![String::new()],
        other_edit: Vec::new(),
        editing_other: true,
        review_selected: 0,
        agent: "s".to_owned(),
        call_id: None,
    });
    handle_paste(&mut model, "free\r\ntext", 0);
    assert_eq!(
        model.question.as_ref().expect("question").other[0],
        "free\ntext"
    );
    assert_eq!(model.input, "keep");
    if let Some(question) = model.question.as_mut() {
        question.editing_other = false;
    }
    handle_paste(&mut model, "not the other field", 0);
    assert_eq!(
        model.question.as_ref().expect("question").other[0],
        "free\ntext"
    );
    assert_eq!(model.input, "keep");
    model.question = None;

    model.plan_preview = Some(crate::model::PlanPreview {
        title: "Plan".to_owned(),
        markdown: "# plan".to_owned(),
        scroll: 0,
    });
    handle_paste(&mut model, "ignored too", 0);
    assert_eq!(model.input, "keep");
    model.plan_preview = None;

    model.input = "ac".to_owned();
    model.caret = 1;
    handle_paste(&mut model, "b\r\nd", 0);
    assert_eq!(model.input, "ab\ndc");
    assert_eq!(model.caret, 4);
}

#[test]
fn shift_enter_inserts_a_newline_instead_of_submitting() {
    let mut model = Model::new("s", "/work");
    model.input = "line".to_owned();
    model.caret = 4;
    let shift_enter = KeyEvent::new(KeyCode::Enter, KeyModifiers::SHIFT);
    assert_eq!(handle_key(&mut model, shift_enter, 0), KeyAction::None);
    assert_eq!(model.input, "line\n");
}

#[test]
fn vertical_moves_track_visual_rows_with_a_sticky_column() {
    let mut model = Model::new("s", "/work");
    model.input_width = 10;
    model.input = "abcdefghij\nklmnopqrst".to_owned();
    model.caret = 2;
    assert_eq!(
        handle_key(&mut model, key(KeyCode::Down), 0),
        KeyAction::None
    );
    assert_eq!(model.caret, 10, "clamped on the short wrapped row");
    assert_eq!(
        handle_key(&mut model, key(KeyCode::Down), 0),
        KeyAction::None
    );
    assert_eq!(model.caret, 13, "the preferred column is restored");
    assert_eq!(handle_key(&mut model, key(KeyCode::Up), 0), KeyAction::None);
    assert_eq!(model.caret, 10);
    assert_eq!(handle_key(&mut model, key(KeyCode::Up), 0), KeyAction::None);
    assert_eq!(model.caret, 2);
    // A fresh horizontal move drops the sticky column.
    handle_key(&mut model, key(KeyCode::Right), 0);
    assert_eq!(model.preferred_visual_col, None);
    assert_eq!(
        handle_key(&mut model, key(KeyCode::Down), 0),
        KeyAction::None
    );
    assert_eq!(
        model.caret, 10,
        "row 1 with target column 3 clamps to its end"
    );
}

#[test]
fn up_and_down_only_switch_history_at_the_visual_edges() {
    let mut model = Model::new("s", "/work");
    model.input_width = 10;
    model.input = "abcdefghij".to_owned();
    model.caret = 2;
    model.history = vec!["old".to_owned()];
    // Row 1 exists below, so Down moves the caret instead of history.
    assert_eq!(
        handle_key(&mut model, key(KeyCode::Down), 0),
        KeyAction::None
    );
    assert_eq!(model.input, "abcdefghij");
    // Back on the first row, Up switches to history.
    handle_key(&mut model, key(KeyCode::Up), 0);
    handle_key(&mut model, key(KeyCode::Up), 0);
    assert_eq!(model.input, "old");
}

#[test]
fn home_and_end_use_the_visual_row() {
    let mut model = Model::new("s", "/work");
    model.input_width = 10;
    model.input = "0123456789".to_owned();
    model.caret = 10;
    handle_key(&mut model, key(KeyCode::Home), 0);
    assert_eq!(model.caret, 9, "start of the second visual row");
    handle_key(&mut model, key(KeyCode::End), 0);
    assert_eq!(model.caret, 10);
    handle_key(&mut model, ctrl('a'), 0);
    assert_eq!(model.caret, 9);
    handle_key(&mut model, ctrl('e'), 0);
    assert_eq!(model.caret, 10);
    // Ctrl+Home/Ctrl+End belong to the transcript viewport (pi
    // `tui.altScreen.top/bottom`); caret buffer edges stay Ctrl+A/E.
}

#[test]
fn left_right_and_delete_use_grapheme_boundaries() {
    let mut model = Model::new("s", "/work");
    // "a" + combining acute is one grapheme; the flag is one grapheme.
    model.input = "a\u{301}x🇨🇳y".to_owned();
    model.caret = 0;
    handle_key(&mut model, key(KeyCode::Right), 0);
    assert_eq!(model.caret, 3, "a + combining acute");
    handle_key(&mut model, key(KeyCode::Right), 0);
    assert_eq!(model.caret, 4);
    handle_key(&mut model, key(KeyCode::Right), 0);
    assert_eq!(model.caret, 12, "the flag is one grapheme");
    handle_key(&mut model, key(KeyCode::Left), 0);
    assert_eq!(model.caret, 4);
    handle_key(&mut model, key(KeyCode::Left), 0);
    assert_eq!(model.caret, 3);
    handle_key(&mut model, key(KeyCode::Backspace), 0);
    assert_eq!(model.input, "x🇨🇳y");
    model.caret = 1;
    handle_key(&mut model, key(KeyCode::Delete), 0);
    assert_eq!(model.input, "xy");
}

#[test]
fn word_moves_kills_yank_and_yank_pop() {
    let mut model = Model::new("s", "/work");
    model.input = "hello world foo".to_owned();
    model.caret = model.input.len();
    let alt_left = KeyEvent::new(KeyCode::Left, KeyModifiers::ALT);
    let alt_right = KeyEvent::new(KeyCode::Right, KeyModifiers::ALT);
    let ctrl_left = KeyEvent::new(KeyCode::Left, KeyModifiers::CONTROL);
    handle_key(&mut model, alt_left, 0);
    assert_eq!(model.caret, 12);
    handle_key(&mut model, ctrl_left, 0);
    assert_eq!(model.caret, 6);
    handle_key(&mut model, alt_right, 0);
    assert_eq!(model.caret, 11);
    handle_key(&mut model, ctrl('w'), 0);
    assert_eq!(model.input, "hello  foo");
    handle_key(&mut model, ctrl('y'), 0);
    assert_eq!(model.input, "hello world foo");

    let mut pop = Model::new("s", "/work");
    pop.input = "aaa bbb ccc".to_owned();
    pop.caret = pop.input.len();
    handle_key(&mut pop, ctrl('w'), 0);
    assert_eq!(pop.input, "aaa bbb ");
    pop.caret = 0;
    handle_key(&mut pop, key(KeyCode::End), 0);
    // Home/End reset state, so the second kill is a fresh ring entry.
    pop.caret = pop.input.len();
    handle_key(&mut pop, ctrl('w'), 0);
    assert_eq!(pop.input, "aaa ");
    assert_eq!(pop.caret, 4);
    handle_key(&mut pop, ctrl('y'), 0);
    assert_eq!(pop.input, "aaa bbb ");
    let alt_y = KeyEvent::new(KeyCode::Char('y'), KeyModifiers::ALT);
    handle_key(&mut pop, alt_y, 0);
    assert_eq!(pop.input, "aaa ccc");

    let mut end = Model::new("s", "/work");
    end.input = "first line\nsecond line".to_owned();
    end.caret = 6;
    handle_key(&mut end, ctrl('k'), 0);
    assert_eq!(end.input, "first \nsecond line");
    handle_key(&mut end, ctrl('y'), 0);
    assert_eq!(end.input, "first line\nsecond line");
}

#[test]
fn undo_coalesces_words_and_redo_restores_them() {
    let mut model = Model::new("s", "/work");
    for ch in "abc".chars() {
        handle_key(&mut model, key(KeyCode::Char(ch)), 0);
    }
    assert_eq!(model.input, "abc");
    let ctrl_minus = KeyEvent::new(KeyCode::Char('-'), KeyModifiers::CONTROL);
    handle_key(&mut model, ctrl_minus, 0);
    assert_eq!(model.input, "", "the whole word is one undo unit");
    let mut redo = KeyEvent::new(KeyCode::Char('z'), KeyModifiers::CONTROL);
    redo.modifiers.insert(KeyModifiers::SHIFT);
    handle_key(&mut model, redo, 0);
    assert_eq!(model.input, "abc");
    for ch in " d".chars() {
        handle_key(&mut model, key(KeyCode::Char(ch)), 0);
    }
    assert_eq!(model.input, "abc d");
    handle_key(&mut model, ctrl_minus, 0);
    assert_eq!(
        model.input, "abc",
        "space and the following word undo together"
    );
    handle_key(&mut model, key(KeyCode::Backspace), 0);
    assert_eq!(model.input, "ab");
    handle_key(&mut model, ctrl_minus, 0);
    assert_eq!(model.input, "abc", "undo restores a deletion");
}

#[test]
fn ctrl_plus_bracket_jumps_to_the_typed_character() {
    let mut model = Model::new("s", "/work");
    model.input = "abcabc".to_owned();
    model.caret = 0;
    let ctrl_close = KeyEvent::new(KeyCode::Char(']'), KeyModifiers::CONTROL);
    handle_key(&mut model, ctrl_close, 0);
    assert_eq!(model.caret, 0);
    handle_key(&mut model, key(KeyCode::Char('b')), 0);
    assert_eq!(model.caret, 1);
    handle_key(&mut model, ctrl_close, 0);
    handle_key(&mut model, key(KeyCode::Char('b')), 0);
    assert_eq!(model.caret, 4);
    let mut backward = ctrl_close;
    backward.modifiers = KeyModifiers::CONTROL | KeyModifiers::ALT;
    model.caret = 5;
    handle_key(&mut model, backward, 0);
    handle_key(&mut model, key(KeyCode::Char('a')), 0);
    assert_eq!(model.caret, 3);
}

#[test]
fn secret_prompt_edits_at_its_caret_and_clears_on_submit() {
    let mut model = Model::new("s", "/work");
    model.secret_prompt = Some(crate::model::SecretPrompt {
        reference: "openai".to_owned(),
        value: "abc".to_owned(),
    });
    handle_key(&mut model, key(KeyCode::Left), 0);
    handle_key(&mut model, key(KeyCode::Char('X')), 0);
    assert_eq!(model.secret_prompt.as_ref().expect("secret").value, "abXc");
    handle_key(&mut model, key(KeyCode::Delete), 0);
    assert_eq!(model.secret_prompt.as_ref().expect("secret").value, "abX");
    handle_key(&mut model, key(KeyCode::Home), 0);
    handle_key(&mut model, key(KeyCode::Char('Z')), 0);
    assert_eq!(model.secret_prompt.as_ref().expect("secret").value, "ZabX");
    handle_key(&mut model, key(KeyCode::Backspace), 0);
    assert_eq!(model.secret_prompt.as_ref().expect("secret").value, "abX");
    handle_key(&mut model, ctrl('u'), 0);
    assert_eq!(model.secret_prompt.as_ref().expect("secret").value, "");
    let action = handle_key(&mut model, key(KeyCode::Enter), 0);
    assert!(matches!(action, KeyAction::SecretSubmit { value, .. } if value.is_empty()));
    assert!(model.secret_prompt.is_none());
    assert_eq!(model.secret_caret, None);
}

#[test]
fn subagent_prompt_edits_at_its_caret_with_multiline_input() {
    let mut model = Model::new("s", "/work");
    model.subagent_panel = true;
    model.subagent_prompt = Some(SubagentPrompt {
        target: "child".to_owned(),
        text: "hello".to_owned(),
    });
    handle_key(&mut model, key(KeyCode::Home), 0);
    handle_key(&mut model, key(KeyCode::Char('X')), 0);
    assert_eq!(
        model.subagent_prompt.as_ref().expect("prompt").text,
        "Xhello"
    );
    handle_key(&mut model, key(KeyCode::End), 0);
    let shift_enter = KeyEvent::new(KeyCode::Enter, KeyModifiers::SHIFT);
    handle_key(&mut model, shift_enter, 0);
    assert_eq!(
        model.subagent_prompt.as_ref().expect("prompt").text,
        "Xhello\n"
    );
    handle_key(&mut model, key(KeyCode::Backspace), 0);
    handle_key(&mut model, key(KeyCode::Left), 0);
    handle_key(&mut model, key(KeyCode::Delete), 0);
    assert_eq!(
        model.subagent_prompt.as_ref().expect("prompt").text,
        "Xhell"
    );
    let action = handle_key(&mut model, key(KeyCode::Enter), 0);
    assert_eq!(
        action,
        KeyAction::SubagentSend {
            target: "child".to_owned(),
            text: "Xhell".to_owned(),
            mode: QueueMode::Steer,
        }
    );
    assert!(model.subagent_prompt.is_none());
    assert_eq!(model.subagent_prompt_caret, None);
}

#[test]
fn approval_page_keys_scroll_the_command_preview() {
    let mut model = Model::new("s", "/work");
    model.approval = Some(ApprovalDialog {
        tool: "bash".to_owned(),
        kind: "command".to_owned(),
        command: (1..=30)
            .map(|index| format!("cmd-{index}"))
            .collect::<Vec<_>>()
            .join("\n"),
        selected: 0,
        queued: 1,
        agent: "s".to_owned(),
    });
    assert_eq!(
        handle_key(&mut model, key(KeyCode::PageUp), 0),
        KeyAction::None
    );
    assert_eq!(model.approval_scroll, 10);
    assert_eq!(
        handle_key(&mut model, key(KeyCode::PageDown), 0),
        KeyAction::None
    );
    assert_eq!(model.approval_scroll, 0);
    handle_key(&mut model, key(KeyCode::PageDown), 0);
    assert_eq!(model.approval_scroll, 0, "never underflows at the tail");
}

#[test]
fn ctrl_v_in_the_resume_picker_requests_a_preview_and_keeps_the_picker() {
    let mut model = Model::new("s", "/w");
    model.open_picker(Picker::new(
        PickerKind::Resume,
        "Resume",
        vec![PickerRow::new("session-1", "One", "2m ago")],
    ));
    let ctrl_v = KeyEvent::new(KeyCode::Char('v'), KeyModifiers::CONTROL);
    assert_eq!(
        handle_key(&mut model, ctrl_v, 0),
        KeyAction::PickerPreview(PickerChoice {
            kind: PickerKind::Resume,
            value: "session-1".to_owned(),
            target: None,
        })
    );
    assert!(model.picker.is_some(), "preview leaves the picker open");

    let mut tree = Model::new("s", "/w");
    tree.open_picker(Picker::new(
        PickerKind::Tree,
        "Session tree",
        vec![PickerRow::new("session-2", "Two", "2m ago")],
    ));
    assert_eq!(
        handle_key(&mut tree, ctrl_v, 0),
        KeyAction::PickerPreview(PickerChoice {
            kind: PickerKind::Tree,
            value: "session-2".to_owned(),
            target: None,
        })
    );
    assert!(tree.picker.is_some(), "tree preview keeps the picker open");

    let mut other = Model::new("s", "/w");
    other.open_picker(Picker::new(
        PickerKind::Model,
        "Models",
        vec![PickerRow::new("p/m", "Model", "")],
    ));
    assert_eq!(handle_key(&mut other, ctrl_v, 0), KeyAction::None);
}
#[test]
fn large_paste_folds_into_an_atomic_marker_and_expands_on_submit() {
    let mut model = Model::new("s", "/work");
    let large = (1..=12)
        .map(|index| format!("line {index}"))
        .collect::<Vec<_>>()
        .join("\n");
    handle_paste(&mut model, &large, 0);
    let marker = paste::marker_text(1, &large);
    assert_eq!(model.input, marker);
    assert_eq!(model.caret, marker.len());
    assert_eq!(model.pastes.len(), 1);
    assert_eq!(
        handle_key(&mut model, key(KeyCode::Enter), 0),
        KeyAction::Submit(large)
    );

    let mut small = Model::new("s", "/work");
    handle_paste(&mut small, "one\r\ntwo", 0);
    assert_eq!(small.input, "one\ntwo");
    assert!(small.pastes.is_empty(), "short pastes stay inline");
}

#[test]
fn paste_marker_moves_and_deletes_as_one_atom() {
    let mut model = Model::new("s", "/work");
    let large = (1..=12)
        .map(|index| format!("line {index}"))
        .collect::<Vec<_>>()
        .join("\n");
    handle_paste(&mut model, &large, 0);
    let marker = paste::marker_text(1, &large);
    handle_key(&mut model, key(KeyCode::Left), 0);
    assert_eq!(model.caret, 0, "left jumps over the whole marker");
    handle_key(&mut model, key(KeyCode::Right), 0);
    assert_eq!(model.caret, marker.len());
    handle_key(&mut model, key(KeyCode::Left), 0);
    handle_key(&mut model, key(KeyCode::Delete), 0);
    assert_eq!(model.input, "");
    let ctrl_minus = KeyEvent::new(KeyCode::Char('-'), KeyModifiers::CONTROL);
    handle_key(&mut model, ctrl_minus, 0);
    assert_eq!(model.input, marker, "undo restores the marker");
    assert_eq!(model.pastes.len(), 1, "undo restores the paste registry");
    model.caret = model.input.len();
    assert_eq!(
        handle_key(&mut model, key(KeyCode::Enter), 0),
        KeyAction::Submit(large)
    );
}

#[test]
fn history_navigation_restores_draft_caret_and_paste_state() {
    let mut model = Model::new("s", "/work");
    model.history = vec!["older".to_owned()];
    let large = (1..=12)
        .map(|index| format!("line {index}"))
        .collect::<Vec<_>>()
        .join("\n");
    model.input = "draft ".to_owned();
    model.caret = 6;
    handle_paste(&mut model, &large, 0);
    let marker = paste::marker_text(1, &large);
    let full = format!("draft {marker}");
    assert_eq!(model.input, full);
    model.caret = 6;
    handle_key(&mut model, key(KeyCode::Up), 0);
    assert_eq!(model.input, "older");
    assert_eq!(model.pastes.len(), 0);
    handle_key(&mut model, key(KeyCode::Down), 0);
    assert_eq!(model.input, full);
    assert_eq!(model.caret, 6, "the draft caret is restored");
    assert_eq!(
        model.pastes.len(),
        1,
        "the draft paste registry is restored"
    );
    let ctrl_minus = KeyEvent::new(KeyCode::Char('-'), KeyModifiers::CONTROL);
    handle_key(&mut model, ctrl_minus, 0);
    assert_eq!(model.input, "older", "history switching is undoable");
}

#[test]
fn picker_filter_edits_at_the_caret_and_accepts_paste() {
    let mut model = Model::new("s", "/work");
    model.input = "keep".to_owned();
    model.caret = 4;
    model.open_picker(Picker::new(
        PickerKind::Resume,
        "Resume",
        vec![PickerRow::new("s-1", "abc", "")],
    ));
    for character in "ac".chars() {
        handle_key(&mut model, key(KeyCode::Char(character)), 0);
    }
    handle_key(&mut model, key(KeyCode::Left), 0);
    handle_key(&mut model, key(KeyCode::Char('b')), 0);
    let picker = model.picker.as_ref().expect("picker");
    assert_eq!(picker.filter, "abc");
    assert_eq!(picker.filter_caret(), 2);
    assert_eq!(picker.rows.len(), 1);
    handle_key(&mut model, key(KeyCode::Delete), 0);
    handle_paste(&mut model, "XY", 0);
    let picker = model.picker.as_ref().expect("picker");
    assert_eq!(picker.filter, "abXY");
    assert_eq!(picker.filter_caret(), 4);
    assert_eq!(picker.rows.len(), 0);
    handle_key(&mut model, key(KeyCode::Home), 0);
    handle_key(&mut model, key(KeyCode::Delete), 0);
    handle_key(&mut model, key(KeyCode::Char('z')), 0);
    let picker = model.picker.as_ref().expect("picker");
    assert_eq!(picker.filter, "zbXY");
    assert_eq!(model.input, "keep", "the hidden editor is untouched");
}
#[test]
fn terminal_overlay_forwards_paste_and_keys_while_shift_scrolls() {
    let mut model = Model::new("s", "/work");
    model.input = "keep".to_owned();
    model.caret = 4;
    model.terminal = Some(
        crate::terminal_view::TerminalView::from_open(
            "term-1",
            &serde_json::json!({"stream":{"streamId":"s-1","open":{
                "sequence":1,"screen":"","writable":true
            }}}),
        )
        .expect("view"),
    );
    assert_eq!(
        handle_paste(&mut model, "ls\r\n", 0),
        KeyAction::TerminalSend("ls\n".to_owned())
    );
    assert_eq!(
        model.input, "keep",
        "terminal paste never touches the editor"
    );
    assert_eq!(
        handle_key(&mut model, key(KeyCode::Up), 0),
        KeyAction::TerminalSend("\u{1b}[A".to_owned())
    );
    assert_eq!(
        handle_key(&mut model, key(KeyCode::PageUp), 0),
        KeyAction::TerminalSend("\u{1b}[5~".to_owned())
    );
    let shift_up = KeyEvent::new(KeyCode::Up, KeyModifiers::SHIFT);
    assert_eq!(handle_key(&mut model, shift_up, 0), KeyAction::None);
    assert_eq!(
        model.terminal.as_ref().expect("terminal").scroll,
        1,
        "shift+up scrolls the local view back"
    );
    let ctrl_x = KeyEvent::new(KeyCode::Char('x'), KeyModifiers::CONTROL);
    assert_eq!(
        handle_key(&mut model, ctrl_x, 0),
        KeyAction::TerminalSend("\u{18}".to_owned())
    );
}
#[test]
fn completion_pages_navigate_and_path_tokens_apply() {
    let mut model = Model::new("s", "/work");
    model.input = "/".to_owned();
    model.caret = 1;
    model.refresh_completion(0);
    let _ = model.poll_completion(120).expect("query due");
    let items = (0..10)
        .map(|index| crate::complete::CompletionItem {
            label: format!("/cmd{index}"),
            description: String::new(),
        })
        .collect();
    model.set_completion(items);
    handle_key(&mut model, key(KeyCode::PageDown), 0);
    assert_eq!(
        model.completion.as_ref().expect("menu").selected,
        5,
        "PageDown moves one configured page (default 5 rows)"
    );
    handle_key(&mut model, key(KeyCode::PageUp), 0);
    assert_eq!(model.completion.as_ref().expect("menu").selected, 0);
    model.autocomplete_max_visible = 4;
    handle_key(&mut model, key(KeyCode::PageDown), 0);
    assert_eq!(
        model.completion.as_ref().expect("menu").selected,
        4,
        "PageDown follows the configured visible-row count"
    );
    model.autocomplete_max_visible = 5;

    let mut path = Model::new("s", "/work");
    path.input = "./".to_owned();
    path.caret = 2;
    path.refresh_completion(0);
    let query = path.poll_completion(120).expect("path query due");
    assert_eq!(query.kind, crate::model::CompletionKind::Path);
    assert_eq!((query.start, query.end), (0, 2));
    path.set_completion(vec![crate::complete::CompletionItem {
        label: "./src/".to_owned(),
        description: String::new(),
    }]);
    handle_key(&mut path, key(KeyCode::Tab), 0);
    assert_eq!(path.input, "./src/", "a directory keeps the trailing slash");

    path.input = "./src/ma".to_owned();
    path.caret = path.input.len();
    path.refresh_completion(200);
    let _ = path.poll_completion(320).expect("path query due");
    path.set_completion(vec![crate::complete::CompletionItem {
        label: "./src/main.rs".to_owned(),
        description: String::new(),
    }]);
    handle_key(&mut path, key(KeyCode::Tab), 0);
    assert_eq!(path.input, "./src/main.rs ");
}
#[test]
fn backslash_enter_continues_at_the_caret_in_the_middle_of_a_line() {
    let mut model = Model::new("s", "/work");
    model.input = "ab\\cd".to_owned();
    model.caret = 3;
    assert_eq!(
        handle_key(&mut model, key(KeyCode::Enter), 0),
        KeyAction::None
    );
    assert_eq!(model.input, "ab\ncd");
    assert_eq!(model.caret, 3);
}
#[test]
fn idle_ctrl_c_and_esc_clear_a_draft_and_ctrl_d_exits_when_empty() {
    let ctrl_c = KeyEvent::new(KeyCode::Char('c'), KeyModifiers::CONTROL);
    let mut model = Model::new("s", "/work");
    model.input = "draft".to_owned();
    model.caret = 5;
    assert_eq!(handle_key(&mut model, ctrl_c, 0), KeyAction::None);
    assert_eq!(model.input, "", "idle Ctrl+C clears the draft first");
    assert!(!model.exit_armed);
    assert_eq!(handle_key(&mut model, ctrl_c, 0), KeyAction::ArmExit);
    let ctrl_d = KeyEvent::new(KeyCode::Char('d'), KeyModifiers::CONTROL);
    assert_eq!(handle_key(&mut model, ctrl_d, 0), KeyAction::Exit(0));

    model.input = "draft".to_owned();
    model.caret = 5;
    assert_eq!(
        handle_key(&mut model, key(KeyCode::Esc), 0),
        KeyAction::None
    );
    assert_eq!(model.input, "", "idle Esc clears a non-empty draft");
}

#[test]
fn secret_prompt_reveal_toggles_and_resets_on_submit() {
    let mut model = Model::new("s", "/work");
    model.secret_prompt = Some(crate::model::SecretPrompt {
        reference: "ref".to_owned(),
        value: "hunter2".to_owned(),
    });
    assert!(!model.secret_reveal);
    let ctrl_r = KeyEvent::new(KeyCode::Char('r'), KeyModifiers::CONTROL);
    assert_eq!(handle_key(&mut model, ctrl_r, 0), KeyAction::None);
    assert!(model.secret_reveal);
    assert_eq!(handle_key(&mut model, ctrl_r, 0), KeyAction::None);
    assert!(!model.secret_reveal);
    assert_eq!(
        handle_key(&mut model, key(KeyCode::Enter), 0),
        KeyAction::SecretSubmit {
            reference: "ref".to_owned(),
            value: "hunter2".to_owned(),
        }
    );
    assert!(!model.secret_reveal);
}
#[test]
fn search_overlay_edits_query_and_selects_matches() {
    let mut model = Model::new("s", "/work");
    model
        .blocks
        .push(crate::model::Block::User("needle one".to_owned()));
    model
        .blocks
        .push(crate::model::Block::Assistant("other needle".to_owned()));
    let open = KeyEvent::new(
        KeyCode::Char('f'),
        KeyModifiers::CONTROL | KeyModifiers::SHIFT,
    );
    assert_eq!(handle_key(&mut model, open, 0), KeyAction::None);
    assert!(model.search.is_some());
    for ch in "needle".chars() {
        handle_key(&mut model, key(KeyCode::Char(ch)), 0);
    }
    assert_eq!(model.search.as_ref().expect("search").matches.len(), 2);
    handle_key(&mut model, key(KeyCode::Down), 0);
    assert_eq!(model.search.as_ref().expect("search").selected, 1);
    handle_key(&mut model, key(KeyCode::Backspace), 0);
    assert_eq!(
        model.search.as_ref().expect("search").query,
        "needl",
        "backspace edits the query at the caret"
    );
    handle_paste(&mut model, "e", 0);
    assert_eq!(model.search.as_ref().expect("search").query, "needle");
    handle_key(&mut model, key(KeyCode::Enter), 0);
    assert!(
        model.search.is_some(),
        "Enter advances and keeps search open"
    );
    assert_eq!(model.search.as_ref().expect("search").selected, 1);
    let shift_enter = KeyEvent::new(KeyCode::Enter, KeyModifiers::SHIFT);
    handle_key(&mut model, shift_enter, 0);
    assert_eq!(model.search.as_ref().expect("search").selected, 0);
    let ctrl_g = KeyEvent::new(KeyCode::Char('g'), KeyModifiers::CONTROL);
    handle_key(&mut model, ctrl_g, 0);
    assert_eq!(
        model.search.as_ref().expect("search").selected,
        1,
        "Ctrl+G selects the next match"
    );
    handle_key(&mut model, key(KeyCode::Esc), 0);
    assert!(model.search.is_none(), "Esc closes search");
    assert_eq!(
        model.last_search,
        Some(("needle".to_owned(), 1)),
        "the closed search remembers its query and position"
    );
    let f3 = KeyEvent::new(KeyCode::F(3), KeyModifiers::NONE);
    assert_eq!(handle_key(&mut model, f3, 0), KeyAction::None);
    assert!(model.search.is_some(), "F3 reopens the last search");
    assert_eq!(
        model.search.as_ref().expect("search").selected,
        0,
        "F3 continues to the next match after closing (wrapping)"
    );
    let shift_f3 = KeyEvent::new(KeyCode::F(3), KeyModifiers::SHIFT);
    handle_key(&mut model, shift_f3, 0);
    assert_eq!(model.search.as_ref().expect("search").selected, 1);
}
#[test]
fn external_editor_and_copy_assistant_actions() {
    let mut model = Model::new("s", "/work");
    model.input = "draft text".to_owned();
    model.caret = model.input.len();
    let ctrl_g = KeyEvent::new(KeyCode::Char('g'), KeyModifiers::CONTROL);
    assert_eq!(
        handle_key(&mut model, ctrl_g, 0),
        KeyAction::EditExternal("draft text".to_owned())
    );
    let ctrl_x = KeyEvent::new(KeyCode::Char('x'), KeyModifiers::CONTROL);
    assert_eq!(handle_key(&mut model, ctrl_x, 0), KeyAction::None);
    model
        .blocks
        .push(crate::model::Block::Assistant("first answer".to_owned()));
    model
        .blocks
        .push(crate::model::Block::Assistant("last answer".to_owned()));
    assert_eq!(
        handle_key(&mut model, ctrl_x, 0),
        KeyAction::CopyText("last answer".to_owned())
    );
}
#[test]
fn question_other_editor_supports_caret_movement_delete_undo_and_paste() {
    let mut model = Model::new("s", "/work");
    let dialog = crate::model::QuestionDialog {
        questions: vec![crate::model::QuestionView {
            id: "q1".to_owned(),
            header: None,
            question: "Q".to_owned(),
            detail: None,
            options: vec![crate::model::QuestionOptionView {
                label: "A".to_owned(),
                description: None,
            }],
            multi_select: false,
            approve: None,
            plan_review: false,
        }],
        page: 0,
        cursor: 1,
        selected: vec![vec![false]],
        other: vec!["alpha beta".to_owned()],
        other_edit: vec![crate::model::QuestionOtherEdit {
            caret: Some(5),
            ..crate::model::QuestionOtherEdit::default()
        }],
        editing_other: true,
        review_selected: 0,
        agent: "s".to_owned(),
        call_id: None,
    };
    model.question = Some(dialog);
    // Ctrl+W deletes the word before the caret.
    assert_eq!(handle_key(&mut model, ctrl('w'), 0), KeyAction::None);
    assert_eq!(model.question.as_ref().expect("q").other[0], " beta");
    // Typing a word coalesces into one undo snapshot.
    for ch in "one".chars() {
        handle_key(&mut model, key(KeyCode::Char(ch)), 0);
    }
    assert_eq!(model.question.as_ref().expect("q").other[0], "one beta");
    handle_key(&mut model, ctrl('z'), 0);
    assert_eq!(model.question.as_ref().expect("q").other[0], " beta");
    let redo = KeyEvent::new(
        KeyCode::Char('z'),
        KeyModifiers::CONTROL | KeyModifiers::SHIFT,
    );
    handle_key(&mut model, redo, 0);
    assert_eq!(model.question.as_ref().expect("q").other[0], "one beta");
    // Home/End and Left/Right move by grapheme boundaries.
    handle_key(&mut model, key(KeyCode::Home), 0);
    assert_eq!(
        model.question.as_ref().expect("q").other_edit[0]
            .caret_in(&model.question.as_ref().expect("q").other[0]),
        0
    );
    handle_key(&mut model, key(KeyCode::End), 0);
    handle_key(&mut model, key(KeyCode::Left), 0);
    handle_key(&mut model, key(KeyCode::Char('!')), 0);
    assert_eq!(model.question.as_ref().expect("q").other[0], "one bet!a");
    // Paste inserts at the caret instead of appending at the end.
    handle_key(&mut model, key(KeyCode::Home), 0);
    handle_key(&mut model, key(KeyCode::Right), 0);
    handle_paste(&mut model, "XY", 0);
    assert_eq!(model.question.as_ref().expect("q").other[0], "oXYne bet!a");
    // Delete removes the character after the caret.
    handle_key(&mut model, key(KeyCode::Delete), 0);
    assert_eq!(model.question.as_ref().expect("q").other[0], "oXYe bet!a");
    // Esc leaves the field without cancelling the dialog.
    handle_key(&mut model, key(KeyCode::Esc), 0);
    assert!(!model.question.as_ref().expect("q").editing_other);
    assert!(model.question.is_some());
    assert_eq!(model.question.as_ref().expect("q").other[0], "oXYe bet!a");
}

#[test]
fn viewport_paging_ctrl_home_end_and_optional_scroll_bindings() {
    let mut model = Model::new("s", "/w");
    model.max_scroll = 100;
    model.scroll = 100;
    model.follow = true;
    model.frame.timeline = crate::model::CellRect {
        x: 0,
        y: 0,
        width: 40,
        height: 13,
    };
    handle_key(&mut model, key(KeyCode::PageUp), 0);
    assert_eq!(
        model.scroll, 91,
        "one page is viewport height minus 4 overlap"
    );
    assert!(!model.follow);
    handle_key(&mut model, key(KeyCode::PageDown), 0);
    assert_eq!(model.scroll, 100);
    assert!(model.follow);
    handle_key(&mut model, key(KeyCode::PageUp), 0);
    let ctrl_home = KeyEvent::new(KeyCode::Home, KeyModifiers::CONTROL);
    assert_eq!(handle_key(&mut model, ctrl_home, 0), KeyAction::None);
    assert_eq!(model.scroll, 0);
    assert!(!model.follow, "Ctrl+Home pauses auto-follow");
    let ctrl_end = KeyEvent::new(KeyCode::End, KeyModifiers::CONTROL);
    assert_eq!(handle_key(&mut model, ctrl_end, 0), KeyAction::None);
    assert_eq!(model.scroll, 100);
    assert!(model.follow);

    // The optional half-page/line/top/bottom actions are bindable.
    let bind = [
        ("scroll-half-page-up", KeyCode::Char('1')),
        ("scroll-half-page-down", KeyCode::Char('2')),
        ("scroll-line-up", KeyCode::Char('3')),
        ("scroll-line-down", KeyCode::Char('4')),
        ("scroll-top", KeyCode::Char('5')),
        ("scroll-bottom", KeyCode::Char('6')),
    ];
    for (action, code) in bind {
        model
            .keybindings
            .insert(action.to_owned(), KeyEvent::new(code, KeyModifiers::ALT));
    }
    let alt = |code| KeyEvent::new(code, KeyModifiers::ALT);
    model.scroll = 50;
    model.follow = false;
    handle_key(&mut model, alt(KeyCode::Char('1')), 0);
    assert_eq!(model.scroll, 44, "half a 13-row page is 6 rows");
    handle_key(&mut model, alt(KeyCode::Char('2')), 0);
    assert_eq!(model.scroll, 50);
    handle_key(&mut model, alt(KeyCode::Char('3')), 0);
    assert_eq!(model.scroll, 49);
    handle_key(&mut model, alt(KeyCode::Char('4')), 0);
    assert_eq!(model.scroll, 50);
    handle_key(&mut model, alt(KeyCode::Char('5')), 0);
    assert_eq!(model.scroll, 0);
    handle_key(&mut model, alt(KeyCode::Char('6')), 0);
    assert_eq!(model.scroll, 100);
    assert!(model.follow);
}

#[test]
fn running_alt_enter_queues_follow_up_and_idle_alt_enter_submits() {
    let mut model = Model::new("s", "/work");
    model.input = "next task".to_owned();
    model.caret = model.input.len();
    let alt_enter = KeyEvent::new(KeyCode::Enter, KeyModifiers::ALT);
    assert_eq!(
        handle_key(&mut model, alt_enter, 0),
        KeyAction::Submit("next task".to_owned()),
        "idle Alt+Enter equals Enter"
    );
    model.running = true;
    assert_eq!(
        handle_key(&mut model, alt_enter, 0),
        KeyAction::FollowUp("next task".to_owned()),
        "running Alt+Enter queues a follow-up"
    );
    let enter = KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE);
    assert_eq!(
        handle_key(&mut model, enter, 0),
        KeyAction::Submit("next task".to_owned()),
        "running Enter remains steer"
    );
    let shift_enter = KeyEvent::new(KeyCode::Enter, KeyModifiers::SHIFT);
    assert_eq!(handle_key(&mut model, shift_enter, 0), KeyAction::None);
    assert_eq!(
        model.input, "next task\n",
        "Shift+Enter still inserts a newline"
    );
    let alt_up = KeyEvent::new(KeyCode::Up, KeyModifiers::ALT);
    assert_eq!(handle_key(&mut model, alt_up, 0), KeyAction::RestoreQueue);
}

#[test]
fn resume_picker_ctrl_r_edits_and_submits_rename() {
    let mut model = Model::new("s", "/work");
    let mut picker = Picker::new(
        PickerKind::Resume,
        "Resume Session",
        vec![PickerRow::new("s1", "Old title", "2m").with_cwd("/work")],
    );
    picker.set_resume_cwd("/work");
    model.open_picker(picker);
    let ctrl_r = KeyEvent::new(KeyCode::Char('r'), KeyModifiers::CONTROL);
    assert_eq!(handle_key(&mut model, ctrl_r, 0), KeyAction::None);
    let prompt = model.rename_prompt.as_ref().expect("rename prompt");
    assert_eq!(prompt.target, "s1");
    assert_eq!(prompt.text, "Old title");
    assert_eq!(prompt.caret, "Old title".len());
    handle_key(&mut model, key(KeyCode::Char('!')), 0);
    assert_eq!(
        model.rename_prompt.as_ref().expect("prompt").text,
        "Old title!"
    );
    assert_eq!(
        handle_key(&mut model, key(KeyCode::Enter), 0),
        KeyAction::RenameSession {
            target: "s1".to_owned(),
            title: "Old title!".to_owned()
        }
    );
    assert!(model.rename_prompt.is_none());
    let ctrl_d = KeyEvent::new(KeyCode::Char('d'), KeyModifiers::CONTROL);
    assert_eq!(handle_key(&mut model, ctrl_d, 0), KeyAction::None);
    assert_eq!(
        model
            .picker
            .as_ref()
            .expect("picker")
            .delete_confirm
            .as_deref(),
        Some("s1")
    );
    assert_eq!(
        handle_key(&mut model, key(KeyCode::Char('n')), 0),
        KeyAction::None
    );
    assert_eq!(model.picker.as_ref().expect("picker").delete_confirm, None);
    // Esc cancels the prompt and leaves the picker open.
    assert_eq!(handle_key(&mut model, ctrl_r, 0), KeyAction::None);
    assert!(model.rename_prompt.is_some());
    assert_eq!(
        handle_key(&mut model, key(KeyCode::Esc), 0),
        KeyAction::None
    );
    assert!(model.rename_prompt.is_none());
    assert!(model.picker.is_some());
    // An all-whitespace title is refused in place (prompt closed, notice).
    model.rename_prompt = Some(crate::model::RenamePrompt {
        target: "s1".to_owned(),
        text: "   ".to_owned(),
        caret: 3,
    });
    assert_eq!(
        handle_key(&mut model, key(KeyCode::Enter), 0),
        KeyAction::None
    );
    assert!(model.rename_prompt.is_none());
    assert!(model.blocks.iter().any(|block| matches!(
        block,
        crate::model::Block::Notice(notice)
            if notice.text.contains("cannot be empty")
    )));
}

#[test]
fn resume_picker_keys_toggle_scope_sort_named_and_path() {
    let mut model = Model::new("s", "/work");
    model.open_picker(Picker::new(
        PickerKind::Resume,
        "Resume Session",
        vec![PickerRow::new("s1", "One", "2m").with_cwd("/work")],
    ));
    let tab = KeyEvent::new(KeyCode::Tab, KeyModifiers::NONE);
    handle_key(&mut model, tab, 0);
    assert!(model.picker.as_ref().expect("picker").resume_scope_all);
    let ctrl_s = KeyEvent::new(KeyCode::Char('s'), KeyModifiers::CONTROL);
    handle_key(&mut model, ctrl_s, 0);
    assert!(model.picker.as_ref().expect("picker").resume_sort_name);
    let ctrl_n = KeyEvent::new(KeyCode::Char('n'), KeyModifiers::CONTROL);
    handle_key(&mut model, ctrl_n, 0);
    assert!(model.picker.as_ref().expect("picker").resume_named_only);
    let ctrl_p = KeyEvent::new(KeyCode::Char('p'), KeyModifiers::CONTROL);
    handle_key(&mut model, ctrl_p, 0);
    assert!(model.picker.as_ref().expect("picker").resume_show_path);
}

#[test]
fn approval_custom_keymap_chord_decides() {
    let mut model = Model::new("s", "/work");
    model.approval = Some(crate::model::ApprovalDialog {
        tool: "bash".to_owned(),
        kind: "command".to_owned(),
        command: "ls".to_owned(),
        selected: 0,
        queued: 1,
        agent: "s".to_owned(),
    });
    model.keybindings.insert(
        "approval-allow-session".to_owned(),
        KeyEvent::new(KeyCode::Char('l'), KeyModifiers::CONTROL),
    );
    let ctrl_l = KeyEvent::new(KeyCode::Char('l'), KeyModifiers::CONTROL);
    assert_eq!(
        handle_key(&mut model, ctrl_l, 0),
        KeyAction::AnswerApproval(ApprovalChoice::AllowedSession)
    );
    assert!(model.approval.is_none());
    assert_eq!(model.approval_opened_ms, 0);
}

#[test]
fn ctrl_z_suspends_and_ctrl_minus_undoes_with_redo() {
    let mut model = Model::new("s", "/work");
    model.input = "abc".to_owned();
    model.caret = 3;
    handle_key(&mut model, key(KeyCode::Char('d')), 0);
    assert_eq!(model.input, "abcd");
    let ctrl_minus = KeyEvent::new(KeyCode::Char('-'), KeyModifiers::CONTROL);
    assert_eq!(handle_key(&mut model, ctrl_minus, 0), KeyAction::None);
    assert_eq!(model.input, "abc", "Ctrl+- undoes");
    let ctrl_shift_z = KeyEvent::new(
        KeyCode::Char('z'),
        KeyModifiers::CONTROL | KeyModifiers::SHIFT,
    );
    assert_eq!(handle_key(&mut model, ctrl_shift_z, 0), KeyAction::None);
    assert_eq!(model.input, "abcd", "Ctrl+Shift+Z redoes");
    let ctrl_z = KeyEvent::new(KeyCode::Char('z'), KeyModifiers::CONTROL);
    assert_eq!(
        handle_key(&mut model, ctrl_z, 0),
        KeyAction::Suspend,
        "Ctrl+Z suspends the process (pi app.suspend)"
    );
}

#[test]
fn subagent_panel_keeps_draft_and_interrupt_requires_running() {
    let mut model = Model::new("s", "/work");
    model.subagents.push(crate::model::SubagentRow {
        id: "child-1".to_owned(),
        label: Some("research".to_owned()),
        mode: "continuable".to_owned(),
        created_at: 1,
    });
    model.subagent_panel = true;
    handle_key(&mut model, key(KeyCode::Char('p')), 0);
    for ch in "hello".chars() {
        handle_key(&mut model, key(KeyCode::Char(ch)), 0);
    }
    assert_eq!(
        model.subagent_prompt.as_ref().expect("prompt").text,
        "hello"
    );
    handle_key(&mut model, key(KeyCode::Esc), 0);
    assert!(model.subagent_prompt.is_none());
    assert_eq!(
        model.subagent_prompt_draft,
        Some(("child-1".to_owned(), "hello".to_owned()))
    );
    handle_key(&mut model, key(KeyCode::Char('p')), 0);
    assert_eq!(
        model.subagent_prompt.as_ref().expect("resumed").text,
        "hello",
        "reopening the composer restores the kept draft"
    );
    model.subagent_prompt = None;
    assert_eq!(
        handle_key(&mut model, key(KeyCode::Char('i')), 0),
        KeyAction::None,
        "an idle subagent cannot be interrupted"
    );
    assert!(model.blocks.iter().any(|block| matches!(
        block,
        crate::model::Block::Notice(notice) if notice.text.contains("not running")
    )));
    model.apply_subagent_start(&serde_json::json!({
        "id": "child-1",
        "parent": "s",
        "local": true,
    }));
    assert_eq!(
        handle_key(&mut model, key(KeyCode::Char('i')), 0),
        KeyAction::None
    );
    assert_eq!(model.subagent_interrupt_confirm.as_deref(), Some("child-1"));
    assert_eq!(
        handle_key(&mut model, key(KeyCode::Char('i')), 0),
        KeyAction::SubagentInterrupt("child-1".to_owned())
    );
    // PageDown/Home move the panel selection.
    model.subagents.push(crate::model::SubagentRow {
        id: "child-2".to_owned(),
        label: None,
        mode: "one-shot".to_owned(),
        created_at: 2,
    });
    handle_key(&mut model, key(KeyCode::End), 0);
    assert_eq!(model.subagent_selected, 1);
    handle_key(&mut model, key(KeyCode::Home), 0);
    assert_eq!(model.subagent_selected, 0);
}

#[test]
fn subagent_interrupt_confirmation_cancels_and_clears_on_end() {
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
        handle_key(&mut model, key(KeyCode::Char('i')), 0),
        KeyAction::None
    );
    assert_eq!(model.subagent_interrupt_confirm.as_deref(), Some("child-1"));
    assert_eq!(
        handle_key(&mut model, key(KeyCode::Esc), 0),
        KeyAction::None
    );
    assert!(model.subagent_interrupt_confirm.is_none());
    assert!(
        model.subagent_panel,
        "esc cancels the confirmation, not the panel"
    );
    assert_eq!(
        handle_key(&mut model, key(KeyCode::Char('i')), 0),
        KeyAction::None
    );
    assert_eq!(
        handle_key(&mut model, key(KeyCode::Char('n')), 0),
        KeyAction::None
    );
    assert!(model.subagent_interrupt_confirm.is_none());
    assert_eq!(
        handle_key(&mut model, key(KeyCode::Char('i')), 0),
        KeyAction::None
    );
    model.apply_subagent_end(&serde_json::json!({
        "id": "child-1",
        "parent": "s",
        "stopReason": "completed",
    }));
    assert!(
        model.subagent_interrupt_confirm.is_none(),
        "a finished subagent clears the pending confirmation"
    );
    assert_eq!(
        handle_key(&mut model, key(KeyCode::Char('i')), 0),
        KeyAction::None,
        "an idle subagent cannot arm confirmation"
    );
    assert!(model.subagent_interrupt_confirm.is_none());
}

#[test]
fn tree_picker_keys_cycle_filter_fold_and_rename() {
    let mut model = Model::new("s", "/work");
    model.picker = Some(Picker::new(
        PickerKind::Tree,
        "Session tree",
        vec![
            tree_row("root", None, "", "Root", true, false, false),
            tree_row("child", Some("root"), "└─ ", "Child", true, true, false),
            tree_row(
                "grand",
                Some("child"),
                "  └─ ",
                "(untitled)",
                false,
                false,
                true,
            ),
        ],
    ));
    assert_eq!(model.picker.as_ref().expect("picker").rows.len(), 3);
    assert_eq!(
        handle_key(&mut model, ctrl('o'), 0),
        KeyAction::None,
        "Ctrl+O cycles the tree filter inside the picker"
    );
    let picker = model.picker.as_ref().expect("picker");
    assert_eq!(picker.tree_filter, crate::picker::TreeFilter::NoSubagent);
    assert_eq!(picker.rows.len(), 2);
    assert_eq!(handle_key(&mut model, ctrl('o'), 0), KeyAction::None);
    assert_eq!(
        model.picker.as_ref().expect("picker").tree_filter,
        crate::picker::TreeFilter::Forks
    );
    assert_eq!(model.picker.as_ref().expect("picker").rows.len(), 1);
    let shift_ctrl_o = KeyEvent::new(
        KeyCode::Char('O'),
        KeyModifiers::CONTROL | KeyModifiers::SHIFT,
    );
    assert_eq!(handle_key(&mut model, shift_ctrl_o, 0), KeyAction::None);
    assert_eq!(
        model.picker.as_ref().expect("picker").tree_filter,
        crate::picker::TreeFilter::NoSubagent
    );
    assert_eq!(handle_key(&mut model, ctrl('o'), 0), KeyAction::None);
    assert_eq!(
        model.picker.as_ref().expect("picker").tree_filter,
        crate::picker::TreeFilter::Forks
    );
    // Return to All isn't needed for fold; use the root's row in a fresh picker.
    model.picker = Some(Picker::new(
        PickerKind::Tree,
        "Session tree",
        vec![
            tree_row("root", None, "", "Root", true, false, false),
            tree_row("child", Some("root"), "└─ ", "Child", true, true, false),
            tree_row(
                "grand",
                Some("child"),
                "  └─ ",
                "(untitled)",
                false,
                false,
                true,
            ),
        ],
    ));
    assert_eq!(handle_key(&mut model, ctrl('o'), 0), KeyAction::None);
    model
        .picker
        .as_mut()
        .expect("picker")
        .cycle_tree_filter_backward();
    let ctrl_left = KeyEvent::new(KeyCode::Left, KeyModifiers::CONTROL);
    assert_eq!(handle_key(&mut model, ctrl_left, 0), KeyAction::None);
    let picker = model.picker.as_ref().expect("picker");
    assert!(picker.is_tree_collapsed("root"));
    assert_eq!(picker.rows.len(), 1);
    let ctrl_right = KeyEvent::new(KeyCode::Right, KeyModifiers::CONTROL);
    assert_eq!(handle_key(&mut model, ctrl_right, 0), KeyAction::None);
    assert_eq!(model.picker.as_ref().expect("picker").rows.len(), 3);
    let ctrl_r = KeyEvent::new(KeyCode::Char('r'), KeyModifiers::CONTROL);
    assert_eq!(handle_key(&mut model, ctrl_r, 0), KeyAction::None);
    let prompt = model.rename_prompt.as_ref().expect("rename prompt");
    assert_eq!(prompt.target, "root");
    assert_eq!(prompt.text, "Root");
}

#[test]
fn ctrl_v_requests_clipboard_image_paste() {
    let mut model = Model::new("s", "/work");
    let ctrl_v = KeyEvent::new(KeyCode::Char('v'), KeyModifiers::CONTROL);
    assert_eq!(
        handle_key(&mut model, ctrl_v, 0),
        KeyAction::PasteClipboardImage
    );
}
#[test]
fn configured_keybinding_triggers_search_and_external_editor() {
    let mut model = Model::new("s", "/work");
    model.input = "draft".to_owned();
    model.caret = 5;
    model.keybindings.insert(
        "search".to_owned(),
        KeyEvent::new(KeyCode::Char('s'), KeyModifiers::CONTROL),
    );
    model.keybindings.insert(
        "external-editor".to_owned(),
        KeyEvent::new(KeyCode::Char('e'), KeyModifiers::CONTROL),
    );
    let ctrl_s = KeyEvent::new(KeyCode::Char('s'), KeyModifiers::CONTROL);
    assert_eq!(handle_key(&mut model, ctrl_s, 0), KeyAction::None);
    assert!(model.search.is_some());
    model.search = None;
    let ctrl_e = KeyEvent::new(KeyCode::Char('e'), KeyModifiers::CONTROL);
    assert_eq!(
        handle_key(&mut model, ctrl_e, 0),
        KeyAction::EditExternal("draft".to_owned())
    );
}

#[test]
fn ctrl_u_peels_multiline_input_line_by_line() {
    let mut model = Model::new("s", "/work");
    model.input = "line1\nline2\nline3".to_owned();
    model.caret = model.input.len();
    handle_key(&mut model, ctrl('u'), 0);
    assert_eq!(model.input, "line1\nline2\n");
    assert_eq!(model.caret, "line1\nline2\n".len());
    handle_key(&mut model, ctrl('u'), 0);
    assert_eq!(model.input, "line1\n");
    handle_key(&mut model, ctrl('u'), 0);
    assert_eq!(model.input, "");
    assert_eq!(model.caret, 0);
    // Consecutive kills merge on the kill ring, so one yank restores the draft.
    handle_key(&mut model, ctrl('y'), 0);
    assert_eq!(model.input, "line1\nline2\nline3");
}

#[test]
fn terminal_application_cursor_and_bracketed_paste_modes_shape_forwarding() {
    let mut model = Model::new("s", "/work");
    model.terminal = Some(
        crate::terminal_view::TerminalView::from_open(
            "term-1",
            &serde_json::json!({"stream":{"streamId":"s-1","open":{
                "sequence":1,"screen":"\u{1b}[?1h\u{1b}[?2004h","writable":true
            }}}),
        )
        .expect("view"),
    );
    assert_eq!(
        handle_key(&mut model, key(KeyCode::Up), 0),
        KeyAction::TerminalSend("\u{1b}OA".to_owned())
    );
    assert_eq!(
        handle_key(&mut model, key(KeyCode::Home), 0),
        KeyAction::TerminalSend("\u{1b}OH".to_owned())
    );
    assert_eq!(
        handle_paste(&mut model, "paste\r\n", 0),
        KeyAction::TerminalSend("\u{1b}[200~paste\n\u{1b}[201~".to_owned())
    );
    // The hidden editor stays untouched.
    assert_eq!(model.input, "");
}

#[test]
fn subagent_composer_alt_enter_sends_follow_up_and_enter_steers() {
    let mut model = Model::new("s", "/work");
    model.subagent_prompt = Some(SubagentPrompt {
        target: "child".to_owned(),
        text: "next task".to_owned(),
    });
    let alt_enter = KeyEvent::new(KeyCode::Enter, KeyModifiers::ALT);
    assert_eq!(
        handle_key(&mut model, alt_enter, 0),
        KeyAction::SubagentSend {
            target: "child".to_owned(),
            text: "next task".to_owned(),
            mode: QueueMode::FollowUp,
        }
    );
    assert!(model.subagent_prompt.is_none());
}

#[test]
fn alt_screen_wheel_respects_application_cursor_mode() {
    use crossterm::event::{MouseEvent, MouseEventKind};
    let mut model = Model::new("s", "/work");
    model.terminal = Some(
        crate::terminal_view::TerminalView::from_open(
            "term-1",
            &serde_json::json!({"stream":{"streamId":"s-1","open":{
                "sequence":1,"screen":"\u{1b}[?1049h\u{1b}[?1h","writable":true,
                "info":{"cols":20,"rows":5}
            }}}),
        )
        .expect("view"),
    );
    model.frame.terminal_body = crate::model::CellRect {
        x: 0,
        y: 0,
        width: 20,
        height: 5,
    };
    let wheel = MouseEvent {
        kind: MouseEventKind::ScrollUp,
        column: 1,
        row: 1,
        modifiers: KeyModifiers::NONE,
    };
    assert_eq!(
        crate::mouse::handle_mouse_outcome(&mut model, wheel),
        crate::mouse::MouseOutcome::Action(KeyAction::TerminalSend("\u{1b}OA".to_owned()))
    );
}

#[test]
fn resume_picker_ctrl_d_confirms_then_deletes_or_cancels() {
    let mut model = Model::new("s", "/work");
    let rows = vec![
        PickerRow::new("s1", "first", "1m"),
        PickerRow::new("s2", "second", "2m"),
    ];
    model.open_picker(Picker::new(PickerKind::Resume, "Resume Session", rows));
    let ctrl_d = KeyEvent::new(KeyCode::Char('d'), KeyModifiers::CONTROL);
    assert_eq!(handle_key(&mut model, ctrl_d, 0), KeyAction::None);
    let picker = model.picker.as_ref().expect("picker");
    assert_eq!(picker.delete_confirm.as_deref(), Some("s1"));
    assert_eq!(picker.delete_confirm_label(), Some("first"));
    assert_eq!(
        handle_key(&mut model, key(KeyCode::Char('n')), 0),
        KeyAction::None
    );
    assert_eq!(model.picker.as_ref().expect("picker").delete_confirm, None);
    handle_key(&mut model, ctrl_d, 0);
    let shift_n = KeyEvent::new(KeyCode::Char('N'), KeyModifiers::SHIFT);
    assert_eq!(handle_key(&mut model, shift_n, 0), KeyAction::None);
    assert_eq!(
        model.picker.as_ref().expect("picker").delete_confirm,
        None,
        "Shift+N cancels the confirmation"
    );
    handle_key(&mut model, ctrl_d, 0);
    handle_key(&mut model, key(KeyCode::Esc), 0);
    assert!(
        model.picker.is_some(),
        "Esc cancels the confirmation instead of closing the picker"
    );
    assert_eq!(model.picker.as_ref().expect("picker").delete_confirm, None);
    handle_key(&mut model, ctrl_d, 0);
    assert_eq!(
        handle_key(&mut model, key(KeyCode::Char('y')), 0),
        KeyAction::DeleteSession("s1".to_owned())
    );
    assert_eq!(model.picker.as_ref().expect("picker").delete_confirm, None);
}

#[test]
fn delete_confirm_blocks_paste_from_hiding_its_target() {
    let mut model = Model::new("s", "/work");
    let rows = vec![
        PickerRow::new("s1", "first", "1m"),
        PickerRow::new("s2", "second", "2m"),
    ];
    model.open_picker(Picker::new(PickerKind::Resume, "Resume Session", rows));
    let ctrl_d = KeyEvent::new(KeyCode::Char('d'), KeyModifiers::CONTROL);
    assert_eq!(handle_key(&mut model, ctrl_d, 0), KeyAction::None);
    assert_eq!(handle_paste(&mut model, "zzz", 0), KeyAction::None);
    let picker = model.picker.as_ref().expect("picker");
    assert_eq!(picker.delete_confirm.as_deref(), Some("s1"));
    assert_eq!(
        picker.filter, "",
        "paste cannot edit the filter while confirming"
    );
    assert_eq!(picker.rows.len(), 2, "the confirmed row stays visible");
    assert_eq!(picker.delete_confirm_label(), Some("first"));
    assert_eq!(
        handle_key(&mut model, key(KeyCode::Esc), 0),
        KeyAction::None
    );
    assert_eq!(model.picker.as_ref().expect("picker").delete_confirm, None);
}

#[test]
fn click_picker_is_ignored_while_delete_confirmation_is_armed() {
    use crossterm::event::{MouseButton, MouseEvent, MouseEventKind};
    let mut model = Model::new("s", "/work");
    model.open_picker(Picker::new(
        PickerKind::Resume,
        "Resume Session",
        vec![
            PickerRow::new("s1", "first", "1m"),
            PickerRow::new("s2", "second", "2m"),
        ],
    ));
    model.picker.as_mut().expect("picker").delete_confirm = Some("s1".to_owned());
    model.frame.picker_inner = crate::model::CellRect {
        x: 0,
        y: 0,
        width: 20,
        height: 7,
    };
    let click = MouseEvent {
        kind: MouseEventKind::Down(MouseButton::Left),
        column: 1,
        row: 3,
        modifiers: KeyModifiers::NONE,
    };
    assert_eq!(
        crate::mouse::handle_mouse_outcome(&mut model, click),
        crate::mouse::MouseOutcome::None
    );
    let picker = model.picker.as_ref().expect("picker");
    assert_eq!(picker.selected, 0, "the selected row cannot be changed");
    assert_eq!(picker.delete_confirm.as_deref(), Some("s1"));
}

#[test]
fn tree_rename_prompt_prefills_a_sanitized_title() {
    let mut model = Model::new("s", "/work");
    model.picker = Some(Picker::new(
        PickerKind::Tree,
        "Session tree",
        vec![tree_row("s-raw", None, "", "foo\nbar", true, false, false)],
    ));
    assert_eq!(handle_key(&mut model, ctrl('r'), 0), KeyAction::None);
    let prompt = model.rename_prompt.as_ref().expect("rename prompt");
    assert_eq!(prompt.target, "s-raw");
    assert_eq!(prompt.text, "foo bar");
    assert_eq!(prompt.caret, prompt.text.len());
}

#[test]
fn a_preview_over_a_picker_owns_the_keyboard() {
    let mut model = Model::new("s", "/w");
    model.open_picker(Picker::new(
        PickerKind::Resume,
        "Resume Session",
        vec![
            PickerRow::new("s1", "One", "1m"),
            PickerRow::new("s2", "Two", "2m"),
        ],
    ));
    model.subagent_preview = Some(crate::model::SubagentPreview {
        heading: "Session".to_owned(),
        id: "s1".to_owned(),
        title: "One".to_owned(),
        lines: vec!["line 1".to_owned(), "line 2".to_owned()],
        scroll: 0,
        follow_tail: false,
    });
    let selected = model.picker.as_ref().expect("picker").selected;
    handle_paste(&mut model, "hidden", 0);
    assert_eq!(
        model.picker.as_ref().expect("picker").filter,
        "",
        "a paste must not edit the hidden picker"
    );
    assert_eq!(model.picker.as_ref().expect("picker").selected, selected);
    model.preview_search = Some(crate::model::PreviewSearch {
        editing: true,
        ..crate::model::PreviewSearch::default()
    });
    handle_paste(&mut model, "li\nne", 0);
    assert_eq!(
        model.preview_search.as_ref().expect("search").query,
        "li ne",
        "preview search editing owns pasted text"
    );
    assert_eq!(
        model.picker.as_ref().expect("picker").filter,
        "",
        "preview search paste still must not edit the hidden picker"
    );
    model.preview_search = None;
    assert_eq!(
        handle_key(&mut model, key(KeyCode::Down), 0),
        KeyAction::None
    );
    assert_eq!(model.subagent_preview.as_ref().expect("preview").scroll, 1);
    assert_eq!(
        model.picker.as_ref().expect("picker").selected,
        selected,
        "preview keys must not move the hidden picker"
    );
    assert_eq!(
        handle_key(&mut model, key(KeyCode::Esc), 0),
        KeyAction::None
    );
    assert!(model.subagent_preview.is_none());
    assert!(
        model.picker.is_some(),
        "closing the preview returns to the picker"
    );
    assert_eq!(
        handle_key(&mut model, key(KeyCode::Esc), 0),
        KeyAction::None
    );
    assert!(model.picker.is_none());
}

#[test]
fn tree_truncation_notice_is_not_renamable_or_copyable() {
    let mut model = Model::new("s", "/work");
    model.picker = Some(Picker::new(
        PickerKind::Tree,
        "Session tree",
        vec![
            PickerRow::new(
                "tree:__truncated__",
                "(3 more sessions not shown)",
                "this folder has more stored sessions than the 100-row tree cap",
            )
            .disabled(),
        ],
    ));
    assert_eq!(handle_key(&mut model, ctrl('r'), 0), KeyAction::None);
    assert!(model.rename_prompt.is_none());
    assert_eq!(handle_key(&mut model, ctrl('y'), 0), KeyAction::None);
}

#[test]
fn subagent_interrupt_confirm_drops_when_reorder_moves_the_selection() {
    let mut model = Model::new("s", "/work");
    model.subagents.push(crate::model::SubagentRow {
        id: "A".to_owned(),
        label: Some("first".to_owned()),
        mode: "continuable".to_owned(),
        created_at: 1,
    });
    model.subagents.push(crate::model::SubagentRow {
        id: "B".to_owned(),
        label: Some("second".to_owned()),
        mode: "continuable".to_owned(),
        created_at: 2,
    });
    model.subagent_panel = true;
    model.apply_subagent_start(&serde_json::json!({
        "id": "A", "parent": "s", "local": true,
    }));
    model.apply_subagent_start(&serde_json::json!({
        "id": "B", "parent": "s", "local": true,
    }));
    model.subagent_selected = 1;
    assert_eq!(
        handle_key(&mut model, key(KeyCode::Char('i')), 0),
        KeyAction::None
    );
    assert_eq!(model.subagent_interrupt_confirm.as_deref(), Some("B"));
    model.apply_descendant_rows(&[serde_json::json!({
        "kind": "child", "id": "C", "label": "nested", "status": "running",
        "parent": "A", "depth": 2,
    })]);
    assert_eq!(
        model
            .subagents
            .iter()
            .map(|row| row.id.as_str())
            .collect::<Vec<_>>(),
        vec!["A", "C", "B"]
    );
    assert_eq!(model.subagent_selected, 1, "selection now points at C");
    assert_eq!(
        handle_key(&mut model, key(KeyCode::Char('i')), 0),
        KeyAction::None
    );
    assert_eq!(
        model.subagent_interrupt_confirm.as_deref(),
        Some("C"),
        "the stale arm is dropped and the highlighted row is re-armed"
    );
    assert_eq!(
        handle_key(&mut model, key(KeyCode::Char('i')), 0),
        KeyAction::SubagentInterrupt("C".to_owned())
    );
}
