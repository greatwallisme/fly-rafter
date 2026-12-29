// Rust guideline compliant 2026-11-09
//! The plan-mode controller (dsh `PlanModeController`).
//!
//! The controller owns the `get`/`set` selection state machine over the
//! logged `plan` projection, the in-turn pending selection flushed at
//! the next accepted pre-step, and the user-switch narration injection.
//!
//! The open-turn fold is the idle signal: during an open turn a
//! selection stays pending until the next accepted in-turn pre-step;
//! between turns the mode event is appended immediately. Repeated
//! selection of the current or already-pending state is a no-op.

#![forbid(unsafe_code)]

use std::collections::HashMap;
use std::sync::Mutex;

use serde_json::{Value, json};

/// The `plan` projection key the controller reads.
pub const PLAN_KEY: &str = "plan";

/// The `turnBoundary` projection key the open-turn check reads.
pub const TURN_BOUNDARY_KEY: &str = "turnBoundary";

/// The durable plan-mode event type the controller appends.
pub const CHANGE_EVENT: &str = "plan/mode";

/// The user-switch narration texts (dsh verbatim).
pub const ENTER_NARRATION: &str = "The user switched this session to plan mode.";
/// The leave narration text (dsh verbatim).
pub const LEAVE_NARRATION: &str = "The user switched this session back to the default mode.";

/// The `set` outcome (dsh's closed return union).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SetOutcome {
    /// The logged mode changed now.
    Committed,
    /// The selection awaits the next accepted in-turn pre-step.
    Queued,
    /// An opposite pending selection was cleared; the logged state
    /// already matches.
    Cancelled,
    /// The selection already matches the current or pending state.
    Noop,
}

impl SetOutcome {
    /// The wire word.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Committed => "committed",
            Self::Queued => "queued",
            Self::Cancelled => "cancelled",
            Self::Noop => "noop",
        }
    }
}

/// The controller's external reads and writes.
pub trait PlanSeams: std::fmt::Debug + Send + Sync {
    /// Reads one registered projection's state.
    ///
    /// # Errors
    ///
    /// The relay or decode refusal text.
    fn projection_state(&self, session: &str, key: &str) -> Result<Option<Value>, String>;

    /// Appends one durable `plan/mode` record.
    ///
    /// # Errors
    ///
    /// The persistence refusal text.
    fn append_plan_mode(&self, session: &str, active: bool) -> Result<(), String>;

    /// Injects one non-waking user message into the session.
    ///
    /// # Errors
    ///
    /// The agent-service refusal text.
    fn inject(&self, session: &str, message: Value) -> Result<(), String>;

    /// Replaces the registered tools one Agent sees (the exit tool's
    /// conditional declaration, dsh `AgentToolRegistry.set`).
    ///
    /// # Errors
    ///
    /// The tools-service refusal text.
    fn set_agent_tools(&self, agent: &str, names: &[String]) -> Result<(), String>;

    /// Lists the live Agent session ids (the load-time `agents.list()`
    /// pass that offers the exit tool to already-created Agents).
    ///
    /// # Errors
    ///
    /// The agent-service refusal text.
    fn list_agents(&self) -> Result<Vec<String>, String>;
}

/// One pending in-turn selection.
#[derive(Debug, Clone, Copy)]
struct Pending {
    active: bool,
    narrate: bool,
}

/// The per-session controller state over the wire seams.
#[derive(Debug)]
pub struct PlanController {
    seams: Box<dyn PlanSeams>,
    pending: Mutex<HashMap<String, Pending>>,
}

impl PlanController {
    /// Builds an empty controller over the seams.
    #[must_use]
    pub fn new(seams: Box<dyn PlanSeams>) -> Self {
        Self {
            seams,
            pending: Mutex::new(HashMap::new()),
        }
    }

    /// Reads the logged state plus any pending selection (dsh `get`).
    ///
    /// # Errors
    ///
    /// The projection read refusal.
    ///
    /// # Panics
    ///
    /// Panics if the pending lock is poisoned (a holder panicked).
    pub fn get(&self, session: &str) -> Result<Value, String> {
        let active = self.logged_active(session)?;
        let pending = self
            .pending
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .get(session)
            .map(|pending| pending.active);
        Ok(pending.map_or_else(
            || json!({ "active": active }),
            |pending| json!({ "active": active, "pending": pending }),
        ))
    }

