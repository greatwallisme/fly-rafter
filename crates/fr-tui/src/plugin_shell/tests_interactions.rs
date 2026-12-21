use super::Ask;
use super::AskKind;
use super::BusEvent;
use super::HostLink;
use super::INTERACTION_METHOD_APPROVAL;
use super::INTERACTION_METHOD_QUESTION;
use super::INTERACTION_WAIT_SLICE;
use super::ShellState;
use super::UiCore;
use super::fold_bus_pop;
use super::serve_interaction;
use super::test_support::*;
use crate::bus::Pop;
use crate::keys::ApprovalChoice;
use crate::keys::KeyAction;
use crate::model::Block;
use crossterm::event::KeyCode;
use fr_wire::content::RawObject;
use fr_wire::event::SessionEvent;
use fr_wire::event::SessionEventData;
use fr_wire::event::ToolCallData;
use fr_wire::ids::SessionSeq;
use fr_wire::ids::ToolCallId;
use serde_json::Value;
use serde_json::json;
use std::sync::atomic::Ordering;
use std::sync::mpsc::channel;

#[test]
fn serve_interaction_round_trips_an_approval_answer() {
    let link = FakeLink::default();
    let state = ShellState::new(HostLink::new(host_exports(&link)));
    let mut ask_rx = state
        .ask_rx
        .lock()
        .expect("ask rx")
        .take()
        .expect("ui lane");
    let responder = std::thread::spawn(move || {
        let ask = ask_rx.blocking_recv().expect("approval ask");
        let AskKind::Approval {
            agent,
            tool,
            kind,
            call_id,
            subject,
            ..
        } = ask.kind
        else {
            panic!("approval ask kind");
        };
        assert_eq!(agent, "s1");
        assert_eq!(tool, "bash");
        assert_eq!(kind, "command");
        assert_eq!(call_id.as_deref(), Some("c1"));
        assert_eq!(subject.as_deref(), Some("cargo test"));
        ask.reply
            .send(json!({"answer": "allowed-once"}))
            .expect("reply lane");
    });
    let payload = br#"{"agent":"s1","tool_name":"bash","call_id":"c1","subject":"cargo test"}"#;
    let reply = serve_interaction(&state, INTERACTION_METHOD_APPROVAL, payload).expect("serve");
    let value: Value = serde_json::from_slice(&reply).expect("json");
    assert_eq!(value, json!({"answer": "allowed-once"}));
    responder.join().expect("responder joins");
    assert_eq!(
        link.calls(),
        Vec::new(),
        "the serve arm never requires itself"
    );
}

#[test]
fn serve_interaction_round_trips_a_question_batch() {
    let link = FakeLink::default();
    let state = ShellState::new(HostLink::new(host_exports(&link)));
    let mut ask_rx = state
        .ask_rx
        .lock()
        .expect("ask rx")
        .take()
        .expect("ui lane");
    let responder = std::thread::spawn(move || {
        let ask = ask_rx.blocking_recv().expect("question ask");
        let AskKind::Question { questions, .. } = ask.kind else {
            panic!("question ask kind");
        };
        assert_eq!(questions.len(), 1);
        assert_eq!(questions[0].id, "q1");
        assert_eq!(questions[0].options.len(), 2);
        ask.reply
            .send(json!({"answers": [{"id": "q1", "selected": ["Red"]}]}))
            .expect("reply lane");
    });
    let payload = br#"{"questions":[{"id":"q1","question":"Pick","options":[{"label":"Red"},{"label":"Blue"}]}]}"#;
    let reply = serve_interaction(&state, INTERACTION_METHOD_QUESTION, payload).expect("serve");
    let value: Value = serde_json::from_slice(&reply).expect("json");
    assert_eq!(
        value,
        json!({"answers": [{"id": "q1", "selected": ["Red"]}]})
    );
    responder.join().expect("responder joins");
}

