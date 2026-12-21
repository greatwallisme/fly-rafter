use super::BusEvent;
use super::CommandReply;
use super::HostLink;
use super::UiCore;
use super::attach_path;
use super::interrupt_turn;
use super::queue_notice;
use super::queue_picker;
use super::restore_queue;
use super::restore_queue_item;
use super::session_references;
use super::submit_prompt;
use super::sync_queue_from_inbox;
use super::test_support::*;
use super::user_content_blocks;
use crate::model::Block;
use crate::model::Level;
use crate::model::Model;
use crate::model::QueueMode;
use fr_wire::content::RawObject;
use fr_wire::event::SessionEvent;
use fr_wire::event::SessionEventData;
use fr_wire::ids::SessionSeq;
use serde_json::Value;
use serde_json::json;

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
fn image_mentions_and_session_references_enter_the_user_content() {
    use fr_wire::content::{ContentBlock, KnownContentBlock};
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
fn ide_context_rides_the_submitted_prompt_and_is_consumed() {
    use fr_wire::services::{agent, ide};
    let link = FakeLink::default();
    let host = HostLink::new(host_exports(&link));
    link.script(
        ide::SERVICE_NAME,
        ide::METHOD_CONTEXT,
        json!({"text": "<ide-context>\ncurrent file: /work/main.rs\nselected: lines 1-2\nbody\n</ide-context>\n"}),
    );
    link.script(
        ide::SERVICE_NAME,
        ide::METHOD_CONSUME,
        json!({"consumed": true}),
    );
    let mut model = Model::new("s1", "/work");
    model.ide_pill = Some("[\u{29C9} In main.rs] ".to_owned());
    submit_prompt(&host, &mut model, "question", true).expect("submit");
    let calls = link.calls();
    let agent_call = calls
        .iter()
        .find(|(service, method, _)| {
            service == agent::SERVICE_NAME && *method == agent::METHOD_FOLLOWUP
        })
        .expect("agent followup call");
    let content = agent_call.2["message"]["content"]
        .as_array()
        .expect("content blocks");
    assert!(
        content.iter().any(|block| block["text"]
            .as_str()
            .is_some_and(|text| text.starts_with("<ide-context>"))),
        "ide context block injected: {content:?}"
    );
    assert!(
        calls
            .iter()
            .any(|(service, method, _)| service == ide::SERVICE_NAME
                && *method == ide::METHOD_CONSUME),
        "selection consumed after submit"
    );
    assert!(model.ide_pill.is_none(), "pill cleared after submit");
}
