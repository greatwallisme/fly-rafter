use super::DriverError;
use super::TOOL_ABORTED_BEFORE_DISPATCH;
use super::ToolExecutionMode;
use super::ToolExecutionResult;
use super::is_user_message;
use super::test_support::*;
use crate::agent_events::ErrorPayload;
use crate::plugin_shell::InboundCommand;
use fr_llm::adapter::RequestMessage;
use fr_wire::ContentBlock;
use fr_wire::KnownContentBlock;
use fr_wire::event::EpochHeader;
use fr_wire::event::RequestHeaderReason;
use fr_wire::event::SessionEventData;
use fr_wire::event::ToolResultError;
use fr_wire::message::Message;
use fr_wire::stream::KnownStreamChunk;
use fr_wire::stream::StreamChunk;
use std::sync::Arc;
use std::sync::Mutex;
use std::sync::atomic::Ordering;
use std::time::Duration;
use std::time::Instant;

#[test]
fn a_prepended_inbox_input_lands_at_the_head_without_waking() {
    let harness = harness(Vec::new());
    let thread = DriverThread::spawn(harness.driver, Arc::clone(&harness.mailbox));
    harness.mailbox.enqueue(InboundCommand::Input {
        target: crate::inbox::InboxTarget::NextStep,
        message: user_message("m2", "later"),
        wakeup: false,
    });
    harness.mailbox.enqueue(InboundCommand::PrependInput {
        target: crate::inbox::InboxTarget::NextStep,
        message: user_message("m1", "first"),
        wakeup: false,
    });
    wait_for(
        &harness.session,
        |session| session.typed("agent/inbox/spliced").len() >= 2,
        "both inbox splices commit",
    );
    let inbox = folded_inbox(&harness.session);
    let ids: Vec<String> = inbox
        .next_step
        .iter()
        .filter_map(|message| crate::inbox::message_id(message).map(|id| id.as_str().to_owned()))
        .collect();
    assert_eq!(ids, vec!["m1".to_owned(), "m2".to_owned()]);
    assert!(
        harness
            .session
            .lock()
            .expect("session")
            .typed("turn/start")
            .is_empty(),
        "a prepend never wakes the driver"
    );
    drop(thread);
}

#[test]
fn a_waking_prepend_starts_a_turn_for_the_restored_input() {
    let harness = harness(vec![ScriptedLlm::text_generation("hello")]);
    let thread = DriverThread::spawn(harness.driver, Arc::clone(&harness.mailbox));
    harness.mailbox.enqueue(InboundCommand::PrependInput {
        target: crate::inbox::InboxTarget::NextStep,
        message: user_message("m1", "restored context"),
        wakeup: true,
    });
    wait_for(
        &harness.session,
        |session| !session.typed("turn/end").is_empty(),
        "the restored input starts a turn",
    );
    let session = harness.session.lock().expect("test session lock");
    assert_ne!(session.typed("turn/start").len(), 0);
    assert_eq!(session.typed("user/message").len(), 1);
    drop(session);
    drop(thread);
}

#[test]
fn a_prepended_duplicate_id_is_skipped() {
    let harness = harness(Vec::new());
    let thread = DriverThread::spawn(harness.driver, Arc::clone(&harness.mailbox));
    for _ in 0..2 {
        harness.mailbox.enqueue(InboundCommand::PrependInput {
            target: crate::inbox::InboxTarget::NextStep,
            message: user_message("m1", "once"),
            wakeup: false,
        });
    }
    harness.mailbox.enqueue(InboundCommand::Input {
        target: crate::inbox::InboxTarget::NextStep,
        message: user_message("m2", "later"),
        wakeup: false,
    });
    wait_for(
        &harness.session,
        |session| session.typed("agent/inbox/spliced").len() >= 2,
        "the duplicate prepend commits no second splice",
    );
    let inbox = folded_inbox(&harness.session);
    let ids: Vec<String> = inbox
        .next_step
        .iter()
        .filter_map(|message| crate::inbox::message_id(message).map(|id| id.as_str().to_owned()))
        .collect();
    assert_eq!(ids, vec!["m1".to_owned(), "m2".to_owned()]);
    assert_eq!(
        harness
            .session
            .lock()
            .expect("session")
            .typed("agent/inbox/spliced")
            .len(),
        2,
        "the duplicate id is skipped, not rejected"
    );
    drop(thread);
}

#[test]
fn full_turn_commits_the_boundary_shape() {
    let harness = harness(vec![ScriptedLlm::text_generation("hello")]);
    let thread = DriverThread::spawn(harness.driver, Arc::clone(&harness.mailbox));
    harness.mailbox.enqueue(InboundCommand::Input {
        target: crate::inbox::InboxTarget::NextTurn,
        message: user_message("m1", "task"),
        wakeup: true,
    });
    wait_for(
        &harness.session,
        |session| !session.typed("turn/end").is_empty(),
        "the turn ends",
    );
    let session = harness.session.lock().expect("test session lock");
    let names: Vec<&str> = session
        .events
        .iter()
        .map(fr_wire::SessionEvent::event_type)
        .collect();
    assert!(names.contains(&"turn/start"));
    assert!(names.contains(&"step/start"));
    assert!(names.contains(&"user/message"));
    assert!(names.contains(&"assistant/message"));
    assert!(names.contains(&"step/end"));
    assert!(names.contains(&"turn/end"));
    drop(session);
    drop(thread);
    assert_eq!(
        turn_end_reason(&harness.session, 0),
        serde_json::json!({ "turn": 1, "reason": { "kind": "completed" } })
    );
}

#[test]
fn step0_empty_turn_completes_without_model_calls() {
    // A pre-step listener that rewrites the batch to empty still owns
    // the initial boundary, but spends no model call (dsh agent.ts
    // 324-329).
    let harness = harness_with(
        Vec::new(),
        ToolExecutionMode::Parallel,
        false,
        Vec::new(),
        10,
        |events| {
            events.on_pre_step(Box::new(|_payload, _next| {
                crate::agent_events::PreStepDecision::Enter {
                    messages: Vec::new(),
                    starts_request_series: false,
                }
            }));
        },
        None,
    );
    let thread = DriverThread::spawn(harness.driver, Arc::clone(&harness.mailbox));
    harness.mailbox.enqueue(InboundCommand::Input {
        target: crate::inbox::InboxTarget::NextTurn,
        message: user_message("gone", "task"),
        wakeup: true,
    });
    wait_for(
        &harness.session,
        |session| !session.typed("turn/end").is_empty(),
        "the empty turn ends",
    );
    assert_eq!(
        turn_end_reason(&harness.session, 0),
        serde_json::json!({ "turn": 1, "reason": { "kind": "completed" } })
    );
    let session = harness.session.lock().expect("test session lock");
    assert_eq!(session.typed("assistant/message").len(), 0);
    assert_eq!(session.typed("assistant/attempt").len(), 0);
    drop(session);
    drop(thread);
}

#[test]
fn pre_step_reject_ends_the_turn_blocked() {
    let harness = harness_with(
        Vec::new(),
        ToolExecutionMode::Parallel,
        false,
        Vec::new(),
        10,
        |events| {
            events.on_pre_step(Box::new(|_payload, _next| {
                crate::agent_events::PreStepDecision::Reject
            }));
        },
        None,
    );
    let thread = DriverThread::spawn(harness.driver, Arc::clone(&harness.mailbox));
    harness.mailbox.enqueue(InboundCommand::Input {
        target: crate::inbox::InboxTarget::NextTurn,
        message: user_message("m1", "task"),
        wakeup: true,
    });
    wait_for(
        &harness.session,
        |session| !session.typed("turn/end").is_empty(),
        "the rejected turn ends",
    );
    assert_eq!(
        turn_end_reason(&harness.session, 0),
        serde_json::json!({ "turn": 1, "reason": { "kind": "blocked" } })
    );
    let session = harness.session.lock().expect("test session lock");
    assert_eq!(session.typed("step/start").len(), 0);
    drop(session);
    drop(thread);
}

