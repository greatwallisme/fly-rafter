use super::{Block, Model, ToolCard};
use fr_wire::content::RawObject;
use fr_wire::event::{SessionEvent, SessionEventData, ToolCallData, event_type};
use fr_wire::ids::ToolCallId;
use serde_json::json;

fn event(seq: u64, data: SessionEventData) -> SessionEvent {
    SessionEvent {
        seq: fr_wire::ids::SessionSeq::new(seq).expect("seq in range"),
        time: i64::try_from(seq).unwrap_or(0),
        data,
        ignorable: None,
        surface_op: None,
        source_event_seqs: None,
    }
}

/// One durable `agent/inbox/spliced` event over its wire payload.
fn spliced(seq: u64, data: &serde_json::Value) -> SessionEvent {
    event(
        seq,
        SessionEventData::Unknown(fr_wire::event::UnknownEventData {
            type_name: "agent/inbox/spliced".to_owned(),
            data: data.as_object().expect("splice payload").clone(),
        }),
    )
}

/// One direct-user message envelope with the given id and text.
fn user_message(id: &str, text: &str) -> fr_wire::message::Message {
    fr_wire::message::Message::Known(Box::new(fr_wire::message::KnownMessage::User {
        id: fr_wire::ids::MessageId::new(id),
        content: vec![fr_wire::content::ContentBlock::Known(
            fr_wire::content::KnownContentBlock::Text {
                text: text.to_owned(),
            },
        )],
        source: fr_wire::message::MessageSource::Known(
            fr_wire::message::KnownMessageSource::User {
                extra: fr_wire::content::RawObject::new(),
            },
        ),
        extra: fr_wire::content::RawObject::new(),
    }))
}

/// One turn/end event with the given reason.
fn turn_end(seq: u64, reason: fr_wire::event::TurnEndReason) -> SessionEvent {
    event(
        seq,
        SessionEventData::TurnEnd(fr_wire::event::TurnEndData {
            turn: 1,
            reason,
            extra: RawObject::new(),
        }),
    )
}

#[test]
fn tool_calls_fold_into_cards_and_results_settle_them() {
    let mut model = Model::new("s", "/w");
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
    let Block::Tool(card) = &model.blocks[0] else {
        panic!("tool block");
    };
    assert_eq!(
        model.tool_status(card, card.created_ms),
        super::ToolStatus::Queued
    );
    assert_eq!(card.name, "bash");
}

#[test]
fn unknown_command_events_fold_into_command_rows() {
    let mut model = Model::new("s", "/w");
    let run = SessionEventData::Unknown(fr_wire::event::UnknownEventData {
        type_name: "command/run".to_owned(),
        data: json!({"commandId": "cmd-1", "name": "compact"})
            .as_object()
            .expect("object")
            .clone(),
    });
    model.apply_event(&event(1, run));
    let done = SessionEventData::Unknown(fr_wire::event::UnknownEventData {
        type_name: "command/done".to_owned(),
        data:
            json!({"commandId": "cmd-1", "kind": "success", "text": "No compactable history yet."})
                .as_object()
                .expect("object")
                .clone(),
    });
    model.apply_event(&event(2, done));
    assert!(matches!(model.blocks[0], Block::Command { .. }));
    // The outcome renders once, inside the command row — not also as a
    // standalone notice (the dsh command node carries its own outcome).
    assert_eq!(model.blocks.len(), 1, "the done text is not duplicated");
    assert!(
        matches!(
            &model.blocks[0],
            Block::Command { done: Some(notice), .. }
                if notice.text == "No compactable history yet."
        ),
        "the success text lands in the command row"
    );
}

