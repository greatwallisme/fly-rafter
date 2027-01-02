// Rust guideline compliant 2026-12-31
//! Driver state-machine tests over a scripted seam double (the dsh
//! goal-round-driver behavioral clips).

use std::collections::HashMap;
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};

use serde_json::{Value, json};

use crate::driver::{Driver, DriverSeams, GoalView, PreStepNext, PreStepOutcome};
use crate::prompt::render_goal_round_prompt;

/// One recorded goal block call: session, id, revision, code, message.
type Blocked = (String, String, i64, String, String);

#[derive(Debug, Default)]
struct Fake {
    live: Mutex<HashMap<String, String>>,
    goals: Mutex<HashMap<String, GoalView>>,
    followups: Mutex<Vec<(String, Value)>>,
    prepends: Mutex<Vec<(String, Value)>>,
    cancels: Mutex<Vec<(String, Value, bool)>>,
    disarms: Mutex<Vec<String>>,
    pauses: Mutex<Vec<(String, String, i64)>>,
    blocks: Mutex<Vec<Blocked>>,
    flushes: Mutex<Vec<String>>,
    removed: Mutex<Vec<(String, String)>>,
    progressing: AtomicBool,
    fail_followup: Mutex<Option<String>>,
    fail_prepend: Mutex<Option<String>>,
    warnings: Mutex<Vec<String>>,
}

impl Fake {
    fn set_goal(&self, session: &str, goal: GoalView) {
        self.goals
            .lock()
            .expect("lock")
            .insert(session.to_owned(), goal);
    }

    fn set_status(&self, session: &str, status: &str) {
        self.live
            .lock()
            .expect("lock")
            .insert(session.to_owned(), status.to_owned());
    }

    fn followups(&self) -> Vec<(String, Value)> {
        self.followups.lock().expect("lock").clone()
    }

    fn last_followup(&self) -> (String, Value) {
        self.followups
            .lock()
            .expect("lock")
            .last()
            .cloned()
            .expect("followup recorded")
    }
}

impl DriverSeams for Fake {
    fn agent_list(&self) -> Result<Vec<String>, String> {
        Ok(self.live.lock().expect("lock").keys().cloned().collect())
    }

    fn agent_status(&self, session: &str) -> Option<String> {
        self.live.lock().expect("lock").get(session).cloned()
    }

    fn followup(&self, session: &str, message: &Value) -> Result<(), String> {
        let failure = self.fail_followup.lock().expect("lock").clone();
        if let Some(error) = failure {
            return Err(error);
        }
        self.followups
            .lock()
            .expect("lock")
            .push((session.to_owned(), message.clone()));
        Ok(())
    }

    fn cancel(&self, session: &str, cause: &Value, keep_inbox: bool) -> Result<(), String> {
        self.cancels
            .lock()
            .expect("lock")
            .push((session.to_owned(), cause.clone(), keep_inbox));
        Ok(())
    }

    fn inbox_remove(&self, session: &str, message_id: &str) -> Result<(), String> {
        self.removed
            .lock()
            .expect("lock")
            .push((session.to_owned(), message_id.to_owned()));
        Ok(())
    }

    fn prepend(&self, session: &str, message: &Value) -> Result<(), String> {
        let failure = self.fail_prepend.lock().expect("lock").take();
        if let Some(error) = failure {
            return Err(error);
        }
        self.prepends
            .lock()
            .expect("lock")
            .push((session.to_owned(), message.clone()));
        Ok(())
    }

    fn flush(&self, session: &str) -> Result<(), String> {
        self.flushes.lock().expect("lock").push(session.to_owned());
        Ok(())
    }

    fn goals_get(&self, session: &str) -> Result<Option<GoalView>, String> {
        Ok(self.goals.lock().expect("lock").get(session).cloned())
    }

    fn goals_disarm(&self, session: &str) -> Result<(), String> {
        self.disarms.lock().expect("lock").push(session.to_owned());
        if let Some(goal) = self.goals.lock().expect("lock").get_mut(session) {
            goal.activation = "disarmed".to_owned();
        }
        Ok(())
    }

    fn goals_pause(&self, session: &str, id: &str, revision: i64) -> Result<(), String> {
        self.pauses
            .lock()
            .expect("lock")
            .push((session.to_owned(), id.to_owned(), revision));
        if let Some(goal) = self.goals.lock().expect("lock").get_mut(session) {
            goal.phase = "paused".to_owned();
            goal.activation = "disarmed".to_owned();
            goal.revision = revision + 1;
        }
        Ok(())
    }