#[test]
fn serve_interaction_delegates_when_the_ui_lane_is_closed() {
    let link = FakeLink::default();
    let state = ShellState::new(HostLink::new(host_exports(&link)));
    drop(state.ask_rx.lock().expect("ask rx").take());
    let reply = serve_interaction(&state, INTERACTION_METHOD_APPROVAL, b"{}").expect("serve");
    assert_eq!(
        serde_json::from_slice::<Value>(&reply).expect("json"),
        json!({"answer": "delegate"})
    );
    let reply = serve_interaction(&state, INTERACTION_METHOD_QUESTION, b"{}").expect("serve");
    assert_eq!(
        serde_json::from_slice::<Value>(&reply).expect("json"),
        json!({"delegate": true})
    );
}

#[test]
fn a_stopped_ui_answers_the_approval_delegate_within_a_bounded_time() {
    let link = FakeLink::default();
    let state = ShellState::new(HostLink::new(host_exports(&link)));
    // The UI lane stays open, mirroring the exit race: the ask is still
    // deliverable, but the UI loop has already left, so nobody will
    // apply it. Only the stop gate can end the wait. A short budget
    // makes the bound meaningful without sleeping out the ceiling.
    let budget = 3 * INTERACTION_WAIT_SLICE;
    state.set_interaction_budget(budget);
    state.stop.store(true, Ordering::SeqCst);
    let started = std::time::Instant::now();
    let reply = serve_interaction(&state, INTERACTION_METHOD_APPROVAL, b"{}").expect("serve");
    assert_eq!(
        serde_json::from_slice::<Value>(&reply).expect("json"),
        json!({"answer": "delegate"})
    );
    assert!(
        started.elapsed() < budget,
        "a preset stop must break the wait without parking to the budget"
    );
}

#[test]
fn a_stopped_ui_answers_the_question_delegate_within_a_bounded_time() {
    let link = FakeLink::default();
    let state = ShellState::new(HostLink::new(host_exports(&link)));
    let budget = 3 * INTERACTION_WAIT_SLICE;
    state.set_interaction_budget(budget);
    state.stop.store(true, Ordering::SeqCst);
    let started = std::time::Instant::now();
    let reply = serve_interaction(&state, INTERACTION_METHOD_QUESTION, b"{}").expect("serve");
    assert_eq!(
        serde_json::from_slice::<Value>(&reply).expect("json"),
        json!({"delegate": true})
    );
    assert!(
        started.elapsed() < budget,
        "a preset stop must break the wait without parking to the budget"
    );
}

#[test]
fn an_elapsed_wait_budget_answers_the_fail_closed_delegate() {
    let link = FakeLink::default();
    let state = ShellState::new(HostLink::new(host_exports(&link)));
    // The ask stays deliverable and the stop flag stays clear: this is
    // the wedged-UI shape, where only the budget can end the wait. A
    // short budget is injected so the proof does not sleep out the
    // production ceiling.
    let budget = 3 * INTERACTION_WAIT_SLICE;
    state.set_interaction_budget(budget);
    let ask_rx = state
        .ask_rx
        .lock()
        .expect("ask rx")
        .take()
        .expect("ui lane");
    let started = std::time::Instant::now();
    let approval =
        serve_interaction(&state, INTERACTION_METHOD_APPROVAL, b"{}").expect("approval serve");
    let question =
        serve_interaction(&state, INTERACTION_METHOD_QUESTION, b"{}").expect("question serve");
    assert_eq!(
        serde_json::from_slice::<Value>(&approval).expect("json"),
        json!({"answer": "delegate"}),
        "the budget must end the approval wait with the fail-closed answer"
    );
    assert_eq!(
        serde_json::from_slice::<Value>(&question).expect("json"),
        json!({"delegate": true}),
        "the budget must end the question wait with the fail-closed answer"
    );
    let elapsed = started.elapsed();
    assert!(
        elapsed >= 2 * INTERACTION_WAIT_SLICE,
        "the wait must actually park on the lane, not return instantly"
    );
    // Both arms park to their own budget (~600 ms each); the sum bound
    // carries one slice of scheduling slack (F1-5's per-arm shape would
    // flake under the documented load family, so the sum is the pin).
    assert!(
        elapsed < 2 * budget + INTERACTION_WAIT_SLICE,
        "the budget must end the wait near its value, not park toward infinity"
    );
    // The two asks are still queued for the (slow) UI; drain them so
    // the senders do not dangle into the next assertion.
    drop(ask_rx);
}