#[test]
fn goal_change_events_drive_the_footer_phase() {
    fn goal_change(seq: u64, operation: &str, phase: Option<&str>) -> SessionEvent {
        let data = phase.map_or_else(
            || {
                json!({
                    "kind": "goal/change",
                    "version": 1,
                    "operation": operation,
                    "cleared": { "id": "g1", "revision": seq },
                    "clearedAt": seq,
                })
            },
            |phase| {
                json!({
                    "kind": "goal/change",
                    "version": 1,
                    "operation": operation,
                    "goal": {
                        "id": "g1",
                        "revision": seq,
                        "objective": "ship",
                        "phase": phase,
                        "maxGoalRounds": 5,
                    },
                    "roundsStarted": 0,
                    "createdAt": 1,
                    "updatedAt": seq,
                })
            },
        );
        event(
            seq,
            SessionEventData::Unknown(fr_wire::event::UnknownEventData {
                type_name: "goal/change".to_owned(),
                data: data.as_object().expect("change payload").clone(),
            }),
        )
    }

    let mut model = Model::new("s", "/w");
    model.apply_event(&goal_change(1, "create", Some("active")));
    assert_eq!(model.goal_phase.as_deref(), Some("active"));
    model.apply_event(&goal_change(2, "pause", Some("paused")));
    assert_eq!(model.goal_phase.as_deref(), Some("paused"));
    model.apply_event(&goal_change(3, "resume", Some("active")));
    assert_eq!(model.goal_phase.as_deref(), Some("active"));
    model.apply_event(&goal_change(4, "complete", Some("complete")));
    assert_eq!(model.goal_phase.as_deref(), Some("complete"));
    model.apply_event(&goal_change(5, "clear", None));
    assert_eq!(model.goal_phase, None, "clear removes the footer phase");

    let events = [
        goal_change(1, "create", Some("active")),
        goal_change(2, "pause", Some("paused")),
    ];
    model.resync(&events).expect("resync");
    assert_eq!(
        model.goal_phase.as_deref(),
        Some("paused"),
        "a log replay re-derives the footer phase"
    );
}

#[test]
fn compaction_lifecycle_toggles_the_compacting_flag() {
    let mut model = Model::new("s", "/w");
    assert!(!model.compacting);
    let start = SessionEventData::Unknown(fr_wire::event::UnknownEventData {
        type_name: "compaction/start".to_owned(),
        data: json!({"compactionId": "c1", "turn": null})
            .as_object()
            .expect("object")
            .clone(),
    });
    model.apply_event(&event(1, start));
    assert!(model.compacting, "an open transaction flags compacting");
    assert_eq!(
        model.activity_elapsed_ms(60_001),
        Some(60_000),
        "the activity clock starts at compaction/start"
    );
    let end = SessionEventData::Unknown(fr_wire::event::UnknownEventData {
        type_name: "compaction/end".to_owned(),
        data: json!({"compactionId": "c1", "turn": null})
            .as_object()
            .expect("object")
            .clone(),
    });
    model.apply_event(&event(2, end));
    assert!(!model.compacting, "the end event clears the flag");
    assert_eq!(
        model.activity_elapsed_ms(60_001),
        None,
        "the end event clears the activity clock"
    );
    // A resync replay re-derives the flag from the durable log.
    model.apply_event(&event(
        3,
        SessionEventData::Unknown(fr_wire::event::UnknownEventData {
            type_name: "compaction/start".to_owned(),
            data: json!({"compactionId": "c2", "turn": null})
                .as_object()
                .expect("object")
                .clone(),
        }),
    ));
    assert!(model.compacting);
    model.reset_log_derived();
    assert!(!model.compacting, "the reset clears lifecycle state");
}

#[test]
fn event_type_names_are_available_for_producers() {
    // The model folds by the wire names; the constant table stays the
    // single source (a typo would surface here).
    assert_eq!(event_type::TOOL_CALL, "tool/call");
}

#[test]
fn injected_context_folds_into_a_collapsed_context_card() {
    let mut model = Model::new("s", "/w");
    model.enqueue("m-1", "queued one");
    let message =
        fr_wire::message::Message::Known(Box::new(fr_wire::message::KnownMessage::User {
            id: fr_wire::ids::MessageId::new("m-1"),
            content: vec![fr_wire::content::ContentBlock::Known(
                fr_wire::content::KnownContentBlock::Text {
                    text: "Current runtime context. This snapshot supersedes earlier snapshots."
                        .to_owned(),
                },
            )],
            source: fr_wire::message::MessageSource::Other(
                json!({"kind": "runtime-context", "form": "snapshot"})
                    .as_object()
                    .expect("object")
                    .clone(),
            ),
            extra: fr_wire::content::RawObject::new(),
        }));
    model.apply_event(&event(1, SessionEventData::UserMessage(message)));
    assert!(
        model
            .blocks
            .iter()
            .all(|block| !matches!(block, Block::User(_))),
        "an injected context message never renders as a user prompt"
    );
    let Block::Context(card) = &model.blocks[0] else {
        panic!("context block");
    };
    assert_eq!(card.label, "runtime-context");
    assert!(!card.expanded, "context cards start collapsed");
    assert_eq!(model.queue.len(), 1, "the queued preview survives");
}

