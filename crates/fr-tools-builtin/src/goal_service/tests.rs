use super::*;
use serde_json::json;

/// One scripted seam core: an in-memory log per session and the
/// relay answers.
#[derive(Debug, Default)]
struct FakeSeams {
    logs: std::sync::Mutex<HashMap<String, Vec<Value>>>,
    /// The captured activation-edge payloads (the emit seam test
    /// surface).
    emitted: std::sync::Mutex<Vec<(String, Value)>>,
    /// The captured `goal/changed` payloads (the driver seam).
    changed: std::sync::Mutex<Vec<(String, Value)>>,
    /// One event kind appended just before the next goal/change write
    /// (the concurrent-writer interleaving probe).
    interleave: std::sync::Mutex<Option<String>>,
}

/// The shared handle (services over one log).
#[derive(Debug, Default, Clone)]
struct SharedSeams(std::sync::Arc<FakeSeams>);

impl std::ops::Deref for SharedSeams {
    type Target = FakeSeams;

    fn deref(&self) -> &FakeSeams {
        &self.0
    }
}

impl GoalSeams for SharedSeams {
    fn read_log(&self, session: &str) -> Result<Option<ColdGoalLog>, String> {
        let logs = self.logs.lock().expect("lock");
        Ok(logs.get(session).map(|events| ColdGoalLog {
            inherited_event_count: 0,
            events: events.clone(),
            is_subagent: false,
        }))
    }

    fn append_change(&self, session: &str, change: &Value) -> Result<i64, String> {
        let mut logs = self.logs.lock().expect("lock");
        let events = logs.entry(session.to_owned()).or_default();
        let interleaved = self.interleave.lock().expect("interleave lock").take();
        if let Some(kind) = interleaved {
            let seq = i64::try_from(events.len()).unwrap_or(i64::MAX);
            events.push(json!({ "seq": seq, "type": kind, "data": {} }));
        }
        let seq = i64::try_from(events.len()).unwrap_or(i64::MAX);
        events.push(json!({ "seq": seq, "type": crate::goal::CHANGE_EVENT, "data": change }));
        drop(logs);
        Ok(seq)
    }

    fn projection_state(&self, _session: &str, _key: &str) -> Result<Option<Value>, String> {
        Ok(None)
    }

    fn emit_activation_changed(&self, session: &str, payload: &Value) {
        self.emitted
            .lock()
            .expect("emitted lock")
            .push((session.to_owned(), payload.clone()));
    }

    fn emit_changed(&self, session: &str, payload: &Value) {
        self.changed
            .lock()
            .expect("changed lock")
            .push((session.to_owned(), payload.clone()));
    }
}

/// A clock seam returning a fixed stamp.
fn fixed_clock(at: i64) -> Box<dyn Fn() -> i64 + Send + Sync> {
    Box::new(move || at)
}

#[test]
fn create_commits_the_dsh_shape_and_arms() {
    let seams = SharedSeams::default();
    let service = Goals::with_clock(Box::new(seams.clone()), fixed_clock(1_000));
    let view = service
        .create(
            "s1",
            &CreateGoalRequest {
                objective: "  ship it  ".to_owned(),
                max_goal_rounds: None,
            },
        )
        .expect("create");
    // The objective normalizes; the id is a fresh goal- uuid; the
    // view arms and carries the create stamps.
    assert_eq!(view.snapshot.objective, "ship it");
    assert!(view.snapshot.id.starts_with("goal-"));
    assert_eq!(view.snapshot.revision, 1);
    assert_eq!(view.snapshot.phase, "active");
    assert_eq!(view.rounds_started, 0);
    assert_eq!(view.created_at, 1_000);
    assert_eq!(view.updated_at, 1_000);
    assert_eq!(view.activation, GoalActivation::Armed);
    // The durable record carries the dsh key order and shape.
    let events = seams
        .logs
        .lock()
        .expect("lock")
        .get("s1")
        .expect("session log")
        .clone();
    assert_eq!(events.len(), 1);
    let data = &events[0]["data"];
    assert_eq!(
        data.as_object().expect("object").keys().collect::<Vec<_>>(),
        vec![
            "kind",
            "version",
            "operation",
            "goal",
            "roundsStarted",
            "createdAt",
            "updatedAt"
        ]
    );
    assert_eq!(data["operation"], json!("create"));
    assert_eq!(data["goal"]["maxGoalRounds"], json!(256));
    // A second create refuses while active.
    let error = service
        .create(
            "s1",
            &CreateGoalRequest {
                objective: "another".to_owned(),
                max_goal_rounds: None,
            },
        )
        .unwrap_err();
    assert_eq!(error.code, "GOAL_ALREADY_EXISTS");
    assert_eq!(
        error.message,
        format!(
            "goal \"{}\" already exists with phase \"active\"",
            view.snapshot.id
        )
    );
}

