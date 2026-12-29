use super::HostLink;
use super::WorkerReply;
use super::apply_worker_reply;
use super::attach_terminal;
use super::close_terminal;
use super::create_terminal;
use super::delete_session;
use super::fetch_changes_total;
use super::fetch_jobs_list;
use super::fetch_schedule_snapshot;
use super::fetch_terminal_count;
use super::fork_picker;
use super::interrupt_subagent;
use super::kill_job_with_session;
use super::lifecycle_rows;
use super::lifecycle_subscribe;
use super::map_poll_event;
use super::message_preview_lines;
use super::open_files_picker;
use super::open_job_follow;
use super::open_session_preview;
use super::open_subagent_preview;
use super::open_terminal;
use super::parse_utc_instant_ms;
use super::poll_job_follow;
use super::poll_terminal;
use super::read_file_preview;
use super::remove_job_with_session;
use super::rename_terminal;
use super::resume_picker;
use super::run_changes;
use super::run_config;
use super::run_files_command;
use super::run_jobs_command;
use super::run_key;
use super::schedule_notice;
use super::schedule_picker;
use super::send_subagent_message;
use super::send_terminal_deposit;
use super::show_changes_diff;
use super::show_changes_summary;
use super::show_config_namespace;
use super::show_mcp;
use super::show_plugins;
use super::store_credential;
use super::terminal_picker;
use super::test_support::*;
use super::tree_picker;
use crate::keys::KeyAction;
use crate::model::Block;
use crate::model::JobOutputPreview;
use crate::model::JobRow;
use crate::model::Model;
use crossterm::event::KeyCode;
use fr_wire::content::RawObject;
use fr_wire::event::SessionEvent;
use fr_wire::event::SessionEventData;
use fr_wire::ids::SessionSeq;
use serde_json::Value;
use serde_json::json;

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
            super::PROJECTION_CACHE_GET_PROJECTIONS_FROM_CACHE,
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
        super::PROJECTION_CACHE_GET_PROJECTIONS_FROM_CACHE,
        json!({"snapshot": {"values": {"title": "Child title"}}}),
    );
    let mut model = Model::new("s-current", "/work");
    model.title = Some("Current".to_owned());
    let picker = tree_picker(&host, &model).expect("tree picker");
    assert_eq!(picker.kind, crate::picker::PickerKind::Tree);
    assert_eq!(picker.rows.len(), 2, "other cwd rows stay out of the tree");
    assert_eq!(picker.rows[0].label, "Current");
    assert!(picker.rows[0].current);
    assert!(
        picker.rows[0].disabled,
        "the current session is not resumable"
    );
    assert!(picker.rows[1].label.starts_with("└─ Child title"));
    assert!(picker.rows[1].detail.contains("[fork]"));
    assert!(!picker.rows[1].disabled);
    let tree = picker.rows[1].tree.as_ref().expect("tree metadata");
    assert_eq!(tree.parent.as_deref(), Some("s-current"));
    assert!(tree.fork);
    picker.confirm().expect("child is adoptable");
}