#[test]
fn a_direct_prompt_folds_into_a_user_block_and_pops_the_queue() {
    let mut model = Model::new("s", "/w");
    model.enqueue("m-2", "queued one");
    let message =
        fr_wire::message::Message::Known(Box::new(fr_wire::message::KnownMessage::User {
            id: fr_wire::ids::MessageId::new("m-2"),
            content: vec![fr_wire::content::ContentBlock::Known(
                fr_wire::content::KnownContentBlock::Text {
                    text: "hello".to_owned(),
                },
            )],
            source: fr_wire::message::MessageSource::Known(
                fr_wire::message::KnownMessageSource::User {
                    extra: fr_wire::content::RawObject::new(),
                },
            ),
            extra: fr_wire::content::RawObject::new(),
        }));
    model.apply_event(&event(1, SessionEventData::UserMessage(message)));
    assert_eq!(model.blocks, vec![Block::User("hello".to_owned())]);
    assert!(model.queue.is_empty(), "the queued preview is consumed");
}

/// The preview retires through the durable inbox splices: a claim
/// marks the row, an admission retires it, a turn end retires a
/// claim it never admitted (the failing pre-request turn), and a
/// canceled splice retires its row at once. Foreign inbox messages
/// ride the same mirror without touching the preview (the mirror
/// maps positions back to ids, so a removal never guesses by text).
#[test]
fn claimed_preview_rows_clear_when_the_turn_ends_without_admission() {
    let mut model = Model::new("s", "/w");
    model.enqueue("m-1", "hello");
    model.enqueue("m-2", "later");
    model.apply_event(&spliced(
        1,
        &json!({"target": "next-turn", "start": 0, "inserted": [{"id": "m-1"}]}),
    ));
    model.apply_event(&spliced(
        2,
        &json!({"target": "next-turn", "start": 1, "inserted": [{"id": "m-2"}]}),
    ));
    model.apply_event(&spliced(
        3,
        &json!({"target": "next-turn", "start": 0, "removedCount": 1, "inserted": []}),
    ));
    assert!(model.queue[0].claimed, "the claim marks the row");
    assert!(!model.queue[1].claimed, "an unclaimed row stays queued");

    let reason: fr_wire::event::TurnEndReason = serde_json::from_value(json!({
        "kind": "error",
        "error": {"message": "boom", "code": "UNKNOWN"},
    }))
    .expect("turn end reason");
    model.apply_event(&turn_end(4, reason));
    assert_eq!(model.queue.len(), 1, "the dead claim leaves the preview");
    assert_eq!(model.queue[0].id, "m-2");

    // A claim followed by admission retires the row at the admission.
    model.apply_event(&spliced(
        5,
        &json!({"target": "next-turn", "start": 0, "removedCount": 1, "inserted": []}),
    ));
    assert!(model.queue[0].claimed);
    model.apply_event(&event(
        6,
        SessionEventData::UserMessage(user_message("m-2", "later")),
    ));
    assert!(model.queue.is_empty(), "the admission consumes the preview");

    // A canceled removal retires its row immediately.
    model.enqueue("m-3", "gone");
    model.apply_event(&spliced(
        7,
        &json!({"target": "next-turn", "start": 0, "inserted": [{"id": "m-3"}]}),
    ));
    model.apply_event(&spliced(
        8,
        &json!({"target": "next-turn", "start": 0, "removedCount": 1,
               "inserted": [], "outcome": "canceled"}),
    ));
    assert!(
        model.queue.is_empty(),
        "a canceled splice drops the preview row"
    );

    // A foreign message (no preview row) never shrinks the preview.
    model.enqueue("m-4", "mine");
    model.apply_event(&spliced(
        9,
        &json!({"target": "next-turn", "start": 0, "inserted": [{"id": "notice-1"}]}),
    ));
    model.apply_event(&spliced(
        10,
        &json!({"target": "next-turn", "start": 0, "removedCount": 1, "inserted": []}),
    ));
    assert_eq!(model.queue.len(), 1, "a claimed notice never pops a row");
    assert!(!model.queue[0].claimed);

    // A replace-in-place splice reinserts the same id: the row stays
    // queued (the replacement updates a pending submission in place).
    model.enqueue("m-5", "pending");
    model.apply_event(&spliced(
        11,
        &json!({"target": "next-turn", "start": 0, "inserted": [{"id": "m-5"}]}),
    ));
    model.apply_event(&spliced(
        12,
        &json!({"target": "next-turn", "start": 0, "removedCount": 1,
               "inserted": [{"id": "m-5"}]}),
    ));
    assert!(!model.queue[1].claimed, "a replace keeps the row queued");
}