    /// Selects whether plan mode should be active (dsh `set`).
    ///
    /// # Errors
    ///
    /// The projection read or append refusal.
    ///
    /// # Panics
    ///
    /// Panics if the pending lock is poisoned (a holder panicked).
    pub fn set(&self, session: &str, active: bool) -> Result<SetOutcome, String> {
        let logged = self.logged_active(session)?;
        let target = self
            .pending
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .get(session)
            .map_or(logged, |pending| pending.active);
        if active == target {
            return Ok(SetOutcome::Noop);
        }
        if self.has_open_turn(session)? {
            self.pending
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .insert(
                    session.to_owned(),
                    Pending {
                        active,
                        narrate: true,
                    },
                );
            self.offer_exit(session);
            return Ok(if logged == active {
                SetOutcome::Cancelled
            } else {
                SetOutcome::Queued
            });
        }
        if active == logged {
            self.pending
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .remove(session);
            self.offer_exit(session);
            return Ok(SetOutcome::Cancelled);
        }
        self.seams.append_plan_mode(session, active)?;
        self.pending
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .remove(session);
        self.offer_exit(session);
        self.seams.inject(session, Self::narration(active))?;
        Ok(SetOutcome::Committed)
    }

    /// Flushes one pending selection at an accepted pre-step boundary
    /// (dsh `onBoundary`); answers the narration message to append to
    /// the step's model-visible batch for a user selection. The exit tool
    /// is offered on every accepted boundary (dsh's pre-step listener).
    ///
    /// # Errors
    ///
    /// The projection read or append refusal.
    ///
    /// # Panics
    ///
    /// Panics if the pending lock is poisoned (a holder panicked).
    pub fn flush_at_boundary(&self, session: &str) -> Result<Option<Value>, String> {
        let pending = self
            .pending
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .get(session)
            .copied();
        let Some(pending) = pending else {
            self.offer_exit(session);
            return Ok(None);
        };
        let logged = self.logged_active(session)?;
        if pending.active != logged {
            self.seams.append_plan_mode(session, pending.active)?;
        }
        self.pending
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .remove(session);
        self.offer_exit(session);
        if !pending.narrate {
            return Ok(None);
        }
        Ok(Some(Self::narration(pending.active)))
    }

    /// Records the silent exit selection after an approved plan review (dsh
    /// `exit_plan_mode` execute): the next accepted in-turn pre-step commits
    /// it without a narration, and the exit tool stays offered for the rest
    /// of the batch.
    ///
    /// # Errors
    ///
    /// Never fails; the signature keeps the seam shape.
    pub fn approve_exit(&self, session: &str) -> Result<(), String> {
        self.pending
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .insert(
                session.to_owned(),
                Pending {
                    active: false,
                    narrate: false,
                },
            );
        self.offer_exit(session);
        Ok(())
    }

    /// The pending selection target for one session, if any (the section
    /// text functions read it).
    ///
    /// # Panics
    ///
    /// Panics if the pending lock is poisoned (a holder panicked).
    #[must_use]
    pub fn pending_active(&self, session: &str) -> Option<bool> {
        self.pending
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .get(session)
            .map(|pending| pending.active)
    }

    /// Offers the exit tool to one Agent (the `agent-preset/selected`
    /// listener face).
    pub fn offer_exit_for(&self, session: &str) {
        self.offer_exit(session);
    }

    /// Offers the exit tool to every live Agent (dsh `agents.list()` at
    /// load: Agents created before the service loaded receive no creation
    /// event).
    pub fn offer_exit_all(&self) {
        let Ok(agents) = self.seams.list_agents() else {
            return;
        };
        for agent in agents {
            self.offer_exit(&agent);
        }
    }