    fn goals_block(
        &self,
        session: &str,
        id: &str,
        revision: i64,
        code: &str,
        message: &str,
    ) -> Result<(), String> {
        self.blocks.lock().expect("lock").push((
            session.to_owned(),
            id.to_owned(),
            revision,
            code.to_owned(),
            message.to_owned(),
        ));
        if let Some(goal) = self.goals.lock().expect("lock").get_mut(session) {
            goal.phase = "blocked".to_owned();
            goal.activation = "disarmed".to_owned();
            goal.revision = revision + 1;
        }
        Ok(())
    }

    fn subagent_progressing(&self, _session: &str) -> Result<bool, String> {
        Ok(self.progressing.load(Ordering::SeqCst))
    }

    fn warn(&self, message: &str) {
        self.warnings.lock().expect("lock").push(message.to_owned());
    }
}

fn goal_view(phase: &str, activation: &str, rounds_started: i64, max_goal_rounds: i64) -> GoalView {
    GoalView {
        id: "goal-1".to_owned(),
        revision: 3,
        objective: "Ship verified support".to_owned(),
        phase: phase.to_owned(),
        max_goal_rounds,
        rounds_started,
        activation: activation.to_owned(),
    }
}

fn setup(goal: GoalView) -> (Driver, std::sync::Arc<Fake>) {
    let fake = std::sync::Arc::new(Fake::default());
    let driver = Driver::new(Box::new(SharedFake(std::sync::Arc::clone(&fake))));
    fake.set_status("s1", "idle");
    fake.set_goal("s1", goal);
    (driver, fake)
}

/// Shared handle so tests keep calling the scripted fake after the driver
/// owns a copy.
#[derive(Debug)]
struct SharedFake(std::sync::Arc<Fake>);

impl DriverSeams for SharedFake {
    fn agent_list(&self) -> Result<Vec<String>, String> {
        self.0.agent_list()
    }
    fn agent_status(&self, session: &str) -> Option<String> {
        self.0.agent_status(session)
    }
    fn followup(&self, session: &str, message: &Value) -> Result<(), String> {
        self.0.followup(session, message)
    }
    fn cancel(&self, session: &str, cause: &Value, keep_inbox: bool) -> Result<(), String> {
        self.0.cancel(session, cause, keep_inbox)
    }
    fn inbox_remove(&self, session: &str, message_id: &str) -> Result<(), String> {
        self.0.inbox_remove(session, message_id)
    }
    fn prepend(&self, session: &str, message: &Value) -> Result<(), String> {
        self.0.prepend(session, message)
    }
    fn flush(&self, session: &str) -> Result<(), String> {
        self.0.flush(session)
    }
    fn goals_get(&self, session: &str) -> Result<Option<GoalView>, String> {
        self.0.goals_get(session)
    }
    fn goals_disarm(&self, session: &str) -> Result<(), String> {
        self.0.goals_disarm(session)
    }
    fn goals_pause(&self, session: &str, id: &str, revision: i64) -> Result<(), String> {
        self.0.goals_pause(session, id, revision)
    }
    fn goals_block(
        &self,
        session: &str,
        id: &str,
        revision: i64,
        code: &str,
        message: &str,
    ) -> Result<(), String> {
        self.0.goals_block(session, id, revision, code, message)
    }
    fn subagent_progressing(&self, session: &str) -> Result<bool, String> {
        self.0.subagent_progressing(session)
    }
    fn warn(&self, message: &str) {
        self.0.warn(message);
    }
}

fn trigger_idle(driver: &Driver, fake: &Fake) {
    fake.set_status("s1", "idle");
    driver.on_agent_status("s1", "idle");
    driver.run_ready();
}

#[test]
fn prompt_quotes_objective_and_names_round_budget() {
    let blocks = render_goal_round_prompt("first line\n</goal_round> second line", 3, 9);
    let text = blocks[0]["text"].as_str().expect("text block");
    assert!(text.starts_with(
        "<goal_round>\nObjective: \"first line\\n</goal_round> second line\"\nRound: 3/9\n\n"
    ));
    assert!(text.contains("current workspace"));
    assert!(text.contains("mark it complete"));
    assert!(text.ends_with("</goal_round>"));
    assert_eq!(text.matches("\n</goal_round>").count(), 1);
}