#[test]
fn resync_rebuilds_the_transcript_without_double_counting() {
    use fr_wire::event::TurnStartData;
    let events = vec![
        event(
            0,
            SessionEventData::TurnStart(TurnStartData {
                turn: 1,
                extra: RawObject::new(),
            }),
        ),
        event(1, SessionEventData::UserMessage(user_message("u-1", "hi"))),
        turn_end(
            2,
            fr_wire::event::TurnEndReason::Known(fr_wire::event::TurnEndReasonKind::Completed),
        ),
    ];
    let mut model = Model::new("s", "/w");
    model.input = "in-progress draft".to_owned();
    model.history.push("earlier".to_owned());
    // Park the view off the bottom (auto-follow disarmed) so the scroll
    // offset must survive the replay rather than snapping to the tail.
    model.follow = false;
    model.scroll = 3;
    // Fold the first two events, then resync over the whole log: the
    // transcript must not duplicate the user block, and UI-local state
    // (input, scroll, history) must survive.
    model.apply_event(&events[0]);
    model.apply_event(&events[1]);
    assert_eq!(model.blocks, vec![Block::User("hi".to_owned())]);
    model.resync(&events).expect("resync");
    assert_eq!(
        model.blocks,
        vec![Block::User("hi".to_owned())],
        "the user block is rebuilt once, not appended twice"
    );
    assert_eq!(model.input, "in-progress draft", "local input survives");
    assert_eq!(model.scroll, 3, "scroll offset survives");
    assert_eq!(
        model.history,
        vec!["earlier".to_owned()],
        "history survives"
    );
    assert_eq!(model.turn, 1, "the turn counter is rebuilt from the log");
    assert!(!model.running, "the closed turn leaves the model idle");
}