#[test]
#[expect(
    clippy::too_many_lines,
    reason = "the family test mirrors the dsh lifecycle one arm per action; splitting it would hide the correspondence"
)]
fn lifecycle_pins_the_transition_family() {
    let seams = SharedSeams::default();
    let service = Goals::with_clock(Box::new(seams), fixed_clock(1_000));
    let created = service
        .create(
            "s1",
            &CreateGoalRequest {
                objective: "ship it".to_owned(),
                max_goal_rounds: Some(2),
            },
        )
        .expect("create");
    let reference = GoalRef {
        id: created.snapshot.id.clone(),
        revision: created.snapshot.revision,
    };
    // An edit without fields refuses.
    assert_eq!(
        service
            .edit(
                "s1",
                &reference,
                &EditGoalRequest {
                    objective: None,
                    max_goal_rounds: None,
                }
            )
            .unwrap_err()
            .message,
        "goal edit requires objective and/or maxGoalRounds"
    );
    // The edit advances the revision and keeps the phase.
    let edited = service
        .edit(
            "s1",
            &reference,
            &EditGoalRequest {
                objective: Some("ship it faster".to_owned()),
                max_goal_rounds: Some(3),
            },
        )
        .expect("edit");
    assert_eq!(edited.snapshot.revision, 2);
    assert_eq!(edited.snapshot.objective, "ship it faster");
    assert_eq!(edited.snapshot.max_goal_rounds, 3);
    // A stale ref refuses with the dsh text.
    let error = service
        .pause(
            "s1",
            &GoalRef {
                id: created.snapshot.id.clone(),
                revision: 1,
            },
        )
        .unwrap_err();
    assert_eq!(error.code, "GOAL_STALE_REVISION");
    // Pause disarms; resume rearms.
    let paused = service
        .pause(
            "s1",
            &GoalRef {
                id: edited.snapshot.id.clone(),
                revision: 2,
            },
        )
        .expect("pause");
    assert_eq!(paused.snapshot.phase, "paused");
    assert_eq!(paused.activation, GoalActivation::Disarmed);
    let resumed = service
        .resume(
            "s1",
            &GoalRef {
                id: edited.snapshot.id.clone(),
                revision: 3,
            },
        )
        .expect("resume");
    assert_eq!(resumed.activation, GoalActivation::Armed);
    // The exhausted budget refuses the resume (rounds 0 < 3 here,
    // so drive rounds through the fold first).
    assert_eq!(edited.snapshot.max_goal_rounds, 3);
    // Block an active goal with the policy reason.
    let blocked = service
        .block(
            "s1",
            &GoalRef {
                id: edited.snapshot.id.clone(),
                revision: 4,
            },
            "model-reported",
            "  upstream down  ",
        )
        .expect("block");
    assert_eq!(blocked.snapshot.phase, "blocked");
    assert_eq!(
        blocked
            .snapshot
            .blocked_reason
            .as_ref()
            .expect("reason")
            .message,
        "upstream down"
    );
    assert_eq!(blocked.activation, GoalActivation::Disarmed);
    // Complete lands the terminal phase; a fresh create replaces.
    let completed = service
        .complete(
            "s1",
            &GoalRef {
                id: edited.snapshot.id,
                revision: 5,
            },
        )
        .expect("complete");
    assert_eq!(completed.snapshot.phase, "complete");
    let replaced = service
        .create(
            "s1",
            &CreateGoalRequest {
                objective: "next".to_owned(),
                max_goal_rounds: None,
            },
        )
        .expect("replace after complete");
    assert_ne!(replaced.snapshot.id, created.snapshot.id);
    // Clear tombstones one past the cleared snapshot.
    let tombstone = service
        .clear(
            "s1",
            &GoalRef {
                id: replaced.snapshot.id.clone(),
                revision: replaced.snapshot.revision,
            },
        )
        .expect("clear");
    assert_eq!(tombstone.revision, replaced.snapshot.revision + 1);
    assert!(service.get("s1").expect("get").is_none());
}