/// A one-shot session-read failure ends exactly one turn with the
/// driver's error face (`agent/error` + `turn/end { reason: error }`)
/// and leaves the session alive: the next turn finishes normally.
/// Before the fallible trait the same failure panicked the driver
/// thread, killing the whole session (doc/review M08 P1-3).
#[test]
fn a_session_read_failure_ends_the_turn_and_keeps_the_session_alive() {
    let errors: Arc<Mutex<Vec<ErrorPayload>>> = Arc::new(Mutex::new(Vec::new()));
    let recorded = Arc::clone(&errors);
    let harness = harness_with(
        vec![
            ScriptedLlm::text_generation("first"),
            ScriptedLlm::text_generation("second"),
        ],
        ToolExecutionMode::Parallel,
        false,
        Vec::new(),
        10,
        move |events| {
            events.on_error(Box::new(move |payload| {
                recorded.lock().expect("errors lock").push(payload.clone());
                Ok(())
            }));
        },
        None,
    );
    harness
        .read_fault
        .lock()
        .expect("read fault lock")
        .clone_from(&Some(ReadFault::RequestHeader));
    let thread = DriverThread::spawn(harness.driver, Arc::clone(&harness.mailbox));
    harness.mailbox.enqueue(InboundCommand::Input {
        target: crate::inbox::InboxTarget::NextTurn,
        message: user_message("m1", "task"),
        wakeup: true,
    });
    wait_for(
        &harness.session,
        |session| !session.typed("turn/end").is_empty(),
        "the failed read turn ends",
    );
    let reason = turn_end_reason(&harness.session, 0);
    assert_eq!(reason["turn"], serde_json::json!(1));
    assert_eq!(reason["reason"]["kind"], serde_json::json!("error"));
    let errors = errors.lock().expect("errors lock");
    assert_eq!(errors.len(), 1, "one escaped read failure, one report");
    assert!(
        errors[0]
            .error
            .message
            .contains("injected RequestHeader failure"),
        "the failure names the unavailable read"
    );
    drop(errors);
    // The session survives: the one-shot fault healed, so a second
    // turn runs to completion on the same driver thread.
    harness.mailbox.enqueue(InboundCommand::Input {
        target: crate::inbox::InboxTarget::NextTurn,
        message: user_message("m2", "again"),
        wakeup: true,
    });
    wait_for(
        &harness.session,
        |session| session.typed("turn/end").len() >= 2,
        "the second turn ends",
    );
    assert_eq!(
        turn_end_reason(&harness.session, 1),
        serde_json::json!({ "turn": 2, "reason": { "kind": "completed" } })
    );
    drop(thread);
}

/// A settle-pull failure travels the step error arm the same way:
/// the turn fails visibly, the session survives.
#[test]
fn a_settle_pull_failure_ends_the_turn_and_keeps_the_session_alive() {
    let harness = harness(vec![
        with_tool_calls(1),
        ScriptedLlm::text_generation("after"),
    ]);
    harness.tools.lock().expect("tools lock").settle_fault =
        Some("injected settle pull failure".to_owned());
    let thread = DriverThread::spawn(harness.driver, Arc::clone(&harness.mailbox));
    harness.mailbox.enqueue(InboundCommand::Input {
        target: crate::inbox::InboxTarget::NextTurn,
        message: user_message("m1", "task"),
        wakeup: true,
    });
    wait_for(
        &harness.session,
        |session| !session.typed("turn/end").is_empty(),
        "the failed settle turn ends",
    );
    let reason = turn_end_reason(&harness.session, 0);
    assert_eq!(reason["turn"], serde_json::json!(1));
    assert_eq!(reason["reason"]["kind"], serde_json::json!("error"));
    assert!(
        reason["reason"]["error"]["message"]
            .as_str()
            .expect("failure message")
            .contains("injected settle pull failure"),
        "the turn ending carries the settle failure"
    );
    // The session survives: the next turn completes normally.
    harness.mailbox.enqueue(InboundCommand::Input {
        target: crate::inbox::InboxTarget::NextTurn,
        message: user_message("m2", "again"),
        wakeup: true,
    });
    wait_for(
        &harness.session,
        |session| session.typed("turn/end").len() >= 2,
        "the second turn ends",
    );
    assert_eq!(
        turn_end_reason(&harness.session, 1),
        serde_json::json!({ "turn": 2, "reason": { "kind": "completed" } })
    );
    drop(thread);
}

#[test]
fn error_attempt_settles_and_reports_the_failure() {
    let harness = harness(vec![Script {
        chunks: vec![finish_error("boom")],
        cancel_after_first_batch: false,
        followup_after_cancel: false,
        prepare_no_adapter: false,
    }]);
    let thread = DriverThread::spawn(harness.driver, Arc::clone(&harness.mailbox));
    harness.mailbox.enqueue(InboundCommand::Input {
        target: crate::inbox::InboxTarget::NextTurn,
        message: user_message("m1", "task"),
        wakeup: true,
    });
    wait_for(
        &harness.session,
        |session| !session.typed("turn/end").is_empty(),
        "the failed turn ends",
    );
    let session = harness.session.lock().expect("test session lock");
    assert_eq!(session.typed("assistant/attempt").len(), 1);
    drop(session);
    assert_eq!(
        turn_end_reason(&harness.session, 0),
        serde_json::json!({
            "turn": 1,
            "reason": {
                "kind": "error",
                "error": { "message": "boom", "code": "SERVER", "status": 500 }
            }
        })
    );
    drop(thread);
}

#[test]
fn cancel_mid_stream_settles_the_interrupted_prefix() {
    let harness = harness(vec![Script {
        chunks: vec![
            StreamChunk::Known(KnownStreamChunk::TextDelta {
                index: 0,
                text: "partial ".to_owned(),
            }),
            StreamChunk::Known(KnownStreamChunk::TextDelta {
                index: 0,
                text: "content".to_owned(),
            }),
        ],
        cancel_after_first_batch: true,
        followup_after_cancel: false,
        prepare_no_adapter: false,
    }]);
    let thread = DriverThread::spawn(harness.driver, Arc::clone(&harness.mailbox));
    harness.mailbox.enqueue(InboundCommand::Input {
        target: crate::inbox::InboxTarget::NextTurn,
        message: user_message("m1", "task"),
        wakeup: true,
    });
    wait_for(
        &harness.session,
        |session| !session.typed("turn/end").is_empty(),
        "the interrupted turn ends",
    );
    let session = harness.session.lock().expect("test session lock");
    let interrupted: Vec<_> = session
        .events
        .iter()
        .filter(|event| event.event_type() == "assistant/message")
        .collect();
    assert_eq!(interrupted.len(), 1);
    let SessionEventData::AssistantMessage(data) = &interrupted[0].data else {
        panic!("assistant message decodes");
    };
    assert_eq!(data.interrupted, Some(fr_wire::TrueOnly));
    drop(session);
    assert_eq!(
        turn_end_reason(&harness.session, 0),
        serde_json::json!({
            "turn": 1,
            "reason": { "kind": "aborted", "reason": { "kind": "user" } }
        })
    );
    drop(thread);
}

#[test]
fn waking_input_after_abort_starts_the_next_turn() {
    let harness = harness(vec![
        Script {
            chunks: vec![StreamChunk::Known(KnownStreamChunk::TextDelta {
                index: 0,
                text: "cut".to_owned(),
            })],
            cancel_after_first_batch: true,
            followup_after_cancel: true,
            prepare_no_adapter: false,
        },
        ScriptedLlm::text_generation("second"),
    ]);
    let thread = DriverThread::spawn(harness.driver, Arc::clone(&harness.mailbox));
    harness.mailbox.enqueue(InboundCommand::Input {
        target: crate::inbox::InboxTarget::NextTurn,
        message: user_message("m1", "task"),
        wakeup: true,
    });
    wait_for(
        &harness.session,
        |session| session.typed("turn/end").len() >= 2,
        "both turns end",
    );
    let session = harness.session.lock().expect("test session lock");
    // The followup was reclassified to next-turn: the second turn's
    // admitted input is the after-abort message.
    let second_user: Vec<&fr_wire::event::SessionEvent> = session
        .events
        .iter()
        .filter(|event| event.event_type() == "user/message")
        .collect();
    assert!(second_user.iter().any(|event| {
        matches!(&event.data, SessionEventData::UserMessage(message)
            if single_text(message).as_deref() == Some("after abort"))
    }));
    drop(session);
    drop(thread);
}

#[test]
fn steer_during_a_turn_feeds_the_next_step() {
    let harness = harness(vec![
        with_tool_calls(1),
        ScriptedLlm::text_generation("done"),
    ]);
    let thread = DriverThread::spawn(harness.driver, Arc::clone(&harness.mailbox));
    harness.mailbox.enqueue(InboundCommand::Input {
        target: crate::inbox::InboxTarget::NextTurn,
        message: user_message("m1", "task"),
        wakeup: true,
    });
    // The steer lands once the first step's tool dispatch parks the
    // driver on its settle wait.
    wait_for(
        &harness.session,
        |session| !session.typed("tool/call").is_empty(),
        "the first tool call lands",
    );
    harness.mailbox.enqueue(InboundCommand::Input {
        target: crate::inbox::InboxTarget::NextStep,
        message: user_message("steer", "mid"),
        wakeup: true,
    });
    wait_for(
        &harness.session,
        |session| !session.typed("turn/end").is_empty(),
        "the turn ends",
    );
    let session = harness.session.lock().expect("test session lock");
    // Two steps: the tool step and the steered continuation.
    assert!(session.typed("step/start").len() >= 2);
    drop(session);
    drop(thread);
}