#[test]
fn approval_allowlist_short_circuits_the_modal() {
    let mut core = UiCore::new("s1", "/work", None, None);
    core.model.blocks.push(Block::Tool(crate::model::ToolCard {
        call_id: "c1".to_owned(),
        name: "bash".to_owned(),
        arguments: json!({"command": "cargo test"}).to_string(),
        created_ms: 0,
        started_ms: None,
        finished_ms: None,
        error: None,
        result: None,
        expanded: false,
    }));
    core.model.allow_session = vec!["cargo test".to_owned()];

    let (tx, rx) = channel();
    core.apply_ask(Ask {
        kind: AskKind::Approval {
            agent: "s1".to_owned(),
            tool: "bash".to_owned(),
            kind: "command".to_owned(),
            call_id: Some("c1".to_owned()),
            subject: None,
            reason: None,
        },
        reply: tx,
    });
    assert!(
        core.model.approval.is_none(),
        "no modal on an allowlist hit"
    );
    assert_eq!(rx.recv().expect("reply"), json!({"answer": "allowed-once"}));

    core.model.allow_session.clear();
    let (tx, rx) = channel();
    core.apply_ask(Ask {
        kind: AskKind::Approval {
            agent: "s1".to_owned(),
            tool: "bash".to_owned(),
            kind: "command".to_owned(),
            call_id: Some("c1".to_owned()),
            subject: None,
            reason: None,
        },
        reply: tx,
    });
    let dialog = core.model.approval.as_ref().expect("modal on a miss");
    assert_eq!(dialog.command, "cargo test");
    assert_eq!(
        core.apply_key(key(KeyCode::Char('n')), 0),
        KeyAction::AnswerApproval(ApprovalChoice::Rejected)
    );
    assert_eq!(rx.recv().expect("reply"), json!({"answer": "rejected"}));
}

#[test]
fn approval_answers_ride_the_endpoint_replies() {
    for (code, expected) in [
        (KeyCode::Char('y'), json!({"answer": "allowed-once"})),
        (KeyCode::Char('a'), json!({"answer": "allowed-once"})),
        (KeyCode::Char('n'), json!({"answer": "rejected"})),
        (KeyCode::Esc, json!({"answer": "rejected"})),
    ] {
        let mut core = UiCore::new("s1", "/work", None, None);
        let (tx, rx) = channel();
        core.apply_ask(Ask {
            kind: AskKind::Approval {
                agent: "s1".to_owned(),
                tool: "bash".to_owned(),
                kind: "command".to_owned(),
                call_id: None,
                subject: Some("cargo test".to_owned()),
                reason: None,
            },
            reply: tx,
        });
        let _action = core.apply_key(key(code), 0);
        assert_eq!(rx.recv().expect("reply"), expected, "key {code:?}");
        assert!(core.model.approval.is_none());
        if code == KeyCode::Char('a') {
            assert_eq!(core.model.allow_session, vec!["cargo test".to_owned()]);
        }
    }

    // Up/Down + Enter selects the highlighted option.
    let mut core = UiCore::new("s1", "/work", None, None);
    let (tx, rx) = channel();
    core.apply_ask(Ask {
        kind: AskKind::Approval {
            agent: "s1".to_owned(),
            tool: "bash".to_owned(),
            kind: "command".to_owned(),
            call_id: None,
            subject: Some("cargo test".to_owned()),
            reason: None,
        },
        reply: tx,
    });
    core.apply_key(key(KeyCode::Down), 0);
    let _action = core.apply_key(key(KeyCode::Enter), 0);
    assert_eq!(rx.recv().expect("reply"), json!({"answer": "allowed-once"}));
    assert_eq!(core.model.allow_session, vec!["cargo test".to_owned()]);
}