#[test]
fn budget_exhaustion_and_block_reason_pins() {
    let seams = SharedSeams::default();
    let service = Goals::with_clock(Box::new(seams.clone()), fixed_clock(1_000));
    let created = service
        .create(
            "s1",
            &CreateGoalRequest {
                objective: "ship it".to_owned(),
                max_goal_rounds: Some(1),
            },
        )
        .expect("create");
    // A goal round folds into the log and exhausts the budget.
    seams
            .logs
            .lock()
            .expect("lock")
            .get_mut("s1")
            .expect("session log")
            .push(json!({
            "seq": 1, "type": "user/message",
            "data": { "source": { "kind": "goal", "goalId": created.snapshot.id, "revision": 1, "round": 1 } },
        }));
    // The restart shape (the dsh process-local activation): a
    // fresh service over the same log reads disarmed, so the
    // armed-arm skips and the exhausted budget refuses.
    let restarted = Goals::with_clock(Box::new(seams), fixed_clock(1_000));
    let error = restarted
        .resume(
            "s1",
            &GoalRef {
                id: created.snapshot.id.clone(),
                revision: 1,
            },
        )
        .unwrap_err();
    assert_eq!(error.code, "GOAL_INVALID_TRANSITION");
    assert_eq!(
        error.message,
        format!(
            "goal \"{}\" exhausted 1 goal rounds; increase maxGoalRounds before resuming",
            created.snapshot.id
        )
    );
    // The block reason shape refuses.
    assert_eq!(
        resolve_block_reason(Some("Bad"), Some("m"))
            .unwrap_err()
            .message,
        "goal block reason requires a lower-kebab-case code and a non-empty message"
    );
    assert_eq!(
        resolve_block_reason(Some("ok-code"), Some("  "))
            .unwrap_err()
            .message,
        "goal block reason requires a lower-kebab-case code and a non-empty message"
    );
    assert_eq!(
        resolve_objective(Some("   ")).unwrap_err().message,
        "goal objective must be a non-empty string"
    );
}

#[test]
fn wall_clock_rollback_clamps_and_replay_failure_surfaces() {
    let seams = SharedSeams::default();
    // Create at 2_000, then run the edit under a clock rolled back
    // to 1_000: the mutation clamps to the previous updatedAt.
    let service = Goals::with_clock(Box::new(seams.clone()), fixed_clock(2_000));
    let created = service
        .create(
            "s1",
            &CreateGoalRequest {
                objective: "ship it".to_owned(),
                max_goal_rounds: None,
            },
        )
        .expect("create");
    let rolled = Goals::with_clock(Box::new(seams.clone()), fixed_clock(1_000));
    let edited = rolled
        .edit(
            "s1",
            &GoalRef {
                id: created.snapshot.id,
                revision: 1,
            },
            &EditGoalRequest {
                objective: Some("reworded".to_owned()),
                max_goal_rounds: None,
            },
        )
        .expect("edit");
    assert_eq!(edited.created_at, 2_000);
    assert_eq!(edited.updated_at, 2_000, "the clamp keeps the later stamp");
    // A corrupt log surfaces the replay failure verbatim (plain,
    // unroutable).
    seams
        .logs
        .lock()
        .expect("lock")
        .get_mut("s1")
        .expect("session log")
        .push(json!({
            "seq": 9, "type": crate::goal::CHANGE_EVENT,
            "data": { "kind": "goal/change", "version": 99 },
        }));
    let error = service.get("s1").unwrap_err();
    assert_eq!(error.code, "");
    assert!(
        error
            .message
            .starts_with("goal replay failed at session event 9:"),
        "{}",
        error.message
    );
}