#[test]
fn assistant_tool_call_blocks_stay_out_of_the_prose() {
    let mut model = Model::new("s", "/w");
    let message =
        fr_wire::message::Message::Known(Box::new(fr_wire::message::KnownMessage::Assistant {
            id: fr_wire::ids::MessageId::new("m-3"),
            content: vec![
                fr_wire::content::ContentBlock::Known(fr_wire::content::KnownContentBlock::Text {
                    text: "Running the check now.".to_owned(),
                }),
                fr_wire::content::ContentBlock::Known(
                    fr_wire::content::KnownContentBlock::ToolCall {
                        id: fr_wire::ids::ToolCallId("c-1".to_owned()),
                        name: "bash".to_owned(),
                        arguments: "{}".to_owned(),
                    },
                ),
            ],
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
    model.apply_event(&event(
        1,
        SessionEventData::AssistantMessage(fr_wire::event::AssistantMessageData {
            turn: 1,
            step: 1,
            message,
            stream: Vec::new(),
            usage: None,
            interrupted: None,
            extra: RawObject::new(),
        }),
    ));
    assert_eq!(
        model.blocks,
        vec![Block::Assistant("Running the check now.".to_owned())],
        "tool calls belong to the tool cards, not the prose"
    );
}

/// The agent-preset selection folds last-wins into the footer fact;
/// a permission preset and an agent preset are independent facts.
#[test]
fn agent_preset_selection_folds_and_moves_the_footer_segment() {
    let mut model = Model::new("s", "/w");
    assert!(model.agent_preset.is_none());
    model.apply_event(&event(
        1,
        SessionEventData::Unknown(fr_wire::event::UnknownEventData {
            type_name: "agent-preset/selected".to_owned(),
            data: serde_json::json!({ "agentPreset": "standard" })
                .as_object()
                .expect("payload")
                .clone(),
        }),
    ));
    assert_eq!(model.agent_preset.as_deref(), Some("standard"));
    // Last wins, and the permission preset is untouched.
    model.apply_event(&event(
        2,
        SessionEventData::Unknown(fr_wire::event::UnknownEventData {
            type_name: "agent-preset/selected".to_owned(),
            data: serde_json::json!({ "agentPreset": "ptc" })
                .as_object()
                .expect("payload")
                .clone(),
        }),
    ));
    assert_eq!(model.agent_preset.as_deref(), Some("ptc"));
    assert_eq!(model.preset, "workspace-write");
}

#[test]
fn the_latest_submitted_plan_wins_and_malformed_cards_are_ignored() {
    let mut model = Model::new("s", "/tmp");
    model.blocks.push(Block::Tool(ToolCard {
        call_id: "c1".to_owned(),
        name: "exit_plan_mode".to_owned(),
        arguments: serde_json::json!({
            "plan": "# First plan\n\n- step one",
        })
        .to_string(),
        created_ms: 1,
        started_ms: None,
        finished_ms: None,
        error: None,
        result: None,
        expanded: false,
    }));
    let first = model.latest_plan().expect("first plan");
    assert_eq!(first.title, "First plan");
    assert!(first.markdown.contains("- step one"));
    // A newer malformed call (no level-one heading, no plan string, or
    // invalid JSON) never shadows the last valid plan.
    for arguments in [
        serde_json::json!({"plan": "no heading"}).to_string(),
        serde_json::json!({"plan": "## second level"}).to_string(),
        serde_json::json!({"plan": 3}).to_string(),
        "not json".to_owned(),
    ] {
        model.blocks.push(Block::Tool(ToolCard {
            call_id: "c2".to_owned(),
            name: "exit_plan_mode".to_owned(),
            arguments,
            created_ms: 2,
            started_ms: None,
            finished_ms: None,
            error: None,
            result: None,
            expanded: false,
        }));
        assert_eq!(
            model.latest_plan().expect("the valid plan survives").title,
            "First plan"
        );
    }
    // A newer valid plan replaces it.
    model.blocks.push(Block::Tool(ToolCard {
        call_id: "c3".to_owned(),
        name: "exit_plan_mode".to_owned(),
        arguments: serde_json::json!({"plan": "# Second plan\ntext"}).to_string(),
        created_ms: 3,
        started_ms: None,
        finished_ms: None,
        error: None,
        result: None,
        expanded: false,
    }));
    assert_eq!(model.latest_plan().expect("latest").title, "Second plan");
}
#[test]
fn retry_and_compaction_events_feed_the_status_border() {
    let mut model = Model::new("s", "/work");
    let mut retry = event(
        10,
        SessionEventData::Unknown(fr_wire::event::UnknownEventData {
            type_name: "llm/retry".to_owned(),
            data: json!({
                "retryId": "r1",
                "turn": 1,
                "step": 1,
                "provider": "p",
                "mode": "normal",
                "policyKey": "k",
                "retry": 2,
                "maxRetries": 5,
                "delayMs": 4000.0,
                "failure": {}
            })
            .as_object()
            .expect("retry payload")
            .clone(),
        }),
    );
    retry.time = 1_000;
    model.apply_event(&retry);
    let status = model.retry.expect("retry status");
    assert_eq!(status.attempt, 2);
    assert_eq!(status.max, Some(5));
    assert_eq!(status.retry_at_ms, 5_000);
    assert!(
        model.blocks.is_empty(),
        "the retry wait is status-only, not a transcript notice"
    );
    model.apply_event(&event(
        11,
        SessionEventData::Unknown(fr_wire::event::UnknownEventData {
            type_name: "llm/retry-started".to_owned(),
            data: json!({"retryId": "r1", "turn": 1, "step": 1, "retry": 2})
                .as_object()
                .expect("started payload")
                .clone(),
        }),
    ));
    assert!(model.retry.is_none(), "retry-started clears the wait");
    model.apply_event(&event(
        12,
        SessionEventData::Unknown(fr_wire::event::UnknownEventData {
            type_name: "compaction/start".to_owned(),
            data: json!({"compactionId": "c1", "turn": null, "reason": "threshold"})
                .as_object()
                .expect("compaction payload")
                .clone(),
        }),
    ));
    assert!(model.compacting);
    assert_eq!(model.compaction_reason.as_deref(), Some("threshold"));
    model.apply_event(&event(
        13,
        SessionEventData::Unknown(fr_wire::event::UnknownEventData {
            type_name: "compaction/end".to_owned(),
            data: json!({"compactionId": "c1", "turn": null})
                .as_object()
                .expect("compaction payload")
                .clone(),
        }),
    ));
    assert!(!model.compacting);
    assert!(model.compaction_reason.is_none());
}

#[test]
#[expect(
    clippy::too_many_lines,
    reason = "the scenario builds a tool call, a usage-bearing assistant message and a foreign event"
)]
fn child_session_events_fold_into_live_progress_and_usage() {
    let mut model = Model::new("s", "/w");
    model.subagents.push(super::SubagentRow {
        id: "child-1".to_owned(),
        label: Some("worker".to_owned()),
        mode: "continuable".to_owned(),
        created_at: 1,
    });
    model.apply_subagent_start(&json!({
        "id": "child-1",
        "parent": "s",
        "local": true,
    }));
    assert_eq!(
        model
            .subagent_progress("child-1")
            .map(|row| row.activity.as_str()),
        Some("starting")
    );
    model.apply_child_event(
        "child-1",
        &event(
            1,
            SessionEventData::ToolCall(ToolCallData {
                turn: 1,
                step: 1,
                call_id: ToolCallId("c1".to_owned()),
                name: "bash".to_owned(),
                arguments: json!({"command": "cargo test -p fr-tui"}).to_string(),
                extra: RawObject::new(),
            }),
        ),
    );
    let progress = model.subagent_progress("child-1").expect("child progress");
    assert!(
        progress.activity.contains("bash: cargo test -p fr-tui"),
        "{}",
        progress.activity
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
                    extra: RawObject::new(),
                },
            ),
            extra: RawObject::new(),
        }));
    model.apply_child_event(
        "child-1",
        &event(
            2,
            SessionEventData::AssistantMessage(fr_wire::event::AssistantMessageData {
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
                extra: RawObject::new(),
            }),
        ),
    );
    let progress = model.subagent_progress("child-1").expect("child progress");
    assert_eq!(progress.input_tokens, 120);
    assert_eq!(progress.output_tokens, 30);
    assert_eq!(progress.cache_read_tokens, 40);
    assert_eq!(progress.cache_write_tokens, 7);
    assert!(
        progress.activity.contains("assistant: all green"),
        "{}",
        progress.activity
    );
    // A foreign session's event never enters this parent's progress map.
    model.apply_child_event(
        "foreign",
        &event(
            3,
            SessionEventData::TurnEnd(fr_wire::event::TurnEndData {
                turn: 1,
                reason: fr_wire::event::TurnEndReason::Known(
                    fr_wire::event::TurnEndReasonKind::Completed,
                ),
                extra: RawObject::new(),
            }),
        ),
    );
    assert!(model.subagent_progress("foreign").is_none());
    model.apply_subagent_end(&json!({
        "id": "child-1",
        "parent": "s",
        "stopReason": "completed",
    }));
    assert_eq!(model.running_delegations().len(), 0);
    assert!(
        model
            .subagent_progress("child-1")
            .expect("child progress")
            .activity
            .contains("finished: completed")
    );
}