#[test]
fn ctrl_c_withdraws_the_ask_with_the_cancelled_word() {
    // The card footer promises "ctrl+c cancel request", and the tool
    // pipeline maps the `cancelled` word to a cancellation (not a
    // denial). Pinning the wire word — not merely the modal closing —
    // keeps the endpoint from regressing to `rejected`, which would
    // record a refusal the user never made.
    let mut core = UiCore::new("s1", "/work", None, None);
    let (tx, rx) = channel();
    core.apply_ask(Ask {
        kind: AskKind::Approval {
            agent: "s1".to_owned(),
            tool: "bash".to_owned(),
            kind: "command".to_owned(),
            call_id: None,
            subject: Some("cargo test".to_owned()),
            reason: None,
        },
        reply: tx,
    });
    assert!(core.model.approval.is_some(), "the card parks");
    core.apply_key(ctrl('c'), 0);
    assert!(core.model.approval.is_none(), "the card closes");
    assert_eq!(rx.recv().expect("reply"), json!({"answer": "cancelled"}));
    assert!(
        core.model.allow_session.is_empty(),
        "a withdrawal grants nothing"
    );
}

#[test]
fn a_voided_ask_answers_into_a_notice_instead_of_silently_dying() {
    let mut core = UiCore::new("s1", "/work", None, None);
    // The modal parks; the waiter side then leaves (the budget fired)
    // and drops its receiver, so the reply lane is closed.
    let (tx, rx) = channel();
    core.apply_ask(Ask {
        kind: AskKind::Approval {
            agent: "s1".to_owned(),
            tool: "bash".to_owned(),
            kind: "command".to_owned(),
            call_id: None,
            subject: Some("cargo test".to_owned()),
            reason: None,
        },
        reply: tx,
    });
    assert!(core.model.approval.is_some());
    drop(rx);
    let _action = core.apply_key(key(KeyCode::Char('y')), 0);
    assert!(core.model.approval.is_none(), "the modal still closes");
    assert!(
        core.model.blocks.iter().any(|block| matches!(
            block,
            Block::Notice(notice) if notice.text.contains("voided")
        )),
        "the dropped decision must surface as a notice, not vanish"
    );

    // The question path surfaces the same way.
    let (tx, rx) = channel();
    core.apply_ask(Ask {
        kind: AskKind::Question {
            agent: Some("s1".to_owned()),
            call_id: None,
            questions: vec![crate::model::QuestionView {
                id: "q1".to_owned(),
                header: None,
                question: "Pick".to_owned(),
                detail: None,
                options: vec![],
                multi_select: false,
                approve: None,
                plan_review: false,
            }],
        },
        reply: tx,
    });
    drop(rx);
    let _action = core.apply_key(key(KeyCode::Esc), 0);
    assert!(
        core.model.blocks.iter().any(|block| matches!(
            block,
            Block::Notice(notice) if notice.text.contains("voided")
        )),
        "the dropped cancellation must surface as a notice too"
    );
}

