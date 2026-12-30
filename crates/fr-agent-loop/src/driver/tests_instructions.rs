use super::ToolExecutionMode;
use super::test_support::*;
use crate::plugin_shell::InboundCommand;
use std::sync::Arc;
use std::sync::Mutex;

/// The workspace-instructions fold admits the desired message right
/// after the claimed batch (dsh the `agent/pre-step` listener's
/// `findLastIndex` insert) and leaves nothing pending.
#[test]
fn instructions_fold_admits_desired_after_the_claimed_batch() {
    let calls = Arc::new(Mutex::new(Vec::new()));
    let bridge = RecordingBridge {
        desired: Some(instruction_message("i1")),
        calls: Arc::clone(&calls),
    };
    let harness = harness_with(
        vec![ScriptedLlm::text_generation("done")],
        ToolExecutionMode::Parallel,
        false,
        Vec::new(),
        10,
        |_| {},
        Some(Box::new(bridge)),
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
        "the folded turn ends",
    );
    drop(thread);
    let calls = calls.lock().expect("test bridge lock");
    assert_eq!(calls.len(), 1, "one compose per step boundary");
    assert_eq!(calls[0].claimed, [user_message("m1", "task")]);
    assert_eq!(calls[0].pending, []);
    assert_eq!(calls[0].touched, Vec::<String>::new());
    drop(calls);
    assert_eq!(
        user_message_kinds(&harness.session),
        ["user".to_owned(), "agent-instructions".to_owned()],
        "the desired message follows the claimed batch"
    );
    assert!(
        folded_inbox(&harness.session)
            .next_step
            .iter()
            .all(|message| kinds_of(message) != "agent-instructions")
    );
}

/// A no-step first boundary keeps the desired context pending instead
/// of turning it into a standalone request (dsh
/// agent-instructions/src/index.ts:343-348).
#[test]
fn instructions_stay_pending_on_an_empty_first_boundary() {
    let calls = Arc::new(Mutex::new(Vec::new()));
    let bridge = RecordingBridge {
        desired: Some(instruction_message("i1")),
        calls: Arc::clone(&calls),
    };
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
        Some(Box::new(bridge)),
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
        "the empty boundary turn ends",
    );
    drop(thread);
    assert_eq!(
        user_message_kinds(&harness.session),
        Vec::<String>::new(),
        "the desired message never admits on a no-step turn"
    );
    assert_eq!(
        folded_inbox(&harness.session).next_step,
        [instruction_message("i1")],
        "the context stays pending for the next boundary"
    );
}