    /// Adds the exit tool for an Agent once its plan mode is selected or has
    /// been entered; withdraws a cancelled first entry (dsh `offerExit`).
    fn offer_exit(&self, session: &str) {
        let state = self
            .seams
            .projection_state(session, PLAN_KEY)
            .ok()
            .flatten();
        let pending = self
            .pending
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .get(session)
            .map(|pending| pending.active);
        let active = pending.unwrap_or_else(|| crate::plan_mode::logged_active(state.as_ref()));
        let offered = active || crate::plan_mode::entered(state.as_ref());
        let names = if offered {
            vec![crate::plan_mode::EXIT_TOOL.to_owned()]
        } else {
            Vec::new()
        };
        if let Err(error) = self.seams.set_agent_tools(session, &names) {
            eprintln!("fr-tools-builtin: plan-mode offerExit failed: {error}");
        }
    }

    /// The logged mode from the `plan` projection. A session whose `plan`
    /// cell was never pushed (a fresh log with zero records) reads as the
    /// unit's `init` state — dsh `stateOf` materializes the init cell before
    /// answering, so an omitted-state reply is the fresh-log arm
    /// (`{active: false, ...}`), never a refusal.
    fn logged_active(&self, session: &str) -> Result<bool, String> {
        Ok(self
            .seams
            .projection_state(session, PLAN_KEY)?
            .and_then(|state| state.get("active").and_then(Value::as_bool))
            .unwrap_or(false))
    }

    /// Whether the `turnBoundary` projection reports an open turn. The same
    /// init-materialization reading: a never-pushed cell means no open turn
    /// (the fresh-log arm of the blank-session judgment).
    fn has_open_turn(&self, session: &str) -> Result<bool, String> {
        let state = self.seams.projection_state(session, TURN_BOUNDARY_KEY)?;
        Ok(!state
            .and_then(|state| state.get("openTurnStartSeq").cloned())
            .is_none_or(|value| value.is_null()))
    }

    /// Builds the user-switch narration (dsh `narration`).
    fn narration(target: bool) -> Value {
        let text = if target {
            ENTER_NARRATION
        } else {
            LEAVE_NARRATION
        };
        // The dsh `createMessage` minting: every injected user message carries
        // a fresh identity. Omitting it produced a message the wire layer used
        // to accept only because a malformed known payload was silently
        // demoted to the opaque fallback.
        json!({
            "role": "user",
            "id": uuid::Uuid::new_v4().to_string(),
            "content": [{ "type": "text", "text": text }],
            "source": { "kind": "plan-mode", "form": "notice", "summary": text },
        })
    }
}

#[cfg(test)]
mod tests {
    use super::{ENTER_NARRATION, LEAVE_NARRATION, PlanController, PlanSeams, SetOutcome};
    use serde_json::{Value, json};
    use std::sync::{Arc, Mutex};

    #[derive(Debug, Default, Clone)]
    struct FakeSeams {
        plan: Arc<Mutex<Option<Value>>>,
        turn: Arc<Mutex<Option<Value>>>,
        appended: Arc<Mutex<Vec<bool>>>,
        injected: Arc<Mutex<Vec<Value>>>,
        agent_tools: Arc<Mutex<std::collections::HashMap<String, Vec<String>>>>,
        agents: Arc<Mutex<Vec<String>>>,
    }

    impl PlanSeams for FakeSeams {
        fn projection_state(&self, _session: &str, key: &str) -> Result<Option<Value>, String> {
            Ok(match key {
                "plan" => self.plan.lock().expect("plan").clone(),
                "turnBoundary" => self.turn.lock().expect("turn").clone(),
                _ => None,
            })
        }

        fn append_plan_mode(&self, _session: &str, active: bool) -> Result<(), String> {
            self.appended.lock().expect("appended").push(active);
            let mut plan = self.plan.lock().expect("plan");
            let entered = plan
                .as_ref()
                .and_then(|state| state.get("entered"))
                .and_then(Value::as_bool)
                .unwrap_or(false);
            *plan = Some(json!({
                "active": active,
                "entered": entered || active,
            }));
            Ok(())
        }

        fn inject(&self, _session: &str, message: Value) -> Result<(), String> {
            self.injected.lock().expect("injected").push(message);
            Ok(())
        }

        fn set_agent_tools(&self, agent: &str, names: &[String]) -> Result<(), String> {
            self.agent_tools
                .lock()
                .expect("agent_tools")
                .insert(agent.to_owned(), names.to_vec());
            Ok(())
        }