#[test]
fn question_answers_and_cancellation_ride_the_endpoint_replies() {
    let mut core = UiCore::new("s1", "/work", None, None);
    let (tx, rx) = channel();
    core.apply_ask(Ask {
        kind: AskKind::Question {
            agent: Some("s1".to_owned()),
            call_id: None,
            questions: vec![crate::model::QuestionView {
                id: "q1".to_owned(),
                header: None,
                question: "Pick".to_owned(),
                detail: None,
                options: vec![crate::model::QuestionOptionView {
                    label: "Red".to_owned(),
                    description: None,
                }],
                multi_select: false,
                approve: None,
                plan_review: false,
            }],
        },
        reply: tx,
    });
    let _action = core.apply_key(key(KeyCode::Char('1')), 0);
    let reply = rx.recv().expect("answer batch");
    assert_eq!(reply.pointer("/answers/0/selected/0"), Some(&json!("Red")));
    assert!(core.model.question.is_none());

    let (tx, cancelled) = channel();
    core.apply_ask(Ask {
        kind: AskKind::Question {
            agent: Some("s1".to_owned()),
            call_id: None,
            questions: vec![crate::model::QuestionView {
                id: "q1".to_owned(),
                header: None,
                question: "Pick".to_owned(),
                detail: None,
                options: vec![],
                multi_select: false,
                approve: None,
                plan_review: false,
            }],
        },
        reply: tx,
    });
    let _action = core.apply_key(key(KeyCode::Esc), 0);
    assert_eq!(
        cancelled.recv().expect("cancel reply"),
        json!({"cancelled": true})
    );
}

#[test]
fn approval_subject_resolves_without_the_tool_card() {
    let mut core = UiCore::new("s1", "/work", None, None);
    let (tx, rx) = channel();
    let ask = Ask {
        kind: AskKind::Approval {
            agent: "s1".to_owned(),
            tool: "bash".to_owned(),
            kind: "command".to_owned(),
            call_id: Some("c1".to_owned()),
            subject: Some("echo smoke-two --more".to_owned()),
            reason: None,
        },
        reply: tx,
    };
    assert!(core.try_apply_ask(ask).is_none());
    let dialog = core
        .model
        .approval
        .as_ref()
        .expect("modal from the subject");
    assert_eq!(dialog.command, "echo smoke-two --more");
    assert_eq!(
        core.apply_key(key(KeyCode::Char('a')), 0),
        KeyAction::AnswerApproval(ApprovalChoice::AllowedSession)
    );
    assert_eq!(rx.recv().expect("reply"), json!({"answer": "allowed-once"}));
    assert_eq!(
        core.model.allow_session,
        vec!["echo smoke-two --more".to_owned()]
    );

    // A same-prefix command skips the modal next time.
    core.model.approval = None;
    let (tx, skipped) = channel();
    let ask = Ask {
        kind: AskKind::Approval {
            agent: "s1".to_owned(),
            tool: "bash".to_owned(),
            kind: "command".to_owned(),
            call_id: Some("c2".to_owned()),
            subject: Some("echo smoke-two --more again".to_owned()),
            reason: None,
        },
        reply: tx,
    };
    assert!(core.try_apply_ask(ask).is_none());
    assert!(
        core.model.approval.is_none(),
        "the prefix hits the allowlist"
    );
    assert_eq!(
        skipped.recv().expect("reply"),
        json!({"answer": "allowed-once"})
    );
}