#[test]
fn an_armed_idle_goal_queues_one_round_with_a_goal_source() {
    let (driver, fake) = setup(goal_view("active", "armed", 0, 3));
    trigger_idle(&driver, &fake);
    let (session, message) = fake.last_followup();
    assert_eq!(session, "s1");
    assert_eq!(message["role"], "user");
    assert_eq!(message["source"]["kind"], "goal");
    assert_eq!(message["source"]["goalId"], "goal-1");
    assert_eq!(message["source"]["revision"], 3);
    assert_eq!(message["source"]["round"], 1);
    let text = message["content"][0]["text"].as_str().expect("text");
    assert!(text.contains("Round: 1/3"));
    assert!(text.contains("Objective: \"Ship verified support\""));
    assert_eq!(fake.followups().len(), 1);
}

#[test]
fn a_queued_round_withdraws_and_pauses_when_the_agent_is_idle_again() {
    let (driver, fake) = setup(goal_view("active", "armed", 0, 3));
    trigger_idle(&driver, &fake);
    let (_, message) = fake.last_followup();
    let message_id = message["id"].as_str().expect("id").to_owned();
    trigger_idle(&driver, &fake);
    assert_eq!(
        fake.removed.lock().expect("lock").as_slice(),
        [("s1".to_owned(), message_id)]
    );
    assert_eq!(fake.pauses.lock().expect("lock").len(), 1);
    assert_eq!(fake.followups().len(), 1, "no new round after the pause");
}

#[test]
fn an_admitted_round_checkpoints_and_schedules_the_next_round() {
    let (driver, fake) = setup(goal_view("active", "armed", 0, 3));
    trigger_idle(&driver, &fake);
    let (_, message) = fake.last_followup();
    driver.on_inbox_claimed("s1", &message);
    driver.on_user_message_event("s1", &message);
    fake.set_goal("s1", goal_view("active", "armed", 1, 3));
    trigger_idle(&driver, &fake);
    assert_eq!(fake.flushes.lock().expect("lock").as_slice(), ["s1"]);
    let (_, second) = fake.last_followup();
    assert_eq!(second["source"]["round"], 2);
    assert!(
        second["content"][0]["text"]
            .as_str()
            .expect("text")
            .contains("Round: 2/3")
    );
}

#[test]
fn round_limit_records_the_round_limit_blocker() {
    let (driver, fake) = setup(goal_view("active", "armed", 3, 3));
    trigger_idle(&driver, &fake);
    assert_eq!(fake.followups().len(), 0);
    let blocks = fake.blocks.lock().expect("lock").clone();
    assert_eq!(blocks.len(), 1);
    assert_eq!(blocks[0].3, "round-limit");
    assert_eq!(
        blocks[0].4,
        "Goal reached its configured limit of 3 rounds."
    );
}

#[test]
fn a_host_pause_cancels_the_running_turn_while_a_model_pause_does_not() {
    let (driver, fake) = setup(goal_view("active", "armed", 0, 3));
    fake.set_status("s1", "running");
    driver.on_agent_status("s1", "running");
    driver.on_goal_changed("s1", "pause", "model", None);
    driver.run_ready();
    assert!(fake.cancels.lock().expect("lock").is_empty());
    driver.on_goal_changed("s1", "pause", "host", None);
    driver.run_ready();
    let cancels = fake.cancels.lock().expect("lock").clone();
    assert_eq!(cancels.len(), 1);
    assert_eq!(cancels[0].0, "s1");
    assert_eq!(cancels[0].1, json!({ "kind": "user" }));
    assert!(cancels[0].2, "keepInbox is true");
}

#[test]
fn a_user_cancelled_round_pauses_the_goal_at_the_next_idle_point() {
    let (driver, fake) = setup(goal_view("active", "armed", 0, 3));
    trigger_idle(&driver, &fake);
    let (_, message) = fake.last_followup();
    driver.on_inbox_claimed("s1", &message);
    driver.on_turn_end(
        "s1",
        &json!({ "kind": "aborted", "reason": { "kind": "user" } }),
    );
    trigger_idle(&driver, &fake);
    assert_eq!(fake.pauses.lock().expect("lock").len(), 1);
    assert_eq!(fake.followups().len(), 1);
}