#[test]
fn the_activation_edge_publishes_on_actual_changes_only() {
    let seams = SharedSeams::default();
    let service = Goals::with_clock(Box::new(seams.clone()), fixed_clock(1_000));
    let created = service
        .create(
            "s1",
            &CreateGoalRequest {
                objective: "ship it".to_owned(),
                max_goal_rounds: None,
            },
        )
        .expect("create");
    // The create flipped Disarmed -> Armed: one edge with the goal
    // identity and the armed activation.
    let reference = GoalRef {
        id: created.snapshot.id.clone(),
        revision: created.snapshot.revision,
    };
    let emitted = seams.emitted.lock().expect("lock").clone();
    assert_eq!(emitted.len(), 1, "{emitted:?}");
    assert_eq!(emitted[0].0, "s1");
    assert_eq!(
        emitted[0].1,
        json!({
            "sessionId": "s1",
            "goal": {
                "id": created.snapshot.id,
                "revision": 1,
                "activation": "armed",
            },
        })
    );
    // An edit that preserves the activation publishes nothing.
    service
        .edit(
            "s1",
            &reference,
            &EditGoalRequest {
                objective: Some("reworded".to_owned()),
                max_goal_rounds: None,
            },
        )
        .expect("edit");
    assert_eq!(seams.emitted.lock().expect("lock").len(), 1);
    // The pause flips Armed -> Disarmed: one edge with the new
    // revision and the disarmed activation.
    let edited = service
        .get("s1")
        .expect("get")
        .expect("current goal after edit");
    let paused_id = edited.snapshot.id.clone();
    service
        .pause(
            "s1",
            &GoalRef {
                id: edited.snapshot.id,
                revision: edited.snapshot.revision,
            },
        )
        .expect("pause");
    let emitted = seams.emitted.lock().expect("lock").clone();
    assert_eq!(emitted.len(), 2, "{emitted:?}");
    assert_eq!(
        emitted[1].1,
        json!({
            "sessionId": "s1",
            "goal": {
                "id": paused_id,
                "revision": edited.snapshot.revision + 1,
                "activation": "disarmed",
            },
        })
    );
}

#[test]
fn clearing_the_goal_publishes_the_session_only_payload() {
    let seams = SharedSeams::default();
    let service = Goals::with_clock(Box::new(seams.clone()), fixed_clock(1_000));
    let created = service
        .create(
            "s1",
            &CreateGoalRequest {
                objective: "ship it".to_owned(),
                max_goal_rounds: None,
            },
        )
        .expect("create");
    // Clear straight from armed: the commit disarms (armed ->
    // disarmed flips) and the projection loses its current goal, so
    // the payload carries no goal key (dsh `... : {} : {goal}`
    // spread over the absent view). A clear from an already
    // disarmed state publishes nothing — the dsh setActivation
    // gate (`if (runtime.activation === activation) return`).
    service
        .clear(
            "s1",
            &GoalRef {
                id: created.snapshot.id,
                revision: created.snapshot.revision,
            },
        )
        .expect("clear");
    let emitted = seams.emitted.lock().expect("lock").clone();
    assert_eq!(emitted.len(), 2, "{emitted:?}");
    assert_eq!(emitted[1].1, json!({ "sessionId": "s1" }));
    // A recreate after the clear flips Disarmed -> Armed once more
    // (the third edge, carrying the new identity); the final clear
    // from that armed state is a fourth flip — a genuinely silent
    // disarmed->disarmed clear needs the pause-first sequence, which
    // `the_activation_edge_publishes_on_actual_changes_only` covers
    // through its edit (no-op) arm.
    let second = service
        .create(
            "s1",
            &CreateGoalRequest {
                objective: "again".to_owned(),
                max_goal_rounds: None,
            },
        )
        .expect("create");
    assert_eq!(seams.emitted.lock().expect("lock").len(), 3);
    service
        .clear(
            "s1",
            &GoalRef {
                id: second.snapshot.id,
                revision: second.snapshot.revision,
            },
        )
        .expect("second clear");
    assert_eq!(
        seams.emitted.lock().expect("lock").len(),
        4,
        "the recreate flipped armed -> disarmed once more"
    );
}