#[test]
fn a_deferred_approval_resolves_once_the_tool_card_folds() {
    let mut core = UiCore::new("s1", "/work", None, None);
    let (tx, rx) = channel();
    let ask = Ask {
        kind: AskKind::Approval {
            agent: "s1".to_owned(),
            tool: "bash".to_owned(),
            kind: "command".to_owned(),
            call_id: Some("c1".to_owned()),
            subject: None,
            reason: None,
        },
        reply: tx,
    };
    let deferred = core.try_apply_ask(ask).expect("the card is missing yet");
    assert!(core.model.approval.is_none());
    core.apply_bus(BusEvent::SessionEvent {
        session_id: "s1".to_owned(),
        event: SessionEvent {
            seq: SessionSeq::new(1).expect("seq"),
            time: 1,
            data: SessionEventData::ToolCall(ToolCallData {
                turn: 1,
                step: 1,
                call_id: ToolCallId("c1".to_owned()),
                name: "bash".to_owned(),
                arguments: json!({"command": "echo smoke-two --more"}).to_string(),
                extra: RawObject::new(),
            }),
            ignorable: None,
            surface_op: None,
            source_event_seqs: None,
        },
    });
    assert!(core.try_apply_ask(deferred).is_none());
    let dialog = core.model.approval.as_ref().expect("modal after the fold");
    assert_eq!(dialog.command, "echo smoke-two --more");

    // The session allowlist prefix skips the modal next time.
    core.model.approval = None;
    core.model.allow_session = vec!["echo smoke-two".to_owned()];
    let (tx, rx_skip) = channel();
    let ask = Ask {
        kind: AskKind::Approval {
            agent: "s1".to_owned(),
            tool: "bash".to_owned(),
            kind: "command".to_owned(),
            call_id: Some("c1".to_owned()),
            subject: None,
            reason: None,
        },
        reply: tx,
    };
    assert!(core.try_apply_ask(ask).is_none());
    assert!(core.model.approval.is_none());
    assert_eq!(
        rx_skip.recv().expect("reply"),
        json!({"answer": "allowed-once"})
    );
    assert!(rx.try_recv().is_err(), "the deferred reply lane is unused");
}

#[test]
fn pressure_input_folds_without_synchronous_measurement() {
    let link = FakeLink::default();
    let host = HostLink::new(host_exports(&link));
    let mut core = UiCore::new("s1", "/work", None, None);
    let event: SessionEvent = serde_json::from_value(json!({
        "type": "user/message",
        "seq": 1,
        "time": 1,
        "surfaceOp": "append",
        "data": {
            "id": "m1",
            "role": "user",
            "content": [{"type": "text", "text": "hello"}],
            "source": {"kind": "user"},
        },
    }))
    .expect("user event");
    let mut deferred = Vec::new();
    let _ = fold_bus_pop(
        &host,
        &mut core,
        Pop::Event(BusEvent::SessionEvent {
            session_id: "s1".to_owned(),
            event,
        }),
        &mut deferred,
    );
    assert!(
        core.context_pressure_pending,
        "the fold marks the pressure sample pending"
    );
    assert!(
        !link.calls().iter().any(|(service, method, _)| {
            service == fr_wire::services::token_meter::SERVICE_NAME
                && *method == fr_wire::services::token_meter::METHOD_MEASURE
        }),
        "the UI fold must not run the blocking measurement synchronously"
    );
}

#[test]
fn pressure_worker_offloads_measurement_and_folds_matching_session() {
    use super::{ContextPressureReply, handle_context_pressure_reply, request_context_pressure};
    use crate::context_pressure::ContextPressureUpdate;
    use std::sync::Arc;
    use std::sync::atomic::AtomicBool;

    let link = FakeLink::default();
    link.script(
        fr_wire::services::token_meter::SERVICE_NAME,
        fr_wire::services::token_meter::METHOD_MEASURE,
        json!({ "totalTokens": 777 }),
    );
    let host = HostLink::new(host_exports(&link));
    let mut core = UiCore::new("s1", "/work", None, None);
    core.context_pressure_pending = true;
    let in_flight = Arc::new(AtomicBool::new(false));
    let (tx, mut rx) = tokio::sync::mpsc::channel::<ContextPressureReply>(4);
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(1)
        .enable_all()
        .build()
        .expect("runtime");
    runtime.block_on(async {
        request_context_pressure(&host, &mut core, &in_flight, &tx);
        assert!(!core.context_pressure_pending);
        assert!(
            in_flight.load(Ordering::SeqCst),
            "the worker holds the single-flight slot while measuring"
        );
        let reply = tokio::time::timeout(std::time::Duration::from_secs(5), rx.recv())
            .await
            .expect("the worker replies before the timeout")
            .expect("the reply lane stays open");
        let mut dirty = false;
        handle_context_pressure_reply(&mut core, &reply, &mut dirty);
        assert!(dirty);
        assert_eq!(core.model.ctx_measured, Some(777));

        let stale = ContextPressureReply {
            session: "s0".to_owned(),
            update: ContextPressureUpdate {
                measured: Some(1),
                ..ContextPressureUpdate::default()
            },
        };
        let mut stale_dirty = false;
        handle_context_pressure_reply(&mut core, &stale, &mut stale_dirty);
        assert!(!stale_dirty, "a stale session reply is dropped");
        assert_eq!(core.model.ctx_measured, Some(777));
    });
    while in_flight.load(Ordering::SeqCst) {
        std::thread::yield_now();
    }
    // A pending sample waits while a measurement is in flight.
    core.context_pressure_pending = true;
    in_flight.store(true, Ordering::SeqCst);
    let calls_before = link.calls().len();
    request_context_pressure(&host, &mut core, &in_flight, &tx);
    assert!(core.context_pressure_pending);
    assert_eq!(link.calls().len(), calls_before);
}