        fn list_agents(&self) -> Result<Vec<String>, String> {
            Ok(self.agents.lock().expect("agents").clone())
        }
    }

    fn seams(active: bool, open_turn: bool, entered: bool) -> FakeSeams {
        FakeSeams {
            plan: Arc::new(Mutex::new(Some(json!({
                "active": active,
                "entered": entered,
            })))),
            turn: Arc::new(Mutex::new(Some(json!({
                "openTurnStartSeq": open_turn.then_some(7),
            })))),
            ..FakeSeams::default()
        }
    }

    #[test]
    fn set_commits_immediately_between_turns_and_narrates() {
        let fake = seams(false, false, false);
        let probe = fake.clone();
        let controller = PlanController::new(Box::new(fake));
        assert_eq!(
            controller.set("s", true).expect("set"),
            SetOutcome::Committed
        );
        assert_eq!(controller.get("s").expect("get"), json!({ "active": true }));
        let injected = probe.injected.lock().expect("injected").clone();
        assert_eq!(injected.len(), 1);
        assert_eq!(
            injected[0].pointer("/content/0/text"),
            Some(&json!(ENTER_NARRATION))
        );
        assert_eq!(
            injected[0].pointer("/source/kind"),
            Some(&json!("plan-mode"))
        );
        // Entering offers the exit tool to the Agent.
        assert_eq!(
            probe
                .agent_tools
                .lock()
                .expect("agent_tools")
                .get("s")
                .cloned(),
            Some(vec!["exit_plan_mode".to_owned()])
        );
    }

    #[test]
    fn plan_pending_and_narration() {
        // Committed enter: the enter narration rides the same call.
        let fake = seams(false, false, false);
        let probe = fake.clone();
        let controller = PlanController::new(Box::new(fake));
        assert_eq!(
            controller.set("s", true).expect("commit on"),
            SetOutcome::Committed
        );
        let injected = probe.injected.lock().expect("injected").clone();
        assert_eq!(injected.len(), 1);
        assert_eq!(
            injected[0].pointer("/content/0/text"),
            Some(&json!(ENTER_NARRATION))
        );
        assert_eq!(
            injected[0].pointer("/source/kind"),
            Some(&json!("plan-mode"))
        );
        // The injected message must be a complete wire message: a missing
        // `id` used to slip through because a malformed known payload was
        // demoted to the opaque fallback, which the strict wire decode now
        // refuses.
        let id = injected[0]
            .get("id")
            .and_then(Value::as_str)
            .expect("the injected notice carries a minted identity");
        assert!(!id.is_empty(), "the identity is non-empty");

        // Committed off: the leave narration; the exit tool stays offered
        // because the Session has entered plan mode.
        let fake = seams(true, false, true);
        let probe = fake.clone();
        let controller = PlanController::new(Box::new(fake));
        assert_eq!(
            controller.set("s", false).expect("commit off"),
            SetOutcome::Committed
        );
        let injected = probe.injected.lock().expect("injected").clone();
        assert_eq!(
            injected[0].pointer("/content/0/text"),
            Some(&json!(LEAVE_NARRATION))
        );
        assert_eq!(
            probe
                .agent_tools
                .lock()
                .expect("agent_tools")
                .get("s")
                .cloned(),
            Some(vec!["exit_plan_mode".to_owned()])
        );

        // Queued entry: the boundary flush appends and narrates the enter.
        let fake = seams(false, true, false);
        let controller = PlanController::new(Box::new(fake));
        assert_eq!(
            controller.set("s", true).expect("queue on"),
            SetOutcome::Queued
        );
        assert_eq!(
            controller.get("s").expect("get"),
            json!({"active": false, "pending": true})
        );
        let flushed = controller.flush_at_boundary("s").expect("flush on");
        assert_eq!(
            flushed
                .as_ref()
                .and_then(|message| message.pointer("/content/0/text")),
            Some(&json!(ENTER_NARRATION))
        );
        assert_eq!(controller.get("s").expect("get"), json!({"active": true}));

        // Cancelled: a queued selection reversed back to the logged mode
        // before the boundary; the following repeat is a noop.
        let fake = seams(false, true, false);
        let probe = fake.clone();
        let controller = PlanController::new(Box::new(fake));
        assert_eq!(
            controller.set("s", true).expect("queue"),
            SetOutcome::Queued
        );
        assert_eq!(
            controller.set("s", false).expect("cancel"),
            SetOutcome::Cancelled
        );
        assert_eq!(controller.set("s", false).expect("noop"), SetOutcome::Noop);
        assert!(
            probe.injected.lock().expect("injected").is_empty(),
            "a cancelled selection narrates nothing"
        );
        // A cancelled first entry withdraws the exit tool again.
        assert_eq!(
            probe
                .agent_tools
                .lock()
                .expect("agent_tools")
                .get("s")
                .cloned(),
            Some(Vec::new())
        );
    }

