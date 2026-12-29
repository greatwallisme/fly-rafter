use super::PlannedCall;
use super::ToolExecutionMode;
use super::test_support::*;
use crate::plugin_shell::InboundCommand;
use fr_wire::ContentBlock;
use fr_wire::KnownContentBlock;
use fr_wire::event::CancelCause;
use fr_wire::ids::ToolCallId;
use std::sync::Arc;
use std::sync::Mutex;
use std::sync::atomic::Ordering;

#[test]
fn zero_parallel_limit_is_rejected_at_construction() {
    // dsh validates maxParallelToolCalls with zod min(1) at plugin
    // load (agent-loop/src/index.ts:346); the driver mirrors the
    // contract loudly at construction instead of a silent
    // no-progress scheduler state.
    let error = zero_limit_driver(Box::new(|| 0)).expect_err("a zero limit refuses construction");
    assert!(
        error
            .to_string()
            .contains("max-parallel-tool-calls must be at least 1")
    );
}

#[test]
fn zero_parallel_limit_is_rejected_at_group_start() {
    // The limit is a dynamic closure; a cap that flips to zero after
    // construction errors at the group start instead of concluding
    // the group with nothing consumed (review finding five).
    let live = Arc::new(std::sync::atomic::AtomicUsize::new(1));
    let limit = Arc::clone(&live);
    let mut driver = zero_limit_driver(Box::new(move || limit.load(Ordering::Relaxed)))
        .expect("driver restores");
    live.store(0, Ordering::Relaxed);
    let planned = [PlannedCall {
        id: ToolCallId::new("call-0".to_owned()),
        name: "p".to_owned(),
        raw_arguments: String::new(),
        route: None,
        tool_step: None,
    }];
    let error = driver
        .run_group(1, 1, &planned, ToolExecutionMode::Parallel)
        .expect_err("a zero limit refuses the group");
    assert!(
        error
            .to_string()
            .contains("max-parallel-tool-calls must be at least 1")
    );
}

/// Splits after a rewritten claimed batch even when a runner prepended
/// context before it (the hooks `SessionStart` carrier).
#[test]
fn runtime_context_split_follows_a_rewritten_claimed_batch_after_prepended_context() {
    let claimed = vec![user_message("m1", "task")];
    let prepended = vec![
        user_message("ctx", "hooks context"),
        user_message("m1", "rewritten"),
        user_message("extra", "reading"),
    ];
    assert_eq!(
        super::split_after_claimed_batch(&prepended, &claimed),
        2,
        "the snapshot lands after the rewritten prompt, not between context and prompt"
    );
    let exact = vec![
        user_message("ctx", "hooks context"),
        user_message("m1", "task"),
        user_message("extra", "reading"),
    ];
    assert_eq!(super::split_after_claimed_batch(&exact, &claimed), 2);
    assert_eq!(super::split_after_claimed_batch(&exact, &[]), 0);
}

/// The untouched chain keeps the default tail: the reply echoes the
/// payload, so the runtime-context tail runs, and the dispatched
/// payload shape pins (session, messages, turn, step).
#[test]
fn pre_step_kernel_dispatch_identity_keeps_the_default_tail() {
    let session = Arc::new(Mutex::new(TestSession::new()));
    let host = Arc::new(DispatchHost {
        session: Arc::clone(&session),
        calls: Mutex::new(Vec::new()),
        replies: Mutex::new(std::collections::HashMap::new()),
    });
    let (harness, host) =
        harness_with_dispatch(vec![ScriptedLlm::text_generation("hello")], session, host);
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
    let calls = host.calls.lock().expect("dispatch log lock");
    assert_eq!(
        calls.first().map(|(event, _)| event.as_str()),
        Some(super::EVENT_PRE_STEP)
    );
    let payload: serde_json::Value =
        serde_json::from_slice(&calls.first().expect("pre-step crossing").1).expect("payload json");
    assert_eq!(payload["sessionId"], "s1");
    assert_eq!(payload["turn"], 1);
    assert_eq!(payload["step"], 1);
    assert_eq!(payload["messages"][0]["content"][0]["text"], "task");
    drop(calls);
    let count = {
        let session = harness.session.lock().expect("test session lock");
        session.typed("assistant/message").len()
    };
    assert!(count > 0);
}