#[test]
fn parked_pressure_worker_keeps_ui_responsive_for_approval() {
    use super::{ContextPressureReply, handle_context_pressure_reply, request_context_pressure};
    use crate::keys::{ApprovalChoice, KeyAction};
    use std::sync::Arc;
    use std::sync::atomic::AtomicBool;

    let link = FakeLink::default();
    link.script(
        fr_wire::services::token_meter::SERVICE_NAME,
        fr_wire::services::token_meter::METHOD_MEASURE,
        json!({ "totalTokens": 900 }),
    );
    // The parked require stands in for the fr-tools-builtin instance
    // lock held by a tool call across its approval wait.
    let gate = link.block(
        fr_wire::services::token_meter::SERVICE_NAME,
        fr_wire::services::token_meter::METHOD_MEASURE,
    );
    let host = HostLink::new(host_exports(&link));
    let mut core = UiCore::new("s1", "/work", None, None);
    core.context_pressure_pending = true;
    let in_flight = Arc::new(AtomicBool::new(false));
    let (tx, mut rx) = tokio::sync::mpsc::channel::<ContextPressureReply>(4);
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(1)
        .enable_all()
        .build()
        .expect("runtime");
    let guard = runtime.enter();
    request_context_pressure(&host, &mut core, &in_flight, &tx);
    gate.wait_until_entered();

    // While the measurement worker is parked, the UI thread still folds
    // and answers the approval ask instead of reaching the 600s budget.
    let (reply_tx, reply_rx) = channel();
    let started = std::time::Instant::now();
    assert!(
        core.try_apply_ask(Ask {
            kind: AskKind::Approval {
                agent: "s1".to_owned(),
                tool: "bash".to_owned(),
                kind: "command".to_owned(),
                call_id: Some("c1".to_owned()),
                subject: Some("echo smoke".to_owned()),
                reason: None,
            },
            reply: reply_tx,
        })
        .is_none()
    );
    assert!(core.model.approval.is_some(), "the approval modal opens");
    assert_eq!(
        core.apply_key(key(KeyCode::Char('y')), 0),
        KeyAction::AnswerApproval(ApprovalChoice::AllowedOnce)
    );
    assert_eq!(
        reply_rx
            .recv_timeout(std::time::Duration::from_secs(1))
            .expect("approval answered while the measurement worker is parked"),
        json!({ "answer": "allowed-once" })
    );
    assert!(
        started.elapsed() < std::time::Duration::from_secs(1),
        "the approval answer must not wait for the parked worker"
    );
    assert!(
        rx.try_recv().is_err(),
        "the measurement worker is still parked before release"
    );

    gate.release();
    drop(guard);
    runtime.block_on(async {
        let reply = tokio::time::timeout(std::time::Duration::from_secs(5), rx.recv())
            .await
            .expect("the worker finishes after the gate releases")
            .expect("the reply lane stays open");
        let mut dirty = false;
        handle_context_pressure_reply(&mut core, &reply, &mut dirty);
        assert!(dirty);
        assert_eq!(core.model.ctx_measured, Some(900));
    });
}