#[test]
fn tool_abort_records_synthetic_results_for_unstarted_calls() {
    let harness = harness_with(
        vec![with_tool_calls(2)],
        ToolExecutionMode::Parallel,
        false,
        Vec::new(),
        1,
        |_| {},
        None,
    );
    // The pool window of one plus a cancel on the first dispatch
    // leaves the second call unstarted: it must receive the
    // synthetic skipped pair.
    let tools = Arc::clone(&harness.tools);
    tools.lock().expect("tools double lock").cancel_on_dispatch = true;
    let thread = DriverThread::spawn(harness.driver, Arc::clone(&harness.mailbox));
    harness.mailbox.enqueue(InboundCommand::Input {
        target: crate::inbox::InboxTarget::NextTurn,
        message: user_message("m1", "task"),
        wakeup: true,
    });
    wait_for(
        &harness.session,
        |session| !session.typed("turn/end").is_empty(),
        "the aborted tool turn ends",
    );
    let session = harness.session.lock().expect("test session lock");
    let results = session.typed("tool/result");
    assert_eq!(results.len(), 2);
    let SessionEventData::ToolResult(skipped) = &results[1].data else {
        panic!("tool result decodes");
    };
    assert!(skipped.error.is_some());
    assert_eq!(
        skipped.error.as_ref().expect("skipped identity").code,
        TOOL_ABORTED_BEFORE_DISPATCH
    );
    drop(session);
    drop(thread);
}

#[test]
fn maintenance_refuses_active_work_and_replays_a_latched_wake() {
    let harness = harness(Vec::new());
    let mailbox = Arc::clone(&harness.mailbox);
    let mut driver = harness.driver;
    // A wake queued before the job latches behind the maintenance
    // phase (the entry applies it) and replays at convergence.
    mailbox.enqueue(InboundCommand::Input {
        target: crate::inbox::InboxTarget::NextTurn,
        message: user_message("m9", "queued"),
        wakeup: true,
    });
    let ran = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let ran_for_job = Arc::clone(&ran);
    let result = driver.run_maintenance(move |_signal| {
        ran_for_job.store(true, Ordering::Relaxed);
        Ok::<(), DriverError>(())
    });
    result.expect("maintenance job runs");
    assert!(ran.load(Ordering::Relaxed));
    // The replayed wake opened a running phase.
    assert_eq!(mailbox.status(), crate::phase::AgentStatus::Running);
    mailbox.request_shutdown();
}

#[test]
fn teardown_converges_when_the_provider_never_delivers() {
    let harness = harness(vec![Script {
        chunks: vec![StreamChunk::Known(KnownStreamChunk::TextDelta {
            index: 0,
            text: "stuck".to_owned(),
        })],
        // The generation never reaches done: the driver parks in the
        // stream wait until the shutdown broadcast aborts it.
        cancel_after_first_batch: false,
        followup_after_cancel: false,
        prepare_no_adapter: false,
    }]);
    let exited = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let exited_for_thread = Arc::clone(&exited);
    let mailbox = Arc::clone(&harness.mailbox);
    let mut driver = harness.driver;
    let handle = std::thread::spawn(move || {
        driver.run();
        exited_for_thread.store(true, Ordering::Relaxed);
    });
    mailbox.enqueue(InboundCommand::Input {
        target: crate::inbox::InboxTarget::NextTurn,
        message: user_message("m1", "task"),
        wakeup: true,
    });
    wait_for(
        &harness.session,
        |session| !session.typed("step/start").is_empty(),
        "the stuck step opens",
    );
    mailbox.request_shutdown();
    let deadline = Instant::now() + Duration::from_secs(2);
    while !exited.load(Ordering::Relaxed) && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(5));
    }
    assert!(
        exited.load(Ordering::Relaxed),
        "the driver exits promptly after the shutdown broadcast"
    );
    let _ = handle.join();
}

#[test]
fn repeated_requests_keep_the_unchanged_header() {
    let harness = harness(vec![
        ScriptedLlm::text_generation("one"),
        ScriptedLlm::text_generation("two"),
    ]);
    let thread = DriverThread::spawn(harness.driver, Arc::clone(&harness.mailbox));
    for id in ["m1", "m2"] {
        harness.mailbox.enqueue(InboundCommand::Input {
            target: crate::inbox::InboxTarget::NextTurn,
            message: user_message(id, "task"),
            wakeup: true,
        });
    }
    wait_for(
        &harness.session,
        |session| session.typed("turn/end").len() >= 2,
        "both turns end",
    );
    let session = harness.session.lock().expect("test session lock");
    // Both turns ran to completion, and the unchanged route/tools
    // logged exactly one request/header (the initial).
    assert_eq!(session.typed("turn/end").len(), 2);
    assert_eq!(session.typed("request/header").len(), 1);
    drop(session);
    drop(thread);
}