/// A short-circuited pre-step chain value replaces the default: the
/// decoded `enter` decision's messages are the model-visible batch
/// the request carries.
#[test]
fn pre_step_kernel_dispatch_short_circuit_decodes_the_enter_decision() {
    let session = Arc::new(Mutex::new(TestSession::new()));
    let host = Arc::new(DispatchHost {
        session: Arc::clone(&session),
        calls: Mutex::new(Vec::new()),
        replies: Mutex::new(
            std::iter::once((
                super::EVENT_PRE_STEP.to_owned(),
                serde_json::json!({
                    "kind": "enter",
                "messages": [{
                    "role": "user",
                    "id": "rewritten",
                    "content": [{ "type": "text", "text": "rewritten batch" }],
                    "source": { "kind": "user" },
                }],
                })
                .to_string()
                .into_bytes(),
            ))
            .collect(),
        ),
    });
    let (harness, _host) = harness_with_dispatch(
        vec![ScriptedLlm::text_generation("hello")],
        Arc::clone(&session),
        host,
    );
    let thread = DriverThread::spawn(harness.driver, Arc::clone(&harness.mailbox));
    harness.mailbox.enqueue(InboundCommand::Input {
        target: crate::inbox::InboxTarget::NextTurn,
        message: user_message("m1", "task"),
        wakeup: true,
    });
    wait_for(
        &harness.session,
        |session| !session.typed("assistant/message").is_empty(),
        "the step runs",
    );
    drop(thread);
    let requests = harness
        .llm
        .lock()
        .expect("llm double lock")
        .requests
        .clone();
    assert_eq!(requests.len(), 1);
    assert_eq!(requests[0].len(), 1);
    let fr_llm::adapter::RequestMessage::Durable(message) = &requests[0][0] else {
        panic!("the durable claimed batch reaches the request");
    };
    let message = serde_json::to_value(message).expect("message serializes");
    assert_eq!(message["id"], "rewritten");
}

/// A `reject` chain value ends the turn blocked without a model call
/// (the dsh pre-step veto through the kernel chain).
#[test]
fn pre_step_kernel_dispatch_reject_ends_the_turn_blocked() {
    let session = Arc::new(Mutex::new(TestSession::new()));
    let host = Arc::new(DispatchHost {
        session: Arc::clone(&session),
        calls: Mutex::new(Vec::new()),
        replies: Mutex::new(
            std::iter::once((
                super::EVENT_PRE_STEP.to_owned(),
                br#"{"kind":"reject"}"#.to_vec(),
            ))
            .collect(),
        ),
    });
    let (harness, _host) =
        harness_with_dispatch(vec![ScriptedLlm::text_generation("hello")], session, host);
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
    assert_eq!(
        turn_end_reason(&harness.session, 0)["reason"]["kind"],
        "blocked"
    );
    let count = {
        let session = harness.session.lock().expect("test session lock");
        session.typed("assistant/message").len()
    };
    assert_eq!(count, 0);
}

/// The request-error chain's `{"kind":"retry"}` value rules a retry
/// through the kernel dispatch (the dsh overflow arm's
/// `{ kind: 'retry' }` ruling); the turn then completes, and the
/// dispatched payload shape pins (session, provider, failure code).
#[test]
fn request_error_kernel_dispatch_retry_rules_a_retry() {
    let session = Arc::new(Mutex::new(TestSession::new()));
    let host = Arc::new(DispatchHost {
        session: Arc::clone(&session),
        calls: Mutex::new(Vec::new()),
        replies: Mutex::new(
            std::iter::once((
                super::EVENT_REQUEST_FINISH.to_owned(),
                br#"{"kind":"retry"}"#.to_vec(),
            ))
            .collect(),
        ),
    });
    let (harness, host) = harness_with_dispatch(
        vec![
            Script {
                chunks: vec![finish_error("transport down")],
                cancel_after_first_batch: false,
                followup_after_cancel: false,
                prepare_no_adapter: false,
            },
            ScriptedLlm::text_generation("recovered"),
        ],
        session,
        host,
    );
    let thread = DriverThread::spawn(harness.driver, Arc::clone(&harness.mailbox));
    harness.mailbox.enqueue(InboundCommand::Input {
        target: crate::inbox::InboxTarget::NextTurn,
        message: user_message("m1", "task"),
        wakeup: true,
    });
    wait_for(
        &harness.session,
        |session| !session.typed("assistant/message").is_empty(),
        "the retried step lands",
    );
    drop(thread);
    let calls = host.calls.lock().expect("dispatch log lock");
    let retry_payload = calls
        .iter()
        .find(|(event, _)| event == super::EVENT_REQUEST_FINISH)
        .map(|(_, payload)| payload)
        .expect("one request-error crossing");
    let payload: serde_json::Value = serde_json::from_slice(retry_payload).expect("payload json");
    assert_eq!(payload["sessionId"], "s1");
    assert_eq!(payload["reason"]["kind"], "error");
    assert_eq!(payload["reason"]["failure"]["code"], "SERVER");
    drop(calls);
    let count = {
        let session = harness.session.lock().expect("test session lock");
        session.typed("assistant/attempt").len()
    };
    assert!(count > 0);
}