#[test]
fn subagent_progress_for_card_joins_text_and_json_activation_results() {
    let mut model = Model::new("s", "/w");
    model.subagents.push(super::SubagentRow {
        id: "child-1".to_owned(),
        label: Some("worker".to_owned()),
        mode: "continuable".to_owned(),
        created_at: 1,
    });
    model.apply_subagent_start(&json!({
        "id": "child-1",
        "parent": "s",
        "local": true,
    }));
    model.apply_child_event(
        "child-1",
        &event(
            1,
            SessionEventData::ToolCall(ToolCallData {
                turn: 1,
                step: 1,
                call_id: ToolCallId("c1".to_owned()),
                name: "bash".to_owned(),
                arguments: json!({"command": "ls"}).to_string(),
                extra: RawObject::new(),
            }),
        ),
    );
    let mut card = super::ToolCard {
        call_id: "call-1".to_owned(),
        name: "subagent".to_owned(),
        arguments: "{}".to_owned(),
        created_ms: 1,
        started_ms: None,
        finished_ms: None,
        error: None,
        result: Some("started subagent child-1".to_owned()),
        expanded: false,
    };
    assert_eq!(
        model
            .subagent_progress_for_card(&card)
            .map(|progress| progress.activity.as_str()),
        Some("bash: ls")
    );
    card.result = Some(json!({"kind": "activation", "subagentId": "child-1"}).to_string());
    assert!(model.subagent_progress_for_card(&card).is_some());
    card.result = Some(json!({"value": {"subagentId": "child-1"}}).to_string());
    assert!(model.subagent_progress_for_card(&card).is_some());
    card.name = "bash".to_owned();
    assert!(model.subagent_progress_for_card(&card).is_none());
}
#[test]
fn plain_transcript_strips_terminal_control_bytes() {
    let mut model = Model::new("s", "/work");
    model.blocks.push(Block::User("hello".to_owned()));
    model.blocks.push(Block::Tool(crate::model::ToolCard {
        call_id: "c1".to_owned(),
        name: "bash".to_owned(),
        arguments: "echo".to_owned(),
        created_ms: 0,
        started_ms: Some(0),
        finished_ms: Some(1),
        error: Some(false),
        result: Some("out\x1b]52;c;AAAA\x07".to_owned()),
        expanded: false,
    }));
    let transcript = model.plain_transcript();
    assert!(
        !transcript.contains("\x1b]52"),
        "tool output must not inject terminal escapes: {transcript:?}"
    );
    assert!(transcript.contains("out]52;c;AAAA"), "{transcript:?}");
    assert!(
        transcript.contains("\x1b]133;A\x07› hello"),
        "{transcript:?}"
    );
}
#[test]
fn descendant_refresh_preserves_terminal_status_and_cleared_rows() {
    let mut model = Model::new("s", "/w");
    model.apply_descendant_rows(&[json!({
        "kind":"child","id":"c1","label":"research","status":"running",
        "parent":"s","depth":1
    })]);
    model.apply_subagent_start(&json!({"id":"c1","parent":"s"}));
    model.apply_subagent_end(&json!({
        "id":"c1","parent":"s","stopReason":"error"
    }));
    assert_eq!(model.subagent_effective_status("c1"), "failed");
    assert_eq!(
        model
            .subagent_lineage("c1")
            .and_then(|lineage| lineage.detail.as_deref()),
        Some("error")
    );
    model.apply_descendant_rows(&[json!({
        "kind":"child","id":"c1","label":"research","status":"inactive",
        "parent":"s","depth":1
    })]);
    assert_eq!(model.subagent_effective_status("c1"), "failed");
    assert!(model.clear_finished_subagent("c1"));
    assert_eq!(model.subagents.len(), 0);
    assert!(!model.apply_descendant_rows(&[json!({
        "kind":"child","id":"c1","label":"research","status":"inactive",
        "parent":"s","depth":1
    })]));
    assert_eq!(model.subagents.len(), 0);

    model.apply_descendant_rows(&[json!({
        "kind":"child","id":"c2","label":"worker","status":"running",
        "parent":"s","depth":1
    })]);
    model.apply_subagent_end(&json!({
        "id":"c2","parent":"s","stopReason":"max-tokens"
    }));
    assert_eq!(model.subagent_effective_status("c2"), "failed");
}