    #[test]
    fn set_queues_during_an_open_turn_and_flushes_at_the_boundary() {
        let fake = seams(true, true, true);
        let controller = PlanController::new(Box::new(fake));
        assert_eq!(controller.set("s", false).expect("set"), SetOutcome::Queued);
        assert_eq!(
            controller.get("s").expect("get"),
            json!({ "active": true, "pending": false })
        );
        // The boundary append flushes the pending target and narrates the
        // leave.
        let flushed = controller.flush_at_boundary("s").expect("flush");
        assert_eq!(
            flushed
                .as_ref()
                .and_then(|message| message.pointer("/content/0/text")),
            Some(&json!(LEAVE_NARRATION))
        );
        assert_eq!(
            controller.get("s").expect("get"),
            json!({ "active": false })
        );
    }

    #[test]
    fn repeated_selection_is_a_noop_and_cancels_on_the_logged_state() {
        let fake = seams(false, true, false);
        let controller = PlanController::new(Box::new(fake));
        assert_eq!(controller.set("s", false).expect("set"), SetOutcome::Noop);
        assert_eq!(controller.set("s", true).expect("set"), SetOutcome::Queued);
        assert_eq!(
            controller.set("s", false).expect("set"),
            SetOutcome::Cancelled
        );
        assert_eq!(controller.set("s", false).expect("set"), SetOutcome::Noop);
    }

    #[test]
    fn approve_exit_queues_a_silent_leave_and_keeps_the_exit_tool() {
        let fake = seams(true, true, true);
        let probe = fake.clone();
        let controller = PlanController::new(Box::new(fake));
        controller.approve_exit("s").expect("approve");
        assert_eq!(
            controller.get("s").expect("get"),
            json!({ "active": true, "pending": false })
        );
        let flushed = controller.flush_at_boundary("s").expect("flush");
        assert!(flushed.is_none(), "the silent exit narrates nothing");
        assert_eq!(
            controller.get("s").expect("get"),
            json!({ "active": false })
        );
        assert_eq!(
            probe
                .agent_tools
                .lock()
                .expect("agent_tools")
                .get("s")
                .cloned(),
            Some(vec!["exit_plan_mode".to_owned()])
        );
    }

    #[test]
    fn offer_exit_all_offers_the_exit_tool_to_live_agents() {
        let fake = seams(false, false, true);
        *fake.agents.lock().expect("agents") = vec!["a1".to_owned(), "a2".to_owned()];
        let probe = fake.clone();
        let controller = PlanController::new(Box::new(fake));
        controller.offer_exit_all();
        let tools = probe.agent_tools.lock().expect("agent_tools");
        assert_eq!(
            tools.get("a1").cloned(),
            Some(vec!["exit_plan_mode".to_owned()])
        );
        assert_eq!(
            tools.get("a2").cloned(),
            Some(vec!["exit_plan_mode".to_owned()])
        );
    }

    #[test]
    fn missing_projections_read_as_the_init_state() {
        // The dsh `stateOf` materializes the init cell before answering, so
        // a never-pushed `plan` key reads `{active: false}` (the fresh-log
        // arm) — `get` answers the inactive state instead of refusing.
        let fake = FakeSeams::default();
        let controller = PlanController::new(Box::new(fake));
        let view = controller.get("s").expect("the init reading");
        assert_eq!(view, serde_json::json!({ "active": false }));
    }
}