#[test]
fn the_first_flip_for_a_cleared_then_recreated_goal_publishes_again() {
    let seams = SharedSeams::default();
    let service = Goals::with_clock(Box::new(seams.clone()), fixed_clock(1_000));
    let first = service
        .create(
            "s1",
            &CreateGoalRequest {
                objective: "first".to_owned(),
                max_goal_rounds: None,
            },
        )
        .expect("create");
    service
        .clear(
            "s1",
            &GoalRef {
                id: first.snapshot.id,
                revision: first.snapshot.revision,
            },
        )
        .expect("clear");
    // A fresh create after the clear: Disarmed -> Armed again (the
    // runtime state survived the clear as disarmed), so the edge
    // publishes for the new identity.
    let second = service
        .create(
            "s1",
            &CreateGoalRequest {
                objective: "second".to_owned(),
                max_goal_rounds: None,
            },
        )
        .expect("create");
    let emitted = seams.emitted.lock().expect("lock").clone();
    let last = emitted.last().expect("the recreate edge").1.clone();
    assert_eq!(
        last,
        json!({
            "sessionId": "s1",
            "goal": {
                "id": second.snapshot.id,
                "revision": 1,
                "activation": "armed",
            },
        })
    );
}

#[test]
fn mutations_emit_the_goal_changed_notification_with_origin() {
    let seams = SharedSeams::default();
    let service = Goals::with_clock(Box::new(seams.clone()), fixed_clock(1_000));
    let created = service
        .create(
            "s1",
            &CreateGoalRequest {
                objective: "ship it".to_owned(),
                max_goal_rounds: Some(3),
            },
        )
        .expect("create");
    let changed = seams.changed.lock().expect("lock").clone();
    assert_eq!(changed.len(), 1);
    assert_eq!(changed[0].0, "s1");
    let payload = &changed[0].1;
    assert_eq!(payload["sessionId"], json!("s1"));
    assert_eq!(payload["initiatedBy"], json!("host"));
    assert_eq!(payload["change"]["operation"], json!("create"));
    assert_eq!(
        payload["change"]["ref"],
        json!({ "id": created.snapshot.id, "revision": 1 })
    );
    assert_eq!(payload["change"]["goal"]["phase"], json!("active"));
    assert_eq!(payload["change"]["goal"]["maxGoalRounds"], json!(3));
    assert_eq!(payload["change"]["goal"]["roundsStarted"], json!(0));
    assert_eq!(payload["change"]["goal"]["activation"], json!("armed"));
    let reference = GoalRef {
        id: created.snapshot.id.clone(),
        revision: created.snapshot.revision,
    };
    let paused = service
        .pause_from_model("s1", &reference)
        .expect("model pause");
    let changed = seams.changed.lock().expect("lock").clone();
    let pause_payload = &changed.last().expect("pause edge").1;
    assert_eq!(pause_payload["change"]["operation"], json!("pause"));
    assert_eq!(pause_payload["initiatedBy"], json!("model"));
    assert_eq!(
        pause_payload["change"]["goal"]["revision"],
        json!(paused.snapshot.revision)
    );
    assert_eq!(pause_payload["change"]["goal"]["phase"], json!("paused"));
}