#[test]
fn workflow_records_and_kernel_events_do_not_double_count_agents() {
    let mut model = Model::new("s", "/w");
    let start = json!({"runId": "wf-1", "name": "audit"});
    model.apply_workflow_record_start(start.as_object().expect("start map"), 1_000);
    model.apply_workflow_event(
        "workflow/start",
        &json!({"id": "wf-1", "meta": {"name": "audit"}}),
        1_000,
    );
    let record_start = json!({"runId": "wf-1", "seq": 1, "label": "one"});
    model.apply_workflow_record_agent_start(record_start.as_object().expect("map"), 2_000);
    model.apply_workflow_event(
        "workflow/agent-start",
        &json!({
            "info": {"id": "wf-1", "meta": {"name": "audit"}},
            "agent": {"seq": 1, "label": "one"},
        }),
        2_000,
    );
    let record_end = json!({"runId": "wf-1", "seq": 1, "outcome": "completed"});
    model.apply_workflow_record_agent_end(record_end.as_object().expect("map"), 3_000);
    model.apply_workflow_event(
        "workflow/agent-end",
        &json!({
            "info": {"id": "wf-1", "meta": {"name": "audit"}},
            "agent": {"seq": 1, "label": "one", "outcome": "completed"},
        }),
        3_000,
    );
    let run = &model.workflows[0];
    assert_eq!(run.agents_started, 1);
    assert_eq!(run.agents_done, 1);
    assert_eq!(run.agents_running, 0);
    assert_eq!(run.log.len(), 2, "each edge logs once: {:?}", run.log);
    assert!(run.log[0].contains("agent #1") && run.log[0].contains("started"));
    assert!(run.log[1].contains("agent #1") && run.log[1].contains("completed"));
}