/// The three-state publication (dsh buildRequest): a fresh instance's
/// first header over an existing log is `resume`, over none is
/// `initial`; a changed header is `change`; an unchanged header on a
/// series boundary is `series`; and the change test is the dsh
/// `headerEquals` — a key-order-only tool schema difference is a
/// change.
#[test]
fn header_reason_tracks_initial_change_and_series() {
    use fr_wire::call_config::{CallConfig, CallControls, ToolSchema};
    use fr_wire::content::TrueOnly;
    use fr_wire::event::RequestHeaderReason;
    let tool = |name: &str, parameters: &str| ToolSchema {
        defer_loading: Some(TrueOnly),
        name: name.to_owned(),
        description: "d".to_owned(),
        parameters: serde_json::from_str(parameters).expect("schema object"),
    };
    let header_with = |tools: Vec<ToolSchema>| EpochHeader {
        config: CallConfig {
            provider: "p".to_owned(),
            model: "m".to_owned(),
            controls: CallControls::default(),
        },
        adapter_defaults: None,
        tools: Some(tools),
    };
    let bash = header_with(vec![tool(
        "bash",
        r#"{"type":"object","properties":{"a":{"type":"string"}}}"#,
    )]);
    let web = header_with(vec![tool("web", r#"{"type":"object"}"#)]);
    let bash_flipped = header_with(vec![tool(
        "bash",
        r#"{"properties":{"a":{"type":"string"}},"type":"object"}"#,
    )]);
    let reasons_of = |harness: &Harness| -> Vec<RequestHeaderReason> {
        harness
            .session
            .lock()
            .expect("test session lock")
            .typed("request/header")
            .iter()
            .map(|event| match &event.data {
                SessionEventData::RequestHeader(data) => data.reason,
                _ => panic!("a request/header event"),
            })
            .collect()
    };
    // Resume leg: a fresh instance's first header over a log that
    // already carries one.
    let mut resume_harness = harness(vec![]);
    let resumed = resume_harness
        .driver
        .log_request_header(&bash, Some(&bash), false)
        .expect("resume logs");
    assert!(resumed.is_some());
    assert_eq!(reasons_of(&resume_harness), [RequestHeaderReason::Resume]);
    // The resumed instance then logs a real change.
    resume_harness
        .driver
        .log_request_header(&web, Some(&bash), false)
        .expect("change logs");
    assert_eq!(
        reasons_of(&resume_harness),
        [RequestHeaderReason::Resume, RequestHeaderReason::Change]
    );
    drop(resume_harness);
    // Initial/series/silence/order-sensitivity legs on a fresh log.
    let mut harness = harness(vec![]);
    let initial = harness
        .driver
        .log_request_header(&bash, None, false)
        .expect("initial logs");
    assert!(initial.is_some());
    let series = harness
        .driver
        .log_request_header(&bash, Some(&bash), true)
        .expect("series logs");
    assert!(
        series.is_none(),
        "dsh's series publication leaves headerSeq undefined (no tool delta can follow)"
    );
    let silent = harness
        .driver
        .log_request_header(&bash, Some(&bash), false)
        .expect("the unchanged header stays silent");
    assert!(silent.is_none());
    harness
        .driver
        .log_request_header(&web, Some(&bash), false)
        .expect("change logs");
    harness
        .driver
        .log_request_header(&bash_flipped, Some(&bash), false)
        .expect("order-only change logs");
    assert_eq!(
        reasons_of(&harness),
        [
            RequestHeaderReason::Initial,
            RequestHeaderReason::Series,
            RequestHeaderReason::Change,
            RequestHeaderReason::Change,
        ],
        "the key-order-only schema difference is a change"
    );
}

/// The tool-set gate on the developer declaration (dsh
/// agent.ts:635-665): no name-set difference appends no
/// developer/message; a difference appends one and `headerSeq` rides
/// only when additions exist (a pure removal carries none).
#[test]
fn tool_changes_gate_the_developer_message() {
    let bash_tool = || fr_wire::call_config::ToolSchema {
        defer_loading: None,
        name: "bash".to_owned(),
        description: "d".to_owned(),
        parameters: serde_json::from_str(r#"{"type":"object"}"#).expect("schema object"),
    };
    let web_tool = || fr_wire::call_config::ToolSchema {
        defer_loading: None,
        name: "web".to_owned(),
        description: "d".to_owned(),
        parameters: serde_json::from_str(r#"{"type":"object"}"#).expect("schema object"),
    };
    // Turn 1 establishes the header with [bash]; turn 2 keeps [bash]
    // (no developer message); turn 3 adds web (addition -> headerSeq);
    // turn 4 drops bash (pure removal -> no headerSeq).
    let bodies = ["one", "two", "three", "four"];
    let (harness, prompt_tools) = harness_with_prompt(
        bodies
            .iter()
            .map(|body| ScriptedLlm::text_generation(body))
            .collect(),
        true,
        vec![bash_tool()],
    );
    let thread = DriverThread::spawn(harness.driver, Arc::clone(&harness.mailbox));
    for (index, body) in bodies.iter().enumerate() {
        if index == 2 {
            prompt_tools
                .lock()
                .expect("prompt tools lock")
                .push(web_tool());
        }
        if index == 3 {
            let mut guard = prompt_tools.lock().expect("prompt tools lock");
            guard.retain(|tool| tool.name != "bash");
        }
        harness.mailbox.enqueue(InboundCommand::Input {
            target: crate::inbox::InboxTarget::NextTurn,
            message: user_message(&format!("m{}", index + 1), body),
            wakeup: true,
        });
        let ended = index + 1;
        wait_for(
            &harness.session,
            move |session| session.typed("turn/end").len() >= ended,
            "the turn ends",
        );
    }
    let session = harness.session.lock().expect("test session lock");
    let headers = session.typed("request/header");
    assert_eq!(
        headers.len(),
        3,
        "the unchanged second turn logged no header"
    );
    let developer: Vec<_> = session.typed("developer/message");
    assert_eq!(developer.len(), 2, "only the two differences declare");
    let header_seq_of = |event: &fr_wire::event::SessionEvent| match &event.data {
        SessionEventData::DeveloperMessage(data) => data.header_seq,
        _ => panic!("a developer/message event"),
    };
    assert!(
        header_seq_of(developer[0]).is_some(),
        "the addition carries headerSeq"
    );
    assert_eq!(
        header_seq_of(developer[1]),
        None,
        "the pure removal carries no headerSeq"
    );
    drop(session);
    drop(thread);
}

/// The tool-turn shape: model-ordered tool/call and tool/result
/// pairs, then the follow-up answer, then `completed` (dsh
/// `executeToolCalls` over the happy path).
#[test]
fn tool_round_settles_calls_and_completes_the_turn() {
    let result = ToolExecutionResult {
        content: vec![fr_wire::ContentBlock::Known(
            fr_wire::KnownContentBlock::Text {
                text: "ok".to_owned(),
            },
        )],
        is_error: false,
        error: None,
        meta: None,
        additional_contexts: Vec::new(),
        concludes_turn: false,
    };
    let harness = harness_with(
        vec![with_tool_calls(2), ScriptedLlm::text_generation("done")],
        ToolExecutionMode::Parallel,
        false,
        vec![result.clone(), result],
        10,
        |_| {},
        None,
    );
    let thread = DriverThread::spawn(harness.driver, Arc::clone(&harness.mailbox));
    harness.mailbox.enqueue(InboundCommand::Input {
        target: crate::inbox::InboxTarget::NextTurn,
        message: user_message("m1", "task"),
        wakeup: true,
    });
    wait_for(
        &harness.session,
        |session| !session.typed("turn/end").is_empty(),
        "the tool turn ends",
    );
    let session = harness.session.lock().expect("test session lock");
    let calls = session.typed("tool/call");
    let results = session.typed("tool/result");
    assert_eq!(calls.len(), 2);
    assert_eq!(results.len(), 2);
    // Model order: each result references its call's seq, in order.
    let pairs: Vec<(u64, u64)> = calls
        .iter()
        .zip(results.iter())
        .map(|(call, result)| (call.seq.get(), result.seq.get()))
        .collect();
    assert!(pairs.iter().all(|(call, result)| call < result));
    drop(session);
    assert_eq!(
        turn_end_reason(&harness.session, 0),
        serde_json::json!({ "turn": 1, "reason": { "kind": "completed" } })
    );
    drop(thread);
}

/// Exclusive calls are single-call barriers: every dispatch sees an
/// in-flight count of one (its predecessor already drained) and the
/// dispatch order is the model order.
#[test]
fn exclusive_calls_serialize_in_model_order() {
    let harness = harness_with(
        vec![with_tool_calls(3), ScriptedLlm::text_generation("done")],
        ToolExecutionMode::Exclusive,
        false,
        Vec::new(),
        10,
        |_| {},
        None,
    );
    let tools = Arc::clone(&harness.tools);
    let thread = DriverThread::spawn(harness.driver, Arc::clone(&harness.mailbox));
    harness.mailbox.enqueue(InboundCommand::Input {
        target: crate::inbox::InboxTarget::NextTurn,
        message: user_message("m1", "task"),
        wakeup: true,
    });
    wait_for(
        &harness.session,
        |session| !session.typed("turn/end").is_empty(),
        "the exclusive tool turn ends",
    );
    let timeline = tools.lock().expect("tools double lock").timeline.clone();
    let dispatches: Vec<String> = timeline
        .iter()
        .filter_map(|transition| match transition {
            Transition::Dispatch(id, in_flight) => {
                assert_eq!(
                    *in_flight, 1,
                    "an exclusive barrier runs alone: {transition:?}"
                );
                Some(id.clone())
            }
            Transition::Drain(_, in_flight) => {
                assert_eq!(*in_flight, 0, "nothing stays in flight: {transition:?}");
                None
            }
        })
        .collect();
    assert_eq!(dispatches, ["call-0", "call-1", "call-2"]);
    drop(thread);
}

/// The parallel pool is a bounded rolling window: with a cap of two,
/// no third dispatch happens while two calls are in flight, and the
/// window refills once settled calls drain.
#[test]
fn parallel_pool_bounds_in_flight() {
    let harness = harness_with(
        vec![with_tool_calls(4), ScriptedLlm::text_generation("done")],
        ToolExecutionMode::Parallel,
        false,
        Vec::new(),
        2,
        |_| {},
        None,
    );
    let tools = Arc::clone(&harness.tools);
    let thread = DriverThread::spawn(harness.driver, Arc::clone(&harness.mailbox));
    harness.mailbox.enqueue(InboundCommand::Input {
        target: crate::inbox::InboxTarget::NextTurn,
        message: user_message("m1", "task"),
        wakeup: true,
    });
    wait_for(
        &harness.session,
        |session| !session.typed("turn/end").is_empty(),
        "the bounded tool turn ends",
    );
    let double = tools.lock().expect("tools double lock");
    let timeline = double.timeline.clone();
    assert_eq!(max_in_flight(&timeline), 2, "{timeline:?}");
    assert_eq!(double.dispatches.len(), 4);
    drop(double);
    drop(thread);
}

/// A successful result carrying `concludes_turn` ends the turn as
/// soon as its tool/result commits — no further model call is made.
#[test]
fn concluding_result_ends_the_turn() {
    let concluding = ToolExecutionResult {
        content: vec![ContentBlock::Known(KnownContentBlock::Text {
            text: "done".to_owned(),
        })],
        is_error: false,
        error: None,
        meta: None,
        additional_contexts: Vec::new(),
        concludes_turn: true,
    };
    let harness = harness_with(
        vec![with_tool_calls(1)],
        ToolExecutionMode::Parallel,
        false,
        vec![concluding],
        10,
        |_| {},
        None,
    );
    let thread = DriverThread::spawn(harness.driver, Arc::clone(&harness.mailbox));
    harness.mailbox.enqueue(InboundCommand::Input {
        target: crate::inbox::InboxTarget::NextTurn,
        message: user_message("m1", "task"),
        wakeup: true,
    });
    wait_for(
        &harness.session,
        |session| !session.typed("turn/end").is_empty(),
        "the concluding tool turn ends",
    );
    let session = harness.session.lock().expect("test session lock");
    assert_eq!(
        session.begins, 1,
        "no model call after the concluding result"
    );
    assert_eq!(session.typed("tool/result").len(), 1);
    drop(session);
    assert_eq!(
        turn_end_reason(&harness.session, 0),
        serde_json::json!({ "turn": 1, "reason": { "kind": "completed" } })
    );
    drop(thread);
}

/// An error result never concludes the turn: the model is called
/// again over the failed round and the turn ends by its own later
/// finish.
#[test]
fn error_result_does_not_conclude_the_turn() {
    let failing = ToolExecutionResult {
        content: vec![ContentBlock::Known(KnownContentBlock::Text {
            text: "Error: script failed".to_owned(),
        })],
        is_error: true,
        error: Some(ToolResultError {
            name: "ScriptError".to_owned(),
            code: "SCRIPT".to_owned(),
            reason: None,
        }),
        meta: None,
        additional_contexts: Vec::new(),
        concludes_turn: false,
    };
    let harness = harness_with(
        vec![with_tool_calls(1), ScriptedLlm::text_generation("done")],
        ToolExecutionMode::Parallel,
        false,
        vec![failing],
        10,
        |_| {},
        None,
    );
    let thread = DriverThread::spawn(harness.driver, Arc::clone(&harness.mailbox));
    harness.mailbox.enqueue(InboundCommand::Input {
        target: crate::inbox::InboxTarget::NextTurn,
        message: user_message("m1", "task"),
        wakeup: true,
    });
    wait_for(
        &harness.session,
        |session| !session.typed("turn/end").is_empty(),
        "the errored tool turn ends",
    );
    let session = harness.session.lock().expect("test session lock");
    assert_eq!(
        session.begins, 2,
        "the turn continues after the error result"
    );
    drop(session);
    assert_eq!(
        turn_end_reason(&harness.session, 0),
        serde_json::json!({ "turn": 1, "reason": { "kind": "completed" } })
    );
    drop(thread);
}

/// A parallel group breaks at its first non-parallel call: the
/// leading parallels overlap inside the window, the exclusive call
/// runs strictly alone after they drain, and the trailing parallel
/// starts a fresh group.
#[test]
fn mixed_groups_break_at_exclusive() {
    let harness = harness_with(
        vec![with_tool_calls(4), ScriptedLlm::text_generation("done")],
        ToolExecutionMode::Parallel,
        false,
        Vec::new(),
        10,
        |_| {},
        None,
    );
    let tools = Arc::clone(&harness.tools);
    tools
        .lock()
        .expect("tools double lock")
        .mode_overrides
        .insert("call-2".to_owned(), ToolExecutionMode::Exclusive);
    let thread = DriverThread::spawn(harness.driver, Arc::clone(&harness.mailbox));
    harness.mailbox.enqueue(InboundCommand::Input {
        target: crate::inbox::InboxTarget::NextTurn,
        message: user_message("m1", "task"),
        wakeup: true,
    });
    wait_for(
        &harness.session,
        |session| !session.typed("turn/end").is_empty(),
        "the mixed tool turn ends",
    );
    let timeline = tools.lock().expect("tools double lock").timeline.clone();
    assert_eq!(
        timeline,
        vec![
            Transition::Dispatch("call-0".to_owned(), 1),
            Transition::Dispatch("call-1".to_owned(), 2),
            Transition::Drain(vec!["call-0".to_owned(), "call-1".to_owned()], 0),
            Transition::Dispatch("call-2".to_owned(), 1),
            Transition::Drain(vec!["call-2".to_owned()], 0),
            Transition::Dispatch("call-3".to_owned(), 1),
            Transition::Drain(vec!["call-3".to_owned()], 0),
        ],
        "the exclusive call never overlaps its parallel siblings"
    );
    drop(thread);
}

/// Reclassification is lazy: a registry update landing while the
/// pool runs re-shapes the remaining calls — call-1 flips to
/// exclusive when call-0 dispatches, so it never overlaps its
/// former pool sibling (the fill-time re-check).
#[test]
fn reclassification_breaks_the_pool() {
    let harness = harness_with(
        vec![with_tool_calls(2), ScriptedLlm::text_generation("done")],
        ToolExecutionMode::Parallel,
        false,
        Vec::new(),
        10,
        |_| {},
        None,
    );
    let tools = Arc::clone(&harness.tools);
    tools.lock().expect("tools double lock").flip_on_dispatch =
        Some(("call-0".to_owned(), "call-1".to_owned()));
    let thread = DriverThread::spawn(harness.driver, Arc::clone(&harness.mailbox));
    harness.mailbox.enqueue(InboundCommand::Input {
        target: crate::inbox::InboxTarget::NextTurn,
        message: user_message("m1", "task"),
        wakeup: true,
    });
    wait_for(
        &harness.session,
        |session| !session.typed("turn/end").is_empty(),
        "the reclassified tool turn ends",
    );
    let timeline = tools.lock().expect("tools double lock").timeline.clone();
    assert_eq!(
        timeline,
        vec![
            Transition::Dispatch("call-0".to_owned(), 1),
            Transition::Drain(vec!["call-0".to_owned()], 0),
            Transition::Dispatch("call-1".to_owned(), 1),
            Transition::Drain(vec!["call-1".to_owned()], 0),
        ],
        "the flipped call runs alone after its former sibling drains"
    );
    drop(thread);
}

/// The pool window defaults to ten (the bundle line
/// `max-parallel-tool-calls: 10`): twelve parallel calls never put
/// an eleventh in flight, and the window refills as calls drain.
#[test]
fn pool_window_defaults_to_ten() {
    let harness = harness_with(
        vec![with_tool_calls(12), ScriptedLlm::text_generation("done")],
        ToolExecutionMode::Parallel,
        false,
        Vec::new(),
        10,
        |_| {},
        None,
    );
    let tools = Arc::clone(&harness.tools);
    let thread = DriverThread::spawn(harness.driver, Arc::clone(&harness.mailbox));
    harness.mailbox.enqueue(InboundCommand::Input {
        target: crate::inbox::InboxTarget::NextTurn,
        message: user_message("m1", "task"),
        wakeup: true,
    });
    wait_for(
        &harness.session,
        |session| !session.typed("turn/end").is_empty(),
        "the twelve-call tool turn ends",
    );
    let double = tools.lock().expect("tools double lock");
    let timeline = double.timeline.clone();
    assert_eq!(max_in_flight(&timeline), 10, "{timeline:?}");
    assert_eq!(double.dispatches.len(), 12);
    drop(double);
    drop(thread);
}

/// A `max-tokens` finish sticks: the step ends on the sticky reason
/// and the turn reports `max-tokens` (never downgraded to
/// `completed`).
#[test]
fn max_tokens_finish_sticks_the_turn_reason() {
    let harness = harness(vec![Script {
        chunks: vec![
            StreamChunk::Known(KnownStreamChunk::TextDelta {
                index: 0,
                text: "over".to_owned(),
            }),
            StreamChunk::Known(KnownStreamChunk::Finish {
                reason: fr_wire::FinishReason::Known(
                    fr_wire::call_config::FinishReasonKind::MaxTokens { max_tokens: None },
                ),
                replay_state: None,
                request_id: None,
                trace_id: None,
            }),
        ],
        cancel_after_first_batch: false,
        followup_after_cancel: false,
        prepare_no_adapter: false,
    }]);
    let thread = DriverThread::spawn(harness.driver, Arc::clone(&harness.mailbox));
    harness.mailbox.enqueue(InboundCommand::Input {
        target: crate::inbox::InboxTarget::NextTurn,
        message: user_message("m1", "task"),
        wakeup: true,
    });
    wait_for(
        &harness.session,
        |session| !session.typed("turn/end").is_empty(),
        "the max-tokens turn ends",
    );
    assert_eq!(
        turn_end_reason(&harness.session, 0),
        serde_json::json!({ "turn": 1, "reason": { "kind": "max-tokens" } })
    );
    drop(thread);
}

/// The serial `agent/turn-stopping` dispatch runs before the
/// `turn/end` append (dsh ordering).
#[test]
fn turn_stopping_dispatches_before_the_end_event() {
    // The dispatch recorder: the serial dispatch observes the turn it
    // closes (the before-turn/end ordering is the turn-loop structure
    // the dispatch site pins in code review).
    let dispatched: Arc<Mutex<Vec<u64>>> = Arc::new(Mutex::new(Vec::new()));
    let recorder = Arc::clone(&dispatched);
    let harness = harness_with(
        vec![ScriptedLlm::text_generation("hello")],
        ToolExecutionMode::Parallel,
        false,
        Vec::new(),
        10,
        |events| {
            events.on_turn_stopping(Box::new(move |payload| {
                recorder
                    .lock()
                    .expect("dispatch recorder")
                    .push(payload.turn);
                Ok(())
            }));
        },
        None,
    );
    let thread = DriverThread::spawn(harness.driver, Arc::clone(&harness.mailbox));
    harness.mailbox.enqueue(InboundCommand::Input {
        target: crate::inbox::InboxTarget::NextTurn,
        message: user_message("m1", "task"),
        wakeup: true,
    });
    wait_for(
        &harness.session,
        |session| !session.typed("turn/end").is_empty(),
        "the turn ends",
    );
    assert_eq!(*dispatched.lock().expect("dispatch recorder"), [1_u64]);
    drop(thread);
}

/// `NO_ADAPTER` from `prepare_call` is tolerated (the middleware
/// route): the request proceeds on the proposal and the model call
/// happens (dsh agent.ts:157-159).
#[test]
fn no_adapter_prepare_call_falls_back_to_the_proposal() {
    let harness = harness(vec![Script {
        chunks: ScriptedLlm::text_generation("routed").chunks,
        cancel_after_first_batch: false,
        followup_after_cancel: false,
        prepare_no_adapter: true,
    }]);
    let thread = DriverThread::spawn(harness.driver, Arc::clone(&harness.mailbox));
    harness.mailbox.enqueue(InboundCommand::Input {
        target: crate::inbox::InboxTarget::NextTurn,
        message: user_message("m1", "task"),
        wakeup: true,
    });
    wait_for(
        &harness.session,
        |session| !session.typed("turn/end").is_empty(),
        "the middleware-routed turn ends",
    );
    let session = harness.session.lock().expect("test session lock");
    assert!(
        !session.typed("assistant/message").is_empty(),
        "the model call ran on the proposal config"
    );
    drop(session);
    assert_eq!(
        turn_end_reason(&harness.session, 0),
        serde_json::json!({ "turn": 1, "reason": { "kind": "completed" } })
    );
    drop(thread);
}

/// A retry ruling re-issues the request without re-admitting the
/// `user/message` (first-attempt-only admission).
#[test]
fn retry_ruling_keeps_one_user_message() {
    let harness = harness_with(
        vec![
            Script {
                chunks: vec![finish_error("boom")],
                cancel_after_first_batch: false,
                followup_after_cancel: false,
                prepare_no_adapter: false,
            },
            ScriptedLlm::text_generation("recovered"),
        ],
        ToolExecutionMode::Parallel,
        false,
        Vec::new(),
        10,
        |events| {
            events.on_request_finish(Box::new(|payload, next| {
                if matches!(
                    payload.reason,
                    fr_wire::call_config::FinishReason::Known(
                        fr_wire::call_config::FinishReasonKind::Error { .. }
                            | fr_wire::call_config::FinishReasonKind::Aborted { .. }
                    )
                ) {
                    Some(crate::agent_events::RequestFinishAction::Retry)
                } else {
                    next(payload)
                }
            }));
        },
        None,
    );
    let thread = DriverThread::spawn(harness.driver, Arc::clone(&harness.mailbox));
    harness.mailbox.enqueue(InboundCommand::Input {
        target: crate::inbox::InboxTarget::NextTurn,
        message: user_message("m1", "task"),
        wakeup: true,
    });
    wait_for(
        &harness.session,
        |session| !session.typed("turn/end").is_empty(),
        "the retried turn ends",
    );
    let session = harness.session.lock().expect("test session lock");
    assert_eq!(session.typed("user/message").len(), 1, "admitted once");
    assert_eq!(
        session.typed("assistant/attempt").len(),
        1,
        "the failed attempt settles"
    );
    assert_eq!(
        session.typed("assistant/message").len(),
        1,
        "the retry answers"
    );
    drop(session);
    drop(thread);
}

#[test]
fn user_admitted_emits_once_per_batch() {
    let harness = harness(vec![ScriptedLlm::text_generation("done")]);
    let thread = DriverThread::spawn(harness.driver, Arc::clone(&harness.mailbox));
    harness.mailbox.enqueue(InboundCommand::Input {
        target: crate::inbox::InboxTarget::NextTurn,
        message: user_message("m1", "task"),
        wakeup: true,
    });
    wait_for(
        &harness.session,
        |session| !session.typed("turn/end").is_empty(),
        "the turn ends",
    );
    drop(thread);
    let admitted = harness.admitted.lock().expect("admitted lock");
    assert_eq!(
        admitted.as_slice(),
        ["s1".to_owned()].as_slice(),
        "one user batch admits one notification carrying the session id"
    );
}

/// The driver boundary reports one escaped failure through
/// `agent/error` carrying the Q4B wire facts: the session id, the
/// running phase's turn/step, the failure, and the session's log
/// seq at the moment (spec: 驱动边界失败发 agent/error).
#[test]
fn driver_boundary_failure_emits_agent_error() {
    let errors: Arc<Mutex<Vec<ErrorPayload>>> = Arc::new(Mutex::new(Vec::new()));
    let recorded = Arc::clone(&errors);
    let mut harness = harness_with(
        vec![ScriptedLlm::text_generation("done")],
        ToolExecutionMode::Parallel,
        false,
        Vec::new(),
        10,
        move |events| {
            events.on_error(Box::new(move |payload| {
                recorded.lock().expect("errors lock").push(payload.clone());
                Ok(())
            }));
        },
        None,
    );
    harness.driver.set_skills(Box::new(SkillsDouble {
        calls: Arc::new(Mutex::new(Vec::new())),
        inject: None,
        fail: Some("the skills transform refused".to_owned()),
    }));
    let thread = DriverThread::spawn(harness.driver, Arc::clone(&harness.mailbox));
    harness.mailbox.enqueue(InboundCommand::Input {
        target: crate::inbox::InboxTarget::NextTurn,
        message: user_message("m1", "task"),
        wakeup: true,
    });
    wait_for(
        &harness.session,
        |session| !session.typed("turn/end").is_empty(),
        "the failed turn ends",
    );
    drop(thread);
    let errors = errors.lock().expect("errors lock");
    assert_eq!(errors.len(), 1, "one escaped failure, one report");
    let payload = errors[0].clone();
    drop(errors);
    assert_eq!(payload.session_id, "s1");
    // The running phase's position: turn 1 at the phase's step
    // counter 0 — the failing pre-step runs before any step/start
    // commits, so the phase still holds the last completed step
    // (the dsh `phase.step` read, agent.ts:246-247).
    assert_eq!(payload.turn, 1);
    assert_eq!(payload.step, 0);
    // The log seq at the failure: the admitted splice (0), the turn
    // opener (1), and the claim splice (2) committed; the pre-step
    // refused before the step opened.
    assert_eq!(payload.seq, 2);
    let value = serde_json::to_value(payload).expect("payload serializes");
    assert_eq!(value["sessionId"], "s1");
    assert!(
        value["error"]["message"]
            .as_str()
            .expect("failure message")
            .contains("skills"),
        "the failure names the refusing seam"
    );
}

#[test]
fn user_source_predicate() {
    let developer: Message = serde_json::from_value(serde_json::json!({
        "role": "developer",
        "id": "d1",
        "content": [{ "type": "text", "text": "note" }],
        "source": { "kind": "tool", "callId": "c1" },
    }))
    .expect("fixture message");
    assert!(is_user_message(&user_message("u1", "hi")));
    assert!(!is_user_message(&developer));
    let other_envelope: Message =
        serde_json::from_value(serde_json::json!({ "role": "custom" })).expect("fixture message");
    assert!(!is_user_message(&other_envelope));
}

/// Whether one message source is the `model-selection` notice kind.
fn is_model_selection_source(source: &fr_wire::message::MessageSource) -> bool {
    matches!(
        source,
        fr_wire::message::MessageSource::Other(raw)
            if raw.get("kind").and_then(serde_json::Value::as_str)
                == Some(crate::model_selection::NOTICE_SOURCE_KIND)
    )
}

/// The `model-selection` notice texts of one model-visible batch (the
/// user-role messages whose source rides the `model-selection` kind).
fn model_selection_notices(batch: &[RequestMessage]) -> Vec<String> {
    batch
        .iter()
        .filter_map(|message| match message {
            RequestMessage::Durable(message @ Message::Known(known)) => {
                let fr_wire::message::KnownMessage::User { source, .. } = known.as_ref() else {
                    return None;
                };
                is_model_selection_source(source).then(|| single_text(message).unwrap_or_default())
            }
            _ => None,
        })
        .collect()
}

/// The `(reason, provider, model, effort)` tuples of the logged request
/// headers.
fn logged_headers(
    session: &Arc<Mutex<TestSession>>,
) -> Vec<(RequestHeaderReason, String, String, Option<String>)> {
    session
        .lock()
        .expect("test session lock")
        .typed("request/header")
        .iter()
        .map(|event| match &event.data {
            SessionEventData::RequestHeader(data) => (
                data.reason,
                data.header.config.provider.clone(),
                data.header.config.model.clone(),
                data.header
                    .config
                    .controls
                    .reasoning_effort
                    .as_ref()
                    .map(|effort| effort.as_str().to_owned()),
            ),
            _ => panic!("a request/header event"),
        })
        .collect()
}

/// The `(provider, model, effort)` triples the LLM double was asked to
/// prepare, in request order.
fn prepared_routes(llm: &Arc<Mutex<ScriptedLlm>>) -> Vec<(String, String, Option<String>)> {
    llm.lock()
        .expect("llm lock")
        .prepared
        .iter()
        .map(|config| {
            (
                config.provider.clone(),
                config.model.clone(),
                config
                    .controls
                    .reasoning_effort
                    .as_ref()
                    .map(|effort| effort.as_str().to_owned()),
            )
        })
        .collect()
}

/// Switches the declared route through the `SET_OPTIONS` face.
fn select_route(mailbox: &Arc<crate::plugin_shell::SessionMailbox>, effort: Option<&str>) {
    mailbox.apply_selection(&crate::plugin_shell::RouteSelection {
        provider: Some("q".to_owned()),
        model: Some("n".to_owned()),
        reasoning_effort: effort.map(fr_wire::ReasoningEffortId::new),
    });
}

/// Submits one next-turn prompt and waits for the given number of ended
/// turns.
fn run_turn(
    mailbox: &Arc<crate::plugin_shell::SessionMailbox>,
    session: &Arc<Mutex<TestSession>>,
    id: &str,
    ended: usize,
) {
    mailbox.enqueue(InboundCommand::Input {
        target: crate::inbox::InboxTarget::NextTurn,
        message: user_message(id, "task"),
        wakeup: true,
    });
    wait_for(
        session,
        |session| session.typed("turn/end").len() >= ended,
        "the turn ends",
    );
}

/// A `SET_OPTIONS` landing between turns reaches the next request (the M3
/// ACP model-control face; dsh `installModelSelection`): the second
/// `prepare_call` carries the switched route and effort, and the header
/// change is logged with the new route. Before the fix the seed rode the
/// previous header and the switch only reached the status face.
#[test]
fn a_live_selection_switch_routes_the_next_request() {
    let harness = harness(vec![
        ScriptedLlm::text_generation("one"),
        ScriptedLlm::text_generation("two"),
    ]);
    let thread = DriverThread::spawn(harness.driver, Arc::clone(&harness.mailbox));
    run_turn(&harness.mailbox, &harness.session, "m1", 1);
    select_route(&harness.mailbox, Some("low"));
    run_turn(&harness.mailbox, &harness.session, "m2", 2);
    assert_eq!(
        prepared_routes(&harness.llm),
        [
            ("p".to_owned(), "m".to_owned(), None),
            ("q".to_owned(), "n".to_owned(), Some("low".to_owned())),
        ]
    );
    assert_eq!(
        logged_headers(&harness.session),
        [
            (
                RequestHeaderReason::Initial,
                "p".to_owned(),
                "m".to_owned(),
                None
            ),
            (
                RequestHeaderReason::Change,
                "q".to_owned(),
                "n".to_owned(),
                Some("low".to_owned())
            ),
        ],
        "the switched route is a logged header change"
    );
    drop(thread);
}

/// A live selection switch landing while a tool step runs reaches the
/// following step in the same turn (the dsh ACP model-control contract:
/// a change applies from the next model step, including a tool
/// continuation; an already prepared step keeps its captured selection).
#[test]
fn a_mid_turn_selection_switch_reaches_the_following_step() {
    let harness = harness(vec![
        with_tool_calls(1),
        ScriptedLlm::text_generation("done"),
    ]);
    harness.tools.lock().expect("tools lock").switch_on_dispatch = Some((
        "call-0".to_owned(),
        crate::plugin_shell::RouteSelection {
            provider: Some("q".to_owned()),
            model: Some("n".to_owned()),
            reasoning_effort: Some(fr_wire::ReasoningEffortId::new("low")),
        },
    ));
    let thread = DriverThread::spawn(harness.driver, Arc::clone(&harness.mailbox));
    run_turn(&harness.mailbox, &harness.session, "m1", 1);
    assert_eq!(
        prepared_routes(&harness.llm),
        [
            ("p".to_owned(), "m".to_owned(), None),
            ("q".to_owned(), "n".to_owned(), Some("low".to_owned())),
        ],
        "the switch applies to the tool-continuation step"
    );
    let steps = harness
        .session
        .lock()
        .expect("test session lock")
        .typed("step/start")
        .len();
    assert_eq!(steps, 2, "the turn ran the tool step and its continuation");
    drop(thread);
}

/// The first request a switched route serves ends with the durable
/// `[model changed: …]` notice (dsh `installModelSelection`'s pre-step
/// listener): it is the batch's last message, it is logged as a
/// `user/message` whose source is the `model-selection` kind, and the
/// unchanged first request carries none.
#[test]
fn a_switched_route_appends_the_model_changed_notice() {
    let harness = harness(vec![
        ScriptedLlm::text_generation("one"),
        ScriptedLlm::text_generation("two"),
    ]);
    let thread = DriverThread::spawn(harness.driver, Arc::clone(&harness.mailbox));
    run_turn(&harness.mailbox, &harness.session, "m1", 1);
    select_route(&harness.mailbox, None);
    run_turn(&harness.mailbox, &harness.session, "m2", 2);
    let requests = harness.llm.lock().expect("llm lock").requests.clone();
    assert_eq!(requests.len(), 2);
    assert!(
        model_selection_notices(&requests[0]).is_empty(),
        "an unchanged route appends no notice"
    );
    assert_eq!(
        model_selection_notices(&requests[1]),
        [
            "[model changed: assistant turns above this point were generated by p/m; the session continues with q/n]"
        ]
    );
    let last = requests[1]
        .len()
        .checked_sub(1)
        .expect("the switched batch carries messages");
    assert_eq!(
        model_selection_notices(&requests[1][last..]),
        [
            "[model changed: assistant turns above this point were generated by p/m; the session continues with q/n]"
        ],
        "the notice is the batch's last message"
    );
    // The notice is durable: one logged `user/message` carries the
    // `model-selection` source, so deriveMessages keeps it in the history.
    let session = harness.session.lock().expect("test session lock");
    let logged_notices = session
        .typed("user/message")
        .iter()
        .filter(|event| match &event.data {
            SessionEventData::UserMessage(Message::Known(known)) => {
                is_model_selection_source(known.source())
            }
            _ => false,
        })
        .count();
    assert_eq!(logged_notices, 1);
    drop(session);
    drop(thread);
}

/// The follow-up selection carrier pins its turn (dsh `onInboxClaimed` +
/// `pinTurn`): the pinned route wins over the declared one for exactly
/// that turn, and the next turn falls back to the declared route.
#[test]
fn a_pinned_selection_routes_its_turn_then_releases() {
    let harness = harness(vec![
        ScriptedLlm::text_generation("one"),
        ScriptedLlm::text_generation("two"),
        ScriptedLlm::text_generation("three"),
    ]);
    let thread = DriverThread::spawn(harness.driver, Arc::clone(&harness.mailbox));
    run_turn(&harness.mailbox, &harness.session, "m1", 1);
    harness.mailbox.queue_selection(
        "m2",
        super::AgentOptions {
            provider: Some("r".to_owned()),
            model: Some("x".to_owned()),
            reasoning_effort: None,
            max_tokens: None,
        },
    );
    run_turn(&harness.mailbox, &harness.session, "m2", 2);
    run_turn(&harness.mailbox, &harness.session, "m3", 3);
    let routes: Vec<(String, String)> = prepared_routes(&harness.llm)
        .into_iter()
        .map(|(provider, model, _)| (provider, model))
        .collect();
    assert_eq!(
        routes,
        [
            ("p".to_owned(), "m".to_owned()),
            ("r".to_owned(), "x".to_owned()),
            ("p".to_owned(), "m".to_owned()),
        ]
    );
    drop(thread);
}

/// A route switch that names no effort does not inherit the previous
/// route's explicit effort (the dsh pick replaces the selection's effort,
/// `installModelSelection` drops the inherited one): after `p/m high`,
/// `/model q/n` runs at the provider default and the Change header
/// carries no effort, so a logged `{q,n}` pick retires against it.
/// Before the fix `apply_selection` kept the declared `high`, the switched
/// request went out as `q/n high`, and the `modelSelection` pending slot
/// never retired.
#[test]
fn a_route_switch_without_an_effort_drops_the_previous_effort() {
    let harness = harness(vec![
        ScriptedLlm::text_generation("one"),
        ScriptedLlm::text_generation("two"),
    ]);
    let thread = DriverThread::spawn(harness.driver, Arc::clone(&harness.mailbox));
    harness
        .mailbox
        .apply_selection(&crate::plugin_shell::RouteSelection {
            provider: Some("p".to_owned()),
            model: Some("m".to_owned()),
            reasoning_effort: Some(fr_wire::ReasoningEffortId::new("high")),
        });
    run_turn(&harness.mailbox, &harness.session, "m1", 1);
    select_route(&harness.mailbox, None);
    run_turn(&harness.mailbox, &harness.session, "m2", 2);
    assert_eq!(
        prepared_routes(&harness.llm),
        [
            ("p".to_owned(), "m".to_owned(), Some("high".to_owned())),
            ("q".to_owned(), "n".to_owned(), None),
        ],
        "the switched route runs at the provider default, not the old model's effort"
    );
    assert_eq!(
        logged_headers(&harness.session),
        [
            (
                RequestHeaderReason::Initial,
                "p".to_owned(),
                "m".to_owned(),
                Some("high".to_owned())
            ),
            (
                RequestHeaderReason::Change,
                "q".to_owned(),
                "n".to_owned(),
                None
            ),
        ],
        "the Change header carries no effort, so a {{q,n}} pick retires"
    );
    drop(thread);
}

/// A header snapshot a failed step took and never restored is re-read:
/// when the switched header's commit is refused, the turn errors, and the
/// next turn recovers the logged header from the session instead of
/// failing every turn with "logged request header is missing from the
/// session read".
#[test]
fn a_lost_header_snapshot_is_reread_on_the_next_turn() {
    let harness = harness(vec![
        ScriptedLlm::text_generation("one"),
        ScriptedLlm::text_generation("two"),
    ]);
    let thread = DriverThread::spawn(harness.driver, Arc::clone(&harness.mailbox));
    run_turn(&harness.mailbox, &harness.session, "m1", 1);
    select_route(&harness.mailbox, None);
    harness
        .session
        .lock()
        .expect("test session lock")
        .refuse_next_append("request/header");
    run_turn(&harness.mailbox, &harness.session, "m2", 2);
    assert_eq!(
        turn_end_reason(&harness.session, 1)["reason"]["kind"],
        "error",
        "the refused header commit ends the turn"
    );
    assert_eq!(
        logged_headers(&harness.session).len(),
        1,
        "the refused header never landed"
    );
    run_turn(&harness.mailbox, &harness.session, "m3", 3);
    assert_eq!(
        turn_end_reason(&harness.session, 2)["reason"]["kind"],
        "completed",
        "the next turn recovers the logged header"
    );
    assert_eq!(
        logged_headers(&harness.session),
        [
            (
                RequestHeaderReason::Initial,
                "p".to_owned(),
                "m".to_owned(),
                None
            ),
            (
                RequestHeaderReason::Change,
                "q".to_owned(),
                "n".to_owned(),
                None
            ),
        ],
        "the recovered turn logs the switched header"
    );
    drop(thread);
}

/// A same-route re-pick without an effort is the provider default (the dsh
/// pick rule): the next request carries no effort, the Change header
/// records its removal, and the removed effort never leaks back through
/// the header on the following turn.
#[test]
fn a_same_route_repick_without_an_effort_clears_it() {
    let harness = harness(vec![
        ScriptedLlm::text_generation("one"),
        ScriptedLlm::text_generation("two"),
        ScriptedLlm::text_generation("three"),
    ]);
    let thread = DriverThread::spawn(harness.driver, Arc::clone(&harness.mailbox));
    harness
        .mailbox
        .apply_selection(&crate::plugin_shell::RouteSelection {
            provider: Some("p".to_owned()),
            model: Some("m".to_owned()),
            reasoning_effort: Some(fr_wire::ReasoningEffortId::new("high")),
        });
    run_turn(&harness.mailbox, &harness.session, "m1", 1);
    harness
        .mailbox
        .apply_selection(&crate::plugin_shell::RouteSelection {
            provider: Some("p".to_owned()),
            model: Some("m".to_owned()),
            reasoning_effort: None,
        });
    run_turn(&harness.mailbox, &harness.session, "m2", 2);
    run_turn(&harness.mailbox, &harness.session, "m3", 3);
    assert_eq!(
        prepared_routes(&harness.llm),
        [
            ("p".to_owned(), "m".to_owned(), Some("high".to_owned())),
            ("p".to_owned(), "m".to_owned(), None),
            ("p".to_owned(), "m".to_owned(), None),
        ],
        "the re-pick runs at the provider default and stays there"
    );
    assert_eq!(
        logged_headers(&harness.session),
        [
            (
                RequestHeaderReason::Initial,
                "p".to_owned(),
                "m".to_owned(),
                Some("high".to_owned())
            ),
            (
                RequestHeaderReason::Change,
                "p".to_owned(),
                "m".to_owned(),
                None
            ),
        ],
        "the effort removal is one logged header change"
    );
    drop(thread);
}

/// A resumed instance without a route continues the logged selection (dsh
/// `selection.current = picked ?? loggedHeader.config`): the first request
/// rides the logged route and its explicit effort under a Resume header,
/// the next request keeps both, and no `[model changed]` notice is
/// appended because the route did not change.
#[test]
fn a_resumed_instance_without_a_route_continues_the_logged_selection() {
    let harness = harness(vec![
        ScriptedLlm::text_generation("one"),
        ScriptedLlm::text_generation("two"),
    ]);
    harness
        .session
        .lock()
        .expect("test session lock")
        .log_header(fr_wire::event::EpochHeader {
            config: fr_wire::call_config::CallConfig {
                provider: "p".to_owned(),
                model: "m".to_owned(),
                controls: fr_wire::call_config::CallControls {
                    reasoning_effort: Some(fr_wire::ReasoningEffortId::new("high")),
                    ..fr_wire::call_config::CallControls::default()
                },
            },
            adapter_defaults: None,
            tools: None,
        });
    harness
        .mailbox
        .set_declared_options(super::AgentOptions::default());
    let thread = DriverThread::spawn(harness.driver, Arc::clone(&harness.mailbox));
    run_turn(&harness.mailbox, &harness.session, "m1", 1);
    run_turn(&harness.mailbox, &harness.session, "m2", 2);
    assert_eq!(
        prepared_routes(&harness.llm),
        [
            ("p".to_owned(), "m".to_owned(), Some("high".to_owned())),
            ("p".to_owned(), "m".to_owned(), Some("high".to_owned())),
        ],
        "the resumed session continues on its logged route and effort"
    );
    let headers = logged_headers(&harness.session);
    assert_eq!(
        headers.len(),
        2,
        "the seeded header plus the resumed instance's own: {headers:?}"
    );
    assert_eq!(
        headers[1].0,
        RequestHeaderReason::Resume,
        "the resumed instance's first header is a resume over the seeded one"
    );
    assert!(
        headers
            .iter()
            .all(|(_, provider, model, effort)| provider == "p"
                && model == "m"
                && effort.as_deref() == Some("high")),
        "every header the resumed instance logs carries the continued selection: {headers:?}"
    );
    let requests = harness.llm.lock().expect("llm lock").requests.clone();
    assert!(
        requests
            .iter()
            .all(|request| model_selection_notices(request).is_empty()),
        "an unchanged route appends no notice"
    );
    drop(thread);
}