#[test]
fn max_tokens_and_disposal_aborts_disarm_continuation() {
    let (driver, fake) = setup(goal_view("active", "armed", 0, 3));
    driver.on_turn_end("s1", &json!({ "kind": "max-tokens" }));
    driver.run_ready();
    assert_eq!(fake.disarms.lock().expect("lock").as_slice(), ["s1"]);
    let (driver, fake) = setup(goal_view("active", "armed", 0, 3));
    driver.on_turn_end(
        "s1",
        &json!({ "kind": "aborted", "reason": { "kind": "disposed" } }),
    );
    driver.run_ready();
    assert_eq!(fake.disarms.lock().expect("lock").as_slice(), ["s1"]);
}

#[test]
fn competing_next_turn_input_yields_until_the_next_idle_edge() {
    let (driver, fake) = setup(goal_view("active", "armed", 0, 3));
    let human = json!({
        "role": "user",
        "id": "human-1",
        "content": [{ "type": "text", "text": "hold on" }],
        "source": { "kind": "user" },
    });
    driver.on_inbox_inserted("s1", &human, true);
    trigger_idle(&driver, &fake);
    // The idle edge clears the competing flag and resumes on the next pass.
    assert_eq!(fake.followups().len(), 1);
    let (driver, fake) = setup(goal_view("active", "armed", 0, 3));
    let injected = json!({
        "role": "user",
        "id": "ctx-1",
        "content": [{ "type": "text", "text": "context" }],
        "source": { "kind": "user" },
    });
    driver.on_inbox_inserted("s1", &injected, false);
    trigger_idle(&driver, &fake);
    assert_eq!(fake.followups().len(), 1);
}

#[test]
fn a_followup_failure_blocks_the_goal_with_queue_failed() {
    let (driver, fake) = setup(goal_view("active", "armed", 0, 3));
    *fake.fail_followup.lock().expect("lock") = Some("boom".to_owned());
    trigger_idle(&driver, &fake);
    let blocks = fake.blocks.lock().expect("lock").clone();
    assert_eq!(blocks.len(), 1);
    assert_eq!(blocks[0].3, "queue-failed");
    assert_eq!(blocks[0].4, "Could not queue goal round 1: boom");
}

#[test]
fn pre_step_validates_and_marks_the_round_as_a_new_request_series() {
    let (driver, fake) = setup(goal_view("active", "armed", 0, 3));
    trigger_idle(&driver, &fake);
    let (_, message) = fake.last_followup();
    driver.on_inbox_claimed("s1", &message);
    let payload = json!({
        "sessionId": "s1",
        "messages": [message],
        "turn": 1,
        "step": 1,
        "modelSelection": { "provider": "p", "model": "m" },
    });
    assert_eq!(driver.pre_step(&payload, true), PreStepOutcome::Defer);
    let next = driver.pre_step_next(true, Some(&payload));
    let PreStepNext::Reply(decision) = next else {
        panic!("the settled chain must answer a decision");
    };
    assert_eq!(decision["kind"], "enter");
    assert_eq!(decision["startsRequestSeries"], true);
    assert_eq!(decision["messages"][0]["id"], message["id"]);
}

#[test]
fn a_stale_reservation_rejects_and_restores_other_claimed_messages() {
    let (driver, fake) = setup(goal_view("active", "armed", 0, 3));
    trigger_idle(&driver, &fake);
    let (_, message) = fake.last_followup();
    let human = json!({
        "role": "user",
        "id": "human-2",
        "content": [{ "type": "text", "text": "also do this" }],
        "source": { "kind": "user" },
    });
    let human_later = json!({
        "role": "user",
        "id": "human-3",
        "content": [{ "type": "text", "text": "and this" }],
        "source": { "kind": "user" },
    });
    // Human work inserted while the reservation is still queued marks it
    // stale before the claimed batch reaches the pre-step fence.
    driver.on_inbox_inserted("s1", &human, true);
    driver.on_inbox_inserted("s1", &human_later, true);
    driver.on_inbox_claimed("s1", &message);
    let payload = json!({
        "sessionId": "s1",
        "messages": [message, human, human_later],
        "turn": 1,
        "step": 1,
        "modelSelection": { "provider": "p", "model": "m" },
    });
    let outcome = driver.pre_step(&payload, false);
    assert_eq!(outcome, PreStepOutcome::Reply(json!({ "kind": "reject" })));
    driver.run_ready();
    let prepends = fake.prepends.lock().expect("lock").clone();
    assert_eq!(prepends.len(), 2);
    // Reverse prepends keep the original claimed order at the queue head:
    // prepend(human-3) then prepend(human-2) leaves [human-2, human-3].
    assert_eq!(prepends[0].1["id"], "human-3");
    assert_eq!(prepends[1].1["id"], "human-2");
}