#[test]
fn schedule_notice_lists_and_deletes_reminders() {
    let link = FakeLink::default();
    let host = HostLink::new(host_exports(&link));
    link.script(
        fr_wire::services::schedule::SERVICE_NAME,
        fr_wire::services::schedule::METHOD_LIST,
        json!({"items": [{
            "id": "r1", "title": "Standup", "kind": "daily",
            "scheduledAt": "2100-01-01T09:00:00.000Z",
        }], "shown": 1, "total": 1, "limit": 100, "offset": 0}),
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
            "target": {"kind": "session", "sessionId": "s1"}, "status": "active",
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
        fr_wire::services::schedule::METHOD_EDIT,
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
        json!({"items": [
            {
                "id": "r1", "title": "Standup", "kind": "daily",
                "scheduledAt": "2100-01-01T09:00:00.000Z",
            },
            {
                "id": "r2", "title": "Review", "kind": "cron",
                "scheduledAt": "2100-01-02T10:00:00.000Z",
            },
        ], "shown": 2, "total": 2, "limit": 100, "offset": 0}),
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
fn subagent_preview_follow_state_survives_refresh_and_resets_on_open() {
    use fr_wire::content::{ContentBlock, KnownContentBlock};
    use fr_wire::event::SessionEvent;
    use fr_wire::message::{KnownMessage, KnownMessageSource, Message, MessageSource};

    let link = FakeLink::default();
    let host = HostLink::new(host_exports(&link));
    let message = SessionEvent {
        seq: SessionSeq::new(1).expect("seq"),
        time: 1,
        data: SessionEventData::UserMessage(Message::Known(Box::new(KnownMessage::User {
            id: fr_wire::ids::MessageId::new("m-1"),
            content: vec![ContentBlock::Known(KnownContentBlock::Text {
                text: "child says hi".to_owned(),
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
            "events": [serde_json::to_value(message).expect("event")],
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
    assert!(
        preview.follow_tail,
        "a fresh child preview follows the tail"
    );
    let preview = model.subagent_preview.as_mut().expect("open");
    preview.follow_tail = false;
    preview.scroll = 3;
    open_subagent_preview(&host, &mut model, "child-1").expect("refresh");
    let preview = model.subagent_preview.as_ref().expect("open");
    assert!(!preview.follow_tail, "a refresh keeps the scrolled-up view");
    assert_eq!(preview.scroll, 3);
    model.subagent_preview = Some(crate::model::SubagentPreview {
        heading: "Session".to_owned(),
        id: "other".to_owned(),
        title: "other".to_owned(),
        lines: vec!["other".to_owned()],
        scroll: 9,
        follow_tail: false,
    });
    open_subagent_preview(&host, &mut model, "child-1").expect("open fresh");
    let preview = model.subagent_preview.as_ref().expect("open");
    assert!(
        preview.follow_tail,
        "opening a different child starts at the tail"
    );
    assert_eq!(preview.scroll, 0);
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
    for id in ["m-1", "m-2"] {
        link.script(
            fr_wire::services::subagents::SERVICE_NAME,
            fr_wire::services::subagents::METHOD_SEND,
            json!({ "messageId": id }),
        );
    }
    send_subagent_message(
        &host,
        &model,
        "child-1",
        "go on",
        crate::model::QueueMode::Steer,
    )
    .expect("send");
    send_subagent_message(
        &host,
        &model,
        "child-1",
        "later",
        crate::model::QueueMode::FollowUp,
    )
    .expect("follow-up");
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
            && payload["delivery"] == json!("steer")
    }));
    assert!(calls.iter().any(|(service, method, payload)| {
        service == fr_wire::services::subagents::SERVICE_NAME
            && *method == fr_wire::services::subagents::METHOD_SEND
            && payload["sender"] == json!("s1")
            && payload["targetId"] == json!("child-1")
            && payload["content"][0]["text"] == json!("later")
            && payload["delivery"] == json!("followUp")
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
fn the_jobs_command_removes_and_clears_settled_jobs() {
    let link = FakeLink::default();
    let host = HostLink::new(host_exports(&link));
    let settled = |id: &str, status: &str| JobRow {
        id: id.to_owned(),
        kind: "bash".to_owned(),
        label: id.to_owned(),
        status: status.to_owned(),
        progress: None,
        detail: Some("done".to_owned()),
        started_at: Some(0),
        finished_at: Some(1_000),
        output_total: 0,
    };
    let mut model = Model::new("s1", "/work");
    model.set_jobs(vec![
        settled("bash-1", "completed"),
        settled("bash-2", "failed"),
    ]);
    link.script(
        fr_wire::services::jobs::SERVICE_NAME,
        fr_wire::services::jobs::METHOD_REMOVE,
        json!({}),
    );
    link.script(
        fr_wire::services::jobs::SERVICE_NAME,
        fr_wire::services::jobs::METHOD_LIST,
        json!({"jobs": []}),
    );
    let notice = run_jobs_command(
        &host,
        &mut model,
        &["remove".to_owned(), "bash-1".to_owned()],
    )
    .expect("remove");
    assert!(notice.expect("notice").contains("removed"));
    assert_eq!(model.jobs.len(), 0);

    model.set_jobs(vec![
        settled("bash-3", "completed"),
        settled("bash-4", "killed"),
    ]);
    let notice = run_jobs_command(&host, &mut model, &["clear".to_owned()]).expect("clear");
    assert!(notice.expect("notice").contains("2 finished job(s)"));
    assert_eq!(model.jobs.len(), 0);
    let calls = link.calls();
    let removes: Vec<_> = calls
        .iter()
        .filter(|(service, method, _)| {
            service == fr_wire::services::jobs::SERVICE_NAME
                && *method == fr_wire::services::jobs::METHOD_REMOVE
        })
        .collect();
    assert_eq!(removes.len(), 3);
    assert!(
        removes
            .iter()
            .all(|(_, _, payload)| payload["caller"] == json!("s1"))
    );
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
        WorkerReply::JobsRemoved {
            removed: vec!["bash-1".to_owned()],
            failed: Vec::new(),
        },
    );
    assert_eq!(model.jobs.len(), 0);
    assert!(
        model
            .blocks
            .iter()
            .any(|block| matches!(block, Block::Notice(notice)
        if notice.text == "Job bash-1 removed."))
    );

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
        fr_wire::services::jobs::SERVICE_NAME,
        fr_wire::services::jobs::METHOD_REMOVE,
        json!({}),
    );
    remove_job_with_session(&host, "s1", "bash-1").expect("remove succeeds");
    let remove_calls = link.calls();
    assert!(remove_calls.iter().any(|(service, method, payload)| {
        service == fr_wire::services::jobs::SERVICE_NAME
            && *method == fr_wire::services::jobs::METHOD_REMOVE
            && payload["id"] == json!("bash-1")
            && payload["caller"] == json!("s1")
    }));

    link.script(
        fr_wire::services::schedule::SERVICE_NAME,
        fr_wire::services::schedule::METHOD_LIST,
        json!({"items": [
            {"id": "r1", "title": "later", "scheduledAt": "1970-01-01T00:01:00.000Z"},
            {"id": "r2", "title": "soon", "scheduledAt": "1970-01-01T00:00:30.000Z"}
        ], "shown": 2, "total": 2, "limit": 100, "offset": 0}),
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
fn resume_delete_calls_persisted_delete_and_drops_the_picker_row() {
    use crate::picker::{Picker, PickerKind, PickerRow};
    let link = FakeLink::default();
    let host = HostLink::new(host_exports(&link));
    link.script(
        fr_wire::services::session_persistence::SERVICE_NAME,
        fr_wire::services::session_persistence::METHOD_PERSISTED_DELETE,
        json!({ "deleted": true }),
    );
    let mut model = Model::new("s1", "/work");
    model.open_picker(Picker::new(
        PickerKind::Resume,
        "Resume Session",
        vec![
            PickerRow::new("s-old", "old session", "1m"),
            PickerRow::new("s-keep", "kept session", "2m"),
        ],
    ));
    let (title, deleted) = delete_session(&host, &mut model, "s-old").expect("delete");
    assert_eq!(title, "old session");
    assert!(deleted);
    let calls = link.calls();
    assert!(calls.iter().any(|(service, method, payload)| {
        service == fr_wire::services::session_persistence::SERVICE_NAME
            && *method == fr_wire::services::session_persistence::METHOD_PERSISTED_DELETE
            && payload["id"] == json!("s-old")
    }));
    assert!(calls.iter().any(|(service, method, payload)| {
        service == fr_wire::services::session_projections::SERVICE_NAME
            && *method == fr_wire::services::session_projections::METHOD_INVALIDATE
            && payload["id"] == json!("s-old")
    }));
    let picker = model.picker.as_ref().expect("picker");
    assert!(picker.rows.iter().all(|row| row.value != "s-old"));
    assert!(picker.rows.iter().any(|row| row.value == "s-keep"));

    link.script(
        fr_wire::services::session_persistence::SERVICE_NAME,
        fr_wire::services::session_persistence::METHOD_PERSISTED_DELETE,
        json!({ "deleted": false }),
    );
    let (missing_title, deleted) =
        delete_session(&host, &mut model, "s-keep").expect("absent outcome");
    assert_eq!(missing_title, "kept session");
    assert!(!deleted);
    assert_eq!(model.picker.as_ref().expect("picker").rows, []);
    link.script(
        fr_wire::services::session_persistence::SERVICE_NAME,
        fr_wire::services::session_persistence::METHOD_PERSISTED_DELETE,
        json!({}),
    );
    let malformed = delete_session(&host, &mut model, "s-keep").expect_err("malformed reply");
    assert!(malformed.contains("boolean deleted"), "{malformed}");
}

#[test]
fn subagent_send_rejects_a_reply_without_message_id() {
    let link = FakeLink::default();
    let host = HostLink::new(host_exports(&link));
    let model = Model::new("s1", "/work");
    let error = send_subagent_message(
        &host,
        &model,
        "child-1",
        "hello",
        crate::model::QueueMode::Steer,
    )
    .expect_err("default empty reply has no messageId");
    assert!(error.contains("no messageId"), "{error}");
}

#[test]
fn tree_picker_treats_subagent_children_as_non_forks() {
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
            {"header": header("s-fork", 2000, json!({"parentSession": "s-current"}))},
            {"header": header("s-sub", 3000, json!({
                "parentSession": "s-current", "origin": "subagent"
            }))},
        ]}),
    );
    let model = Model::new("s-current", "/work");
    let mut picker = tree_picker(&host, &model).expect("tree picker");
    assert_eq!(picker.rows.len(), 3);
    let fork = picker
        .rows
        .iter()
        .find(|row| row.value == "s-fork")
        .expect("fork row");
    assert!(fork.tree.as_ref().expect("tree").fork);
    assert!(fork.detail.contains("[fork]"));
    let subagent = picker
        .rows
        .iter()
        .find(|row| row.value == "s-sub")
        .expect("subagent row");
    let tree = subagent.tree.as_ref().expect("tree");
    assert!(tree.subagent);
    assert!(!tree.fork, "a subagent child is not a fork");
    assert!(subagent.detail.contains("[subagent]"));
    assert!(!subagent.detail.contains("[fork]"));
    picker.cycle_tree_filter_forward();
    assert!(
        !picker.rows.iter().any(|row| row.value == "s-sub"),
        "No subagents hides the subagent child"
    );
    picker.cycle_tree_filter_forward();
    assert_eq!(
        picker
            .rows
            .iter()
            .map(|row| row.value.as_str())
            .collect::<Vec<_>>(),
        vec!["s-fork"],
        "Forks keeps only non-subagent forks"
    );
}

#[test]
fn tree_picker_reports_a_listing_without_sessions() {
    let link = FakeLink::default();
    let host = HostLink::new(host_exports(&link));
    link.script(
        fr_wire::services::session_persistence::SERVICE_NAME,
        fr_wire::services::session_persistence::METHOD_PERSISTED_LIST,
        json!({}),
    );
    let model = Model::new("s-current", "/work");
    let error = tree_picker(&host, &model).expect_err("malformed listing must surface");
    assert!(error.contains("sessions array"), "{error}");
}

#[test]
fn tree_picker_marks_the_100_session_cap_as_truncated() {
    let link = FakeLink::default();
    let host = HostLink::new(host_exports(&link));
    let sessions: Vec<Value> = (0..103)
        .map(|index| {
            json!({"header": {
                "version": 4,
                "id": format!("s-{index:03}"),
                "createdAt": index + 1,
                "cwd": "/work",
                "isSeeded": false,
            }})
        })
        .collect();
    link.script(
        fr_wire::services::session_persistence::SERVICE_NAME,
        fr_wire::services::session_persistence::METHOD_PERSISTED_LIST,
        json!({"sessions": sessions}),
    );
    let model = Model::new("s-current", "/work");
    let picker = tree_picker(&host, &model).expect("tree picker");
    assert_eq!(picker.rows.len(), 101, "100 sessions plus one notice row");
    let last = picker.rows.last().expect("notice row");
    assert!(last.disabled);
    assert!(
        last.label.contains("3 more sessions not shown"),
        "{}",
        last.label
    );
}

#[test]
fn tree_picker_marks_title_lookup_failures() {
    let link = FakeLink::default();
    let host = HostLink::new(host_exports(&link));
    link.script(
        fr_wire::services::session_persistence::SERVICE_NAME,
        fr_wire::services::session_persistence::METHOD_PERSISTED_LIST,
        json!({"sessions": [
            {"header": {
                "version": 4, "id": "s-child", "createdAt": 1000,
                "cwd": "/work", "isSeeded": false,
            }},
        ]}),
    );
    link.fail_with(
        super::PROJECTION_CACHE_SERVICE,
        super::PROJECTION_CACHE_GET_PROJECTIONS_FROM_CACHE,
        "cache down",
    );
    let model = Model::new("s-current", "/work");
    let picker = tree_picker(&host, &model).expect("tree picker");
    assert_eq!(picker.rows.len(), 1);
    let row = &picker.rows[0];
    assert_eq!(row.label, "(untitled)");
    assert!(row.detail.contains("title lookup failed"), "{}", row.detail);
    assert!(row.detail.contains("cache down"), "{}", row.detail);
    assert!(!row.tree.as_ref().expect("tree").named);
}

#[test]
fn resume_picker_reports_a_listing_without_sessions() {
    let link = FakeLink::default();
    let host = HostLink::new(host_exports(&link));
    link.script(
        fr_wire::services::session_persistence::SERVICE_NAME,
        fr_wire::services::session_persistence::METHOD_PERSISTED_LIST,
        json!({"error": "listing failed"}),
    );
    let model = Model::new("s-current", "/work");
    let error = resume_picker(&host, &model).expect_err("malformed listing must surface");
    assert!(
        error.contains("session listing failed: listing failed"),
        "{error}"
    );
}

#[test]
fn resume_picker_marks_title_lookup_failures() {
    let link = FakeLink::default();
    let host = HostLink::new(host_exports(&link));
    link.script(
        fr_wire::services::session_persistence::SERVICE_NAME,
        fr_wire::services::session_persistence::METHOD_PERSISTED_LIST,
        json!({"sessions": [
            {"header": {
                "version": 4, "id": "s-child", "createdAt": 1000,
                "cwd": "/work", "isSeeded": false,
            }},
        ]}),
    );
    link.fail_with(
        super::PROJECTION_CACHE_SERVICE,
        super::PROJECTION_CACHE_GET_PROJECTIONS_FROM_CACHE,
        "cache down",
    );
    let model = Model::new("s-current", "/work");
    let picker = resume_picker(&host, &model).expect("resume picker");
    assert_eq!(picker.rows.len(), 1);
    let row = &picker.rows[0];
    assert_eq!(row.label, "(untitled)");
    assert!(row.detail.contains("title lookup failed"), "{}", row.detail);
    assert!(row.detail.contains("cache down"), "{}", row.detail);
}