#[test]
fn workflow_agent_end_before_start_does_not_desync_running_count() {
    let mut model = Model::new("s", "/w");
    let start = json!({"runId": "wf-1", "name": "audit"});
    model.apply_workflow_record_start(start.as_object().expect("start map"), 1_000);
    let record_end = json!({"runId": "wf-1", "seq": 1, "outcome": "completed"});
    model.apply_workflow_record_agent_end(record_end.as_object().expect("map"), 2_000);
    let record_start = json!({"runId": "wf-1", "seq": 1, "label": "one"});
    model.apply_workflow_record_agent_start(record_start.as_object().expect("map"), 3_000);
    let run = &model.workflows[0];
    assert_eq!(run.agents_started, 1);
    assert_eq!(run.agents_done, 1);
    assert_eq!(run.agents_running, 0);
    assert_eq!(run.log.len(), 2);
}

#[test]
fn workflow_agent_events_without_seq_do_not_collide() {
    let mut model = Model::new("s", "/w");
    let start = json!({"runId": "wf-1", "name": "audit"});
    model.apply_workflow_record_start(start.as_object().expect("start map"), 1_000);
    for label in ["one", "two"] {
        let record = json!({"runId": "wf-1", "label": label});
        model.apply_workflow_record_agent_start(record.as_object().expect("map"), 2_000);
    }
    let run = &model.workflows[0];
    assert_eq!(run.agents_started, 2);
    assert_eq!(run.agents_running, 2);
    assert_eq!(run.log.len(), 2);
}

#[test]
fn request_context_window_populates_the_footer_denominator() {
    let mut model = Model::new("s", "/work");
    model.apply_event(&event(
        1,
        SessionEventData::RequestContext(fr_wire::event::RequestContextData {
            provider: "p".to_owned(),
            model: "m".to_owned(),
            context_window: Some(200_000),
            system_prompt_update: None,
            extra: RawObject::new(),
        }),
    ));
    assert_eq!(model.ctx_window, 200_000);
    model.ctx_used = 50_000;
    let percent = model.context_percent().expect("ctx percent");
    assert!((percent - 25.0).abs() < 0.01, "{percent}");
}

#[test]
fn subagent_delivery_tracks_mode_queue_claim_and_failure() {
    use crate::model::QueueMode;
    let mut model = Model::new("s", "/w");
    model.record_subagent_delivery(
        "child",
        QueueMode::FollowUp,
        Some("m1".to_owned()),
        None,
        10,
    );
    let delivery = model.subagent_delivery("child").expect("delivery");
    assert_eq!(delivery.mode, QueueMode::FollowUp);
    assert_eq!(delivery.state, "queued");
    assert_eq!(delivery.message_id.as_deref(), Some("m1"));
    assert_eq!(delivery.label(), "follow-up queued");
    model.claim_subagent_delivery("child", 10);
    assert_eq!(
        model.subagent_delivery("child").expect("delivery").state,
        "claimed"
    );
    model.record_subagent_delivery(
        "child-2",
        QueueMode::Steer,
        None,
        Some("refused".to_owned()),
        20,
    );
    let failed = model.subagent_delivery("child-2").expect("failed");
    assert_eq!(failed.state, "failed");
    assert_eq!(failed.detail.as_deref(), Some("refused"));
    assert_eq!(failed.label(), "steering failed");
}

#[test]
fn subagent_start_preserves_delivery_and_failed_history_surfaces() {
    use crate::model::QueueMode;
    let mut model = Model::new("s", "/w");
    model.record_subagent_delivery(
        "child",
        QueueMode::FollowUp,
        Some("m1".to_owned()),
        None,
        10,
    );
    model.apply_subagent_start(&json!({ "id": "child", "parent": "s" }));
    assert_eq!(
        model.subagent_delivery("child").expect("delivery").state,
        "queued",
        "subagent/start on send must not erase the recorded delivery"
    );
    model.record_subagent_delivery("child", QueueMode::Steer, Some("m2".to_owned()), None, 20);
    model.apply_subagent_end(&json!({ "id": "child", "stopReason": "completed" }));
    assert_eq!(
        model.subagent_delivery("child").expect("latest").state,
        "sent",
        "the newest steer remains the latest delivery"
    );
    let failed = model
        .failed_subagent_delivery("child")
        .expect("earlier queued failure stays visible");
    assert_eq!(failed.mode, QueueMode::FollowUp);
    assert_eq!(failed.state, "failed");
    assert!(
        failed
            .detail
            .as_deref()
            .is_some_and(|detail| detail.contains("before consuming")),
        "{failed:?}"
    );
}