/// The two-stage carrier end to end: a wire ruling with the full
/// identity parks the loop for the scheduled delay, then the loop
/// appends the durable transition and re-enters the step.
#[test]
fn provider_retry_wire_ruling_appends_retry_started_and_retries() {
    let session = Arc::new(Mutex::new(TestSession::new()));
    let host = Arc::new(DispatchHost {
        session: Arc::clone(&session),
        calls: Mutex::new(Vec::new()),
        replies: Mutex::new(
            std::iter::once((
                super::EVENT_REQUEST_FINISH.to_owned(),
                br#"{"kind":"retry","delayMs":0,"retryId":"r-1","retry":1}"#.to_vec(),
            ))
            .collect(),
        ),
    });
    let (harness, _host) = harness_with_dispatch(
        vec![
            Script {
                chunks: vec![finish_error("transport down")],
                cancel_after_first_batch: false,
                followup_after_cancel: false,
                prepare_no_adapter: false,
            },
            ScriptedLlm::text_generation("recovered"),
        ],
        session,
        host,
    );
    let thread = DriverThread::spawn(harness.driver, Arc::clone(&harness.mailbox));
    harness.mailbox.enqueue(InboundCommand::Input {
        target: crate::inbox::InboxTarget::NextTurn,
        message: user_message("m1", "task"),
        wakeup: true,
    });
    wait_for(
        &harness.session,
        |session| !session.typed("assistant/message").is_empty(),
        "the retried step lands",
    );
    drop(thread);
    let started: Vec<fr_wire::event::SessionEventData> = {
        let session = harness.session.lock().expect("test session lock");
        session
            .typed("llm/retry-started")
            .iter()
            .map(|event| event.data.clone())
            .collect()
    };
    assert_eq!(started.len(), 1, "one durable transition after the wait");
    let fr_wire::event::SessionEventData::Unknown(payload) = &started[0] else {
        panic!("the transition is an extension event");
    };
    assert_eq!(payload.data["retryId"], "r-1");
    assert_eq!(payload.data["retry"], 1);
}

/// A cancel peeked during the backoff park ends the wait before the
/// deadline: the decision drops, `llm/retry-started` never lands,
/// and the original failure classifies the turn (the dsh cancelled
/// wait twin).
#[test]
fn cancel_during_the_retry_wait_skips_retry_started_and_aborts() {
    let session = Arc::new(Mutex::new(TestSession::new()));
    let host = Arc::new(DispatchHost {
        session: Arc::clone(&session),
        calls: Mutex::new(Vec::new()),
        replies: Mutex::new(
            std::iter::once((
                super::EVENT_REQUEST_FINISH.to_owned(),
                br#"{"kind":"retry","delayMs":30000,"retryId":"r-1","retry":1}"#.to_vec(),
            ))
            .collect(),
        ),
    });
    let (harness, _host) = harness_with_dispatch(
        vec![Script {
            chunks: vec![finish_error("transport down")],
            cancel_after_first_batch: false,
            followup_after_cancel: false,
            prepare_no_adapter: false,
        }],
        session,
        host,
    );
    let thread = DriverThread::spawn(harness.driver, Arc::clone(&harness.mailbox));
    harness.mailbox.enqueue(InboundCommand::Input {
        target: crate::inbox::InboxTarget::NextTurn,
        message: user_message("m1", "task"),
        wakeup: true,
    });
    // The cancel lands only once the failed attempt is durable and
    // the loop is parked inside the backoff (the 30s deadline makes
    // the window wide; the wait observes the queued command without
    // any sleep racing).
    wait_for(
        &harness.session,
        |session| !session.typed("assistant/attempt").is_empty(),
        "the failed attempt settles",
    );
    harness.mailbox.enqueue(InboundCommand::Cancel {
        cause: fr_wire::event::CancelCause::User,
        keep_inbox: true,
    });
    wait_for(
        &harness.session,
        |session| !session.typed("turn/end").is_empty(),
        "the aborted turn settles",
    );
    drop(thread);
    let session = harness.session.lock().expect("test session lock");
    assert_eq!(
        session.typed("llm/retry-started").len(),
        0,
        "a cancelled wait never appends the transition",
    );
    assert_eq!(session.typed("assistant/message").len(), 0);
    assert_eq!(session.typed("assistant/attempt").len(), 1);
}