#[test]
fn disarm_clears_the_activation_without_a_durable_change() {
    let seams = SharedSeams::default();
    let service = Goals::with_clock(Box::new(seams.clone()), fixed_clock(1_000));
    let created = service
        .create(
            "s1",
            &CreateGoalRequest {
                objective: "ship it".to_owned(),
                max_goal_rounds: None,
            },
        )
        .expect("create");
    let log_len = seams
        .logs
        .lock()
        .expect("lock")
        .get("s1")
        .map(Vec::len)
        .unwrap_or_default();
    let disarmed = service.disarm("s1").expect("disarm").expect("goal");
    assert_eq!(disarmed.activation, GoalActivation::Disarmed);
    assert_eq!(disarmed.snapshot, created.snapshot);
    assert_eq!(
        seams
            .logs
            .lock()
            .expect("lock")
            .get("s1")
            .map(Vec::len)
            .unwrap_or_default(),
        log_len,
        "disarm appends no durable goal/change"
    );
    let emitted = seams.emitted.lock().expect("lock").clone();
    let last = emitted.last().expect("activation edge").1.clone();
    assert_eq!(last["sessionId"], json!("s1"));
    assert_eq!(last["goal"]["activation"], json!("disarmed"));
    assert_eq!(last["goal"]["revision"], json!(created.snapshot.revision));
}

#[test]
fn a_block_notification_carries_the_blocked_view() {
    let seams = SharedSeams::default();
    let service = Goals::with_clock(Box::new(seams.clone()), fixed_clock(1_000));
    let created = service
        .create(
            "s1",
            &CreateGoalRequest {
                objective: "ship it".to_owned(),
                max_goal_rounds: Some(2),
            },
        )
        .expect("create");
    let reference = GoalRef {
        id: created.snapshot.id.clone(),
        revision: created.snapshot.revision,
    };
    let blocked = service
        .block("s1", &reference, "round-limit", "Goal reached its limit.")
        .expect("block");
    assert_eq!(blocked.snapshot.phase, "blocked");
    assert_eq!(blocked.activation, GoalActivation::Disarmed);
    let changed = seams.changed.lock().expect("lock").clone();
    let payload = &changed.last().expect("block edge").1;
    assert_eq!(payload["change"]["operation"], json!("block"));
    assert_eq!(payload["change"]["goal"]["phase"], json!("blocked"));
    assert_eq!(
        payload["change"]["goal"]["blockedReason"],
        json!({ "code": "round-limit", "message": "Goal reached its limit." })
    );
}

#[test]
fn an_unrelated_interleaved_append_keeps_the_requested_activation() {
    let seams = SharedSeams::default();
    *seams.interleave.lock().expect("lock") = Some("user/message".to_owned());
    let service = Goals::with_clock(Box::new(seams), fixed_clock(1_000));
    let view = service
        .create(
            "s1",
            &CreateGoalRequest {
                objective: "ship it".to_owned(),
                max_goal_rounds: None,
            },
        )
        .expect("create");
    assert_eq!(view.activation, GoalActivation::Armed);
    let read = service.get("s1").expect("get").expect("goal");
    assert_eq!(read.activation, GoalActivation::Armed);
}

#[test]
fn a_competing_interleaved_goal_change_disarms_the_activation() {
    let seams = SharedSeams::default();
    *seams.interleave.lock().expect("lock") = Some(crate::goal::CHANGE_EVENT.to_owned());
    let service = Goals::with_clock(Box::new(seams), fixed_clock(1_000));
    let view = service
        .create(
            "s1",
            &CreateGoalRequest {
                objective: "ship it".to_owned(),
                max_goal_rounds: None,
            },
        )
        .expect("create");
    assert_eq!(view.activation, GoalActivation::Disarmed);
}