/// One `read` tool call whose result settles cleanly: the touched
/// path feeds the next step's compose (dsh the `tools/result`
/// listener collapsed into the pre-step call).
#[test]
fn fs_tool_touches_feed_the_next_compose() {
    let calls = Arc::new(Mutex::new(Vec::new()));
    let bridge = RecordingBridge {
        desired: None,
        calls: Arc::clone(&calls),
    };
    let harness = harness_with(
        vec![read_call_script(), ScriptedLlm::text_generation("done")],
        ToolExecutionMode::Parallel,
        false,
        Vec::new(),
        10,
        |_| {},
        Some(Box::new(bridge)),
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
    drop(thread);
    let calls = calls.lock().expect("test bridge lock");
    assert_eq!(calls.len(), 2, "one compose per step boundary");
    assert_eq!(calls[0].touched, Vec::<String>::new());
    assert_eq!(calls[1].touched, ["/proj/AGENTS.md".to_owned()]);
    drop(calls);
    let tools = harness.tools.lock().expect("tools lock");
    assert_eq!(tools.dispatches.len(), 1);
    assert_eq!(tools.dispatches[0].name, "read");
}

/// The skills transform sits between the waterfall tail and the
/// workspace-instructions fold: it sees the claimed batch only, and
/// its injections commit after the instructions insert (dsh the two
/// `agent/pre-step` listeners' registration order).
#[test]
fn skills_transform_runs_between_the_waterfall_and_the_instructions_fold() {
    let calls = Arc::new(Mutex::new(Vec::new()));
    let skills = SkillsDouble {
        calls: Arc::clone(&calls),
        inject: Some(skill_injection("sk1")),
        fail: None,
    };
    let instructions = RecordingBridge {
        desired: Some(instruction_message("i1")),
        calls: Arc::new(Mutex::new(Vec::new())),
    };
    let mut harness = harness_with(
        vec![ScriptedLlm::text_generation("done")],
        ToolExecutionMode::Parallel,
        false,
        Vec::new(),
        10,
        |_| {},
        Some(Box::new(instructions)),
    );
    harness.driver.set_skills(Box::new(skills));
    let thread = DriverThread::spawn(harness.driver, Arc::clone(&harness.mailbox));
    harness.mailbox.enqueue(InboundCommand::Input {
        target: crate::inbox::InboxTarget::NextTurn,
        message: user_message("m1", "task"),
        wakeup: true,
    });
    wait_for(
        &harness.session,
        |session| !session.typed("turn/end").is_empty(),
        "the skills turn ends",
    );
    drop(thread);
    let calls = calls.lock().expect("test bridge lock");
    assert_eq!(calls.len(), 1, "one transform per step boundary");
    assert_eq!(
        calls[0],
        ["user".to_owned()],
        "the transform sees the claimed batch before the fold"
    );
    drop(calls);
    assert_eq!(
        user_message_kinds(&harness.session),
        [
            "user".to_owned(),
            "agent-instructions".to_owned(),
            "skill-invocation".to_owned(),
        ],
        "the injection commits after the instructions insert"
    );
}

/// A rejected waterfall skips the transform entirely (dsh both
/// pre-step listeners early-return a reject untouched).
#[test]
fn skills_transform_skips_a_rejected_waterfall() {
    let calls = Arc::new(Mutex::new(Vec::new()));
    let skills = SkillsDouble {
        calls: Arc::clone(&calls),
        inject: Some(skill_injection("sk1")),
        fail: None,
    };
    let mut harness = harness_with(
        vec![ScriptedLlm::text_generation("done")],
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
    harness.driver.set_skills(Box::new(skills));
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
    drop(thread);
    let session = harness.session.lock().expect("test session lock");
    assert!(
        session.typed("assistant/message").is_empty(),
        "a rejected boundary spends no model call"
    );
    drop(session);
    let calls = calls.lock().expect("test bridge lock");
    assert_eq!(calls.len(), 0, "the reject reaches the transform skipped");
    drop(calls);
}

/// A transform failure fails the step boundary like the dsh listener
/// throw: the turn ends with the error reason and no model call.
#[test]
fn skills_transform_failure_fails_the_step_boundary() {
    let skills = SkillsDouble {
        calls: Arc::new(Mutex::new(Vec::new())),
        inject: None,
        fail: Some("skills service call failed: transport: boom".to_owned()),
    };
    let mut harness = harness_with(
        vec![ScriptedLlm::text_generation("done")],
        ToolExecutionMode::Parallel,
        false,
        Vec::new(),
        10,
        |_| {},
        None,
    );
    harness.driver.set_skills(Box::new(skills));
    let thread = DriverThread::spawn(harness.driver, Arc::clone(&harness.mailbox));
    harness.mailbox.enqueue(InboundCommand::Input {
        target: crate::inbox::InboxTarget::NextTurn,
        message: user_message("m1", "task"),
        wakeup: true,
    });
    wait_for(
        &harness.session,
        |session| !session.typed("turn/end").is_empty(),
        "the failed skills turn ends",
    );
    drop(thread);
    let reason = turn_end_reason(&harness.session, 0);
    assert_eq!(reason["reason"]["kind"], "error");
    assert!(
        reason["reason"]["error"]["message"]
            .as_str()
            .unwrap_or_default()
            .contains("skills service call failed: transport: boom"),
        "{reason}"
    );
    let session = harness.session.lock().expect("test session lock");
    assert!(
        session.typed("assistant/message").is_empty(),
        "the failed boundary spends no model call"
    );
    drop(session);
    let tools = harness.tools.lock().expect("tools lock");
    assert_eq!(tools.captured, 1, "the step captured before the failure");
    assert_eq!(
        tools.released,
        vec![7],
        "the failed pre-step releases its capture"
    );
}

/// The model step captures the tool declarations before assembly and
/// releases them after the step; every call of the step carries the step
/// id (dsh `ToolStep.capture` + `tools.execute({toolStep})`).
#[test]
fn the_model_step_captures_and_releases_its_tool_declarations() {
    let harness = harness_with(
        vec![read_call_script(), ScriptedLlm::text_generation("done")],
        ToolExecutionMode::Parallel,
        false,
        Vec::new(),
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
    drop(thread);
    let tools = harness.tools.lock().expect("tools lock");
    assert_eq!(tools.captured, 2, "one capture per model step");
    assert_eq!(tools.dispatches.len(), 1);
    assert_eq!(tools.dispatches[0].tool_step, Some(7));
    assert_eq!(tools.released, vec![7, 7], "each step releases its capture");
}