#[test]
fn turn_end_cancels_pending_approval() {
    let link = FakeLink::default();
    let host = HostLink::new(host_exports(&link));
    let mut core = UiCore::new("s1", "/work", None, None);
    let (tx, rx) = channel();
    let ask = Ask {
        reply: tx,
        ..approval_ask()
    };
    assert!(core.try_apply_ask(ask).is_none());
    let mut deferred = Vec::new();
    let _ = fold_bus_pop(
        &host,
        &mut core,
        Pop::Event(BusEvent::SessionEvent {
            session_id: "s1".to_owned(),
            event: turn_end(1),
        }),
        &mut deferred,
    );
    assert_eq!(
        rx.try_recv().expect("delegate")["answer"],
        json!("delegate")
    );
    assert!(core.model.approval.is_none());
}

#[test]
fn turn_end_cancels_pending_question() {
    let link = FakeLink::default();
    let host = HostLink::new(host_exports(&link));
    let mut core = UiCore::new("s1", "/work", None, None);
    let (tx, rx) = channel();
    assert!(
        core.try_apply_ask(Ask {
            reply: tx,
            ..question_ask()
        })
        .is_none()
    );
    let mut deferred = Vec::new();
    let _ = fold_bus_pop(
        &host,
        &mut core,
        Pop::Event(BusEvent::SessionEvent {
            session_id: "s1".to_owned(),
            event: turn_end(1),
        }),
        &mut deferred,
    );
    assert_eq!(rx.try_recv().expect("delegate")["delegate"], json!(true));
    assert!(core.model.question.is_none());
}

#[test]
fn agent_error_cancels_pending_interactions() {
    let link = FakeLink::default();
    let host = HostLink::new(host_exports(&link));
    let mut core = UiCore::new("s1", "/work", None, None);
    let (tx, rx) = channel();
    assert!(
        core.try_apply_ask(Ask {
            reply: tx,
            ..question_ask()
        })
        .is_none()
    );
    let mut deferred = Vec::new();
    let _ = fold_bus_pop(
        &host,
        &mut core,
        Pop::Event(BusEvent::Error {
            session_id: "s1".to_owned(),
            message: "boom".to_owned(),
        }),
        &mut deferred,
    );
    assert_eq!(rx.try_recv().expect("delegate")["delegate"], json!(true));
    assert!(core.model.question.is_none());
}

#[test]
fn session_switch_cancels_pending_interactions() {
    let mut core = UiCore::new("s1", "/work", None, None);
    let (tx, rx) = channel();
    assert!(
        core.try_apply_ask(Ask {
            reply: tx,
            ..approval_ask()
        })
        .is_none()
    );
    let mut deferred = Vec::new();
    core.abandon_session_interactions(&mut deferred);
    assert_eq!(
        rx.try_recv().expect("delegate")["answer"],
        json!("delegate")
    );
    assert!(core.model.approval.is_none());
}

#[test]
fn a_full_ask_lane_answers_the_fail_closed_delegate() {
    let link = FakeLink::default();
    let host = HostLink::new(host_exports(&link));
    let state = ShellState::new(host);
    for _ in 0..super::ASK_CAPACITY {
        let (tx, _rx) = channel();
        state
            .ask_tx
            .try_send(Ask {
                kind: AskKind::Question {
                    agent: Some("s1".to_owned()),
                    call_id: Some("q".to_owned()),
                    questions: Vec::new(),
                },
                reply: tx,
            })
            .expect("fill ask lane");
    }
    let reply = serve_interaction(
        &state,
        INTERACTION_METHOD_APPROVAL,
        br#"{"agent":"s1","tool_name":"bash"}"#,
    )
    .expect("serve");
    let value: Value = serde_json::from_slice(&reply).expect("reply");
    assert_eq!(value["answer"], json!("delegate"));
}