/// A send racing the remote maintenance window latches behind it and
/// replays when the window converges (the dsh `wakeRequested` replay
/// through the wire maintenance face).
#[test]
fn send_during_the_maintenance_window_latches_and_replays() {
    let harness = harness(vec![
        ScriptedLlm::text_generation("first"),
        ScriptedLlm::text_generation("replayed"),
    ]);
    let thread = DriverThread::spawn(harness.driver, Arc::clone(&harness.mailbox));
    harness.mailbox.enqueue(InboundCommand::Input {
        target: crate::inbox::InboxTarget::NextTurn,
        message: user_message("m1", "first"),
        wakeup: true,
    });
    wait_for(
        &harness.session,
        |session| !session.typed("turn/end").is_empty(),
        "the first turn ends",
    );
    let token = harness
        .mailbox
        .maintenance_begin("s1")
        .expect("the window opens on an idle loop");
    harness.mailbox.enqueue(InboundCommand::Input {
        target: crate::inbox::InboxTarget::NextTurn,
        message: user_message("m2", "latched"),
        wakeup: true,
    });
    std::thread::sleep(std::time::Duration::from_millis(150));
    let ended = harness
        .session
        .lock()
        .expect("test session lock")
        .typed("turn/end")
        .len();
    assert_eq!(ended, 1, "the latched send opens no turn during the window");
    harness
        .mailbox
        .maintenance_end(&token)
        .expect("the window closes");
    harness.mailbox.enqueue(InboundCommand::MaintenanceEnd);
    wait_for(
        &harness.session,
        |session| session.typed("turn/end").len() >= 2,
        "the replayed turn ends",
    );
    drop(thread);
}

#[test]
fn inbox_mutate_edits_and_removes_a_pending_occurrence() {
    // The loop thread owns the folded inbox, so the mutation rides a
    // queued command. A parked driver applies it on its next wake; an
    // edit swaps the block text in place, a remove drops the row.
    let harness = harness(Vec::new());
    let thread = DriverThread::spawn(harness.driver, Arc::clone(&harness.mailbox));
    harness.mailbox.enqueue(InboundCommand::Input {
        target: crate::inbox::InboxTarget::NextTurn,
        message: user_message("m1", "original"),
        wakeup: true,
    });
    // The inbox splice lands as a committed event the loop applies even
    // with no model script: enqueue a mutation for the same id and watch
    // the two committed splices arrive.
    harness.mailbox.enqueue(InboundCommand::Mutate {
        item_id: fr_wire::ids::MessageId::new("m1"),
        action: super::InboxMutateAction::Edit {
            content: vec![ContentBlock::Known(KnownContentBlock::Text {
                text: "edited".to_owned(),
            })],
        },
    });
    wait_for(
        &harness.session,
        |session| session.typed("agent/inbox/spliced").len() >= 2,
        "the edit splice commits",
    );
    let splices = harness
        .session
        .lock()
        .expect("test session lock")
        .typed("agent/inbox/spliced")
        .len();
    assert!(splices >= 2, "the edit is a committed splice");
    harness.mailbox.enqueue(InboundCommand::Mutate {
        item_id: fr_wire::ids::MessageId::new("m1"),
        action: super::InboxMutateAction::Remove,
    });
    wait_for(
        &harness.session,
        |session| session.typed("agent/inbox/spliced").len() >= 3,
        "the remove splice commits",
    );
    drop(thread);
}

/// A cancel during the window arms the window's abort flag the remote
/// job polls (the dsh mid-flight signal face; phase mirror or not).
#[test]
fn cancel_during_the_window_arms_the_abort_flag() {
    let harness = harness(vec![ScriptedLlm::text_generation("hello")]);
    let thread = DriverThread::spawn(harness.driver, Arc::clone(&harness.mailbox));
    let token = harness
        .mailbox
        .maintenance_begin("s1")
        .expect("the window opens");
    harness.mailbox.enqueue(InboundCommand::Cancel {
        cause: CancelCause::User,
        keep_inbox: false,
    });
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
    let mut aborted = false;
    while std::time::Instant::now() < deadline {
        aborted = harness
            .mailbox
            .maintenance_poll(&token)
            .expect("the window still answers");
        if aborted {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    drop(thread);
    assert!(aborted, "the driver's cancel arm set the window flag");
}