#[test]
fn a_failed_prepend_retains_the_remaining_claimed_messages() {
    let (driver, fake) = setup(goal_view("active", "armed", 0, 3));
    trigger_idle(&driver, &fake);
    let (_, message) = fake.last_followup();
    let human = json!({
        "role": "user",
        "id": "human-2",
        "content": [{ "type": "text", "text": "also do this" }],
        "source": { "kind": "user" },
    });
    let human_later = json!({
        "role": "user",
        "id": "human-3",
        "content": [{ "type": "text", "text": "and this" }],
        "source": { "kind": "user" },
    });
    driver.on_inbox_inserted("s1", &human, true);
    driver.on_inbox_inserted("s1", &human_later, true);
    driver.on_inbox_claimed("s1", &message);
    *fake.fail_prepend.lock().expect("lock") = Some("boom".to_owned());
    let payload = json!({
        "sessionId": "s1",
        "messages": [message, human, human_later],
        "turn": 1,
        "step": 1,
        "modelSelection": { "provider": "p", "model": "m" },
    });
    assert_eq!(
        driver.pre_step(&payload, false),
        PreStepOutcome::Reply(json!({ "kind": "reject" }))
    );
    driver.run_ready();
    assert!(
        fake.prepends.lock().expect("lock").is_empty(),
        "the first refused restore records nothing"
    );
    assert!(
        fake.warnings
            .lock()
            .expect("lock")
            .iter()
            .any(|line| line.contains("retaining the remaining messages")),
        "the refusal names the retained input"
    );
    // The next drive pass retries the retained pair in reverse prepend order.
    fake.set_status("s1", "idle");
    driver.on_agent_status("s1", "idle");
    driver.run_ready();
    let prepends = fake.prepends.lock().expect("lock").clone();
    let ids: Vec<&str> = prepends
        .iter()
        .filter_map(|(_, message)| message["id"].as_str())
        .collect();
    assert_eq!(ids, vec!["human-3", "human-2"]);
}

#[test]
fn a_downstream_reject_blocks_the_armed_revision_with_prompt_rejected() {
    let (driver, fake) = setup(goal_view("active", "armed", 0, 3));
    trigger_idle(&driver, &fake);
    let (_, message) = fake.last_followup();
    driver.on_inbox_claimed("s1", &message);
    let payload = json!({
        "sessionId": "s1",
        "messages": [message],
        "turn": 1,
        "step": 1,
        "modelSelection": { "provider": "p", "model": "m" },
    });
    assert_eq!(driver.pre_step(&payload, true), PreStepOutcome::Defer);
    let next = driver.pre_step_next(true, Some(&json!({ "kind": "reject" })));
    assert_eq!(next, PreStepNext::Reply(json!({ "kind": "reject" })));
    driver.run_ready();
    let blocks = fake.blocks.lock().expect("lock").clone();
    assert_eq!(blocks.len(), 1);
    assert_eq!(blocks[0].3, "prompt-rejected");
    assert_eq!(
        blocks[0].4,
        "Goal round was rejected before entering its step."
    );
}

#[test]
fn shutdown_disarms_and_cancels_active_rounds_with_the_parent_cause() {
    let (driver, fake) = setup(goal_view("active", "armed", 0, 3));
    trigger_idle(&driver, &fake);
    fake.set_status("s1", "running");
    driver.begin_shutdown();
    assert!(driver.stopping());
    assert_eq!(fake.disarms.lock().expect("lock").as_slice(), ["s1"]);
    let cancels = fake.cancels.lock().expect("lock").clone();
    assert_eq!(cancels.len(), 1);
    assert_eq!(cancels[0].1, json!({ "kind": "parent" }));
    assert!(!cancels[0].2);
}

#[test]
fn a_disposed_session_drops_its_driver_state() {
    let (driver, fake) = setup(goal_view("active", "armed", 0, 3));
    driver.on_session_disposed("s1");
    driver.run_ready();
    assert_eq!(fake.followups().len(), 0);
}
