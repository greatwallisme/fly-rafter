// Rust guideline compliant 2026-12-31
//! The goal-round driver state machine (dsh
//! `@deepseek-ai/dsh-goal-round-driver/src/index.ts` 1:1 over the fr
//! service wire).
//!
//! The dsh driver is an async Cordis plugin; fr's services are synchronous
//! wire calls from a plugin-owned worker thread. The observable policy is
//! preserved: one serialized driver pass per ready agent, a reservation
//! recorded before the `<goal_round>` prompt enters the inbox, the
//! pre-step fence before and after the downstream chain, the durability
//! checkpoint after goal mutations and admitted rounds, and the idle
//! settlement that pauses a cancelled round or withdraws a stranded
//! queued reservation.

use std::collections::{HashMap, VecDeque};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex, MutexGuard};

use serde_json::{Value, json};

use crate::prompt::render_goal_round_prompt;

/// The largest attempt set the driver can hold.
///
/// The live goal view (dsh `GoalView`): the durable snapshot fields the
/// driver reads plus the derived round counter and process-local
/// activation.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GoalView {
    /// Stable goal identity.
    pub id: String,
    /// Positive revision; every durable mutation increments it.
    pub revision: i64,
    /// The human-requested completion objective.
    pub objective: String,
    /// Durable lifecycle phase.
    pub phase: String,
    /// The total admitted goal-round cap.
    pub max_goal_rounds: i64,
    /// Highest admitted round number.
    pub rounds_started: i64,
    /// Process-local continuation eligibility.
    pub activation: String,
}

impl GoalView {
    /// Decodes the wire view (`goals#get` reply `goal` object).
    #[must_use]
    pub fn from_wire(value: &Value) -> Option<Self> {
        Some(Self {
            id: value.get("id")?.as_str()?.to_owned(),
            revision: value.get("revision")?.as_i64()?,
            objective: value.get("objective")?.as_str()?.to_owned(),
            phase: value.get("phase")?.as_str()?.to_owned(),
            max_goal_rounds: value.get("maxGoalRounds")?.as_i64()?,
            rounds_started: value.get("roundsStarted")?.as_i64()?,
            activation: value.get("activation")?.as_str()?.to_owned(),
        })
    }

    /// Whether the goal may receive automatic rounds (dsh `drivable`).
    #[must_use]
    pub fn drivable(&self) -> bool {
        self.phase == "active" && self.activation == "armed"
    }
}

/// The lifecycle phase of one reserved round.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AttemptPhase {
    /// Queued in the inbox, not yet claimed by a step.
    Queued,
    /// Claimed by a proposed step (pre-step fence active).
    Claimed,
    /// Admitted as a `user/message` in the session log.
    Admitted,
}

/// One queued, claimed, or admitted goal message retained until
/// whole-agent quiescence (dsh `RoundAttempt`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Attempt {
    /// Goal identity at reservation time.
    pub goal_id: String,
    /// Goal revision at reservation time.
    pub revision: i64,
    /// Reserved positive round number.
    pub round: i64,
    /// The generated message id.
    pub message_id: String,
    /// The reserved prompt content blocks.
    pub content: Value,
    /// The current lifecycle phase.
    pub phase: AttemptPhase,
    /// Whether the queued message was discarded.
    pub cancelled: bool,
    /// Whether a competing input or failed fence invalidated the reservation.
    pub stale: bool,
}

/// The service seam the driver consumes (the production
/// implementation is the wire client in [`crate::outbound`]; tests use a
/// scripted double).
pub trait DriverSeams: std::fmt::Debug + Send + Sync {
    /// The live agent session ids (dsh `agents.list`).
    ///
    /// # Errors
    ///
    /// The wire refusal text.
    fn agent_list(&self) -> Result<Vec<String>, String>;

    /// The agent's current status when live (`idle`/`running`), or `None`
    /// when the session has no live agent.
    fn agent_status(&self, session: &str) -> Option<String>;

    /// Enqueues one follow-up turn (dsh `agent.followup`).
    ///
    /// # Errors
    ///
    /// The wire refusal text.
    fn followup(&self, session: &str, message: &Value) -> Result<(), String>;

    /// Requests cancellation with a cause and keep-inbox policy (dsh
    /// `agent.cancel`).
    ///
    /// # Errors
    ///
    /// The wire refusal text.
    fn cancel(&self, session: &str, cause: &Value, keep_inbox: bool) -> Result<(), String>;

    /// Removes one pending inbox occurrence by id (dsh `inbox.remove`).
    ///
    /// # Errors
    ///
    /// The wire refusal text.
    fn inbox_remove(&self, session: &str, message_id: &str) -> Result<(), String>;

    /// Prepends one message at the head of the next-step inbox (dsh
    /// `agent.inbox.prepend('next-step', …)`), waking an idle loop because
    /// the fr restore runs asynchronously after the rejected turn settled.
    ///
    /// # Errors
    ///
    /// The wire refusal text.
    fn prepend(&self, session: &str, message: &Value) -> Result<(), String>;

    /// Flushes the session persistence writer (dsh `sessions.flush`).
    ///
    /// # Errors
    ///
    /// The wire refusal text.
    fn flush(&self, session: &str) -> Result<(), String>;

    /// Reads the current goal view (dsh `goals.get`).
    ///
    /// # Errors
    ///
    /// The wire or domain refusal text.
    fn goals_get(&self, session: &str) -> Result<Option<GoalView>, String>;

    /// Removes process-local continuation authority (dsh `goals.disarm`).
    ///
    /// # Errors
    ///
    /// The wire or domain refusal text.
    fn goals_disarm(&self, session: &str) -> Result<(), String>;

    /// Pauses an active goal (dsh `goals.pause`).
    ///
    /// # Errors
    ///
    /// The wire or domain refusal text.
    fn goals_pause(&self, session: &str, id: &str, revision: i64) -> Result<(), String>;

    /// Blocks an active goal with a policy-owned reason (dsh
    /// `goals.block`).
    ///
    /// # Errors
    ///
    /// The wire or domain refusal text.
    fn goals_block(
        &self,
        session: &str,
        id: &str,
        revision: i64,
        code: &str,
        message: &str,
    ) -> Result<(), String>;

    /// Whether the agent's descendant subagent tree still progresses
    /// (the fr non-blocking join probe; dsh `waitForTreeWork`).
    ///
    /// # Errors
    ///
    /// The wire refusal text.
    fn subagent_progressing(&self, session: &str) -> Result<bool, String>;

    /// Emits one driver diagnostic.
    fn warn(&self, message: &str);
}

/// The outcome of the pre-step fence before the downstream chain runs.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PreStepOutcome {
    /// The batch carries no goal round; pass through unchanged.
    PassThrough,
    /// Defer to the downstream chain and settle in
    /// [`Driver::pre_step_next`].
    Defer,
    /// Short-circuit with this decision JSON.
    Reply(Value),
}

/// The outcome of the pre-step fence after the downstream chain settles.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PreStepNext {
    /// Settle the chain with this decision JSON.
    Reply(Value),
    /// Propagate the downstream failure.
    Fail,
}

/// One pre-step reservation waiting for the downstream chain value.
#[derive(Debug, Clone)]
struct PendingPreStep {
    session_id: String,
    message_id: String,
    goal_id: String,
    revision: i64,
    round: i64,
    content: Value,
    source: Value,
}

/// Serialized per-agent scheduling state (dsh `DriverState`).
#[derive(Debug, Default)]
#[expect(
    clippy::struct_excessive_bools,
    reason = "the driver state carries independent event flags (the dsh DriverState shape)"
)]
struct AgentState {
    attempt: Option<Attempt>,
    /// The cached goal view (refreshed by `goal/changed`, every worker
    /// `goals.get`, and admitted goal-round advances); the pre-step fence
    /// reads it without cross-plugin calls while the waterfall holds this
    /// plugin's instance lock.
    goal: Option<GoalView>,
    /// The last status observed from `agent/status` (the worker's ready
    /// checks read it instead of paying a cross-plugin query on every
    /// pass; an unknown status falls back to one query).
    status: Option<String>,
    /// Other claimed messages a rejected round must return to next-step
    /// (dsh `restoreOtherClaimed`; executed by the worker).
    pending_restore: Vec<Value>,
    /// A downstream-rejected reservation that must block its armed
    /// revision with `prompt-rejected` (executed by the worker).
    pending_prompt_rejected: Option<(String, i64)>,
    competing_queued: bool,
    needs_checkpoint: bool,
    requested: bool,
    settle_idle: bool,
    disarm_requested: bool,
    pause_cancel_requested: bool,
    queued: bool,
}

/// The process-local driver engine (states plus the coalescing wake queue).
#[derive(Debug, Default)]
struct Engine {
    states: HashMap<String, AgentState>,
    queue: VecDeque<String>,
}

/// The queue of pending pre-step reservations (one per in-flight
/// waterfall continuation).
#[derive(Debug, Default)]
struct PendingQueue(VecDeque<PendingPreStep>);

/// The per-activation goal-round driver.
pub struct Driver {
    seams: Box<dyn DriverSeams>,
    engine: Mutex<Engine>,
    signal: Condvar,
    pending_pre_steps: Mutex<PendingQueue>,
    stopping: AtomicBool,
}

impl std::fmt::Debug for Driver {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Driver").finish_non_exhaustive()
    }
}

impl Driver {
    /// Builds one driver over its service seams.
    #[must_use]
    pub fn new(seams: Box<dyn DriverSeams>) -> Self {
        Self {
            seams,
            engine: Mutex::new(Engine::default()),
            signal: Condvar::new(),
            pending_pre_steps: Mutex::new(PendingQueue::default()),
            stopping: AtomicBool::new(false),
        }
    }

    fn lock(&self) -> MutexGuard<'_, Engine> {
        self.engine
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    /// Runs one state update under the engine lock and releases it before
    /// any service call.
    fn with_state<R>(&self, session: &str, update: impl FnOnce(&mut AgentState) -> R) -> R {
        let mut engine = self.lock();
        let result = update(engine.states.entry(session.to_owned()).or_default());
        drop(engine);
        result
    }

    /// The seams (the shell's mount-time disarm loop reads them).
    #[must_use]
    pub fn seams(&self) -> &dyn DriverSeams {
        self.seams.as_ref()
    }

    /// Whether teardown has closed admission.
    #[must_use]
    pub fn stopping(&self) -> bool {
        self.stopping.load(Ordering::Acquire)
    }

    /// Wakes the worker thread with one coalesced session queue entry.
    fn enqueue(&self, session: &str) {
        let mut engine = self.lock();
        if let Some(state) = engine.states.get_mut(session)
            && !state.queued
        {
            state.queued = true;
            engine.queue.push_back(session.to_owned());
        }
        drop(engine);
        self.signal.notify_one();
    }

    /// Sets `requested` on one session and wakes the worker.
    fn request(&self, session: &str) {
        {
            let mut engine = self.lock();
            engine
                .states
                .entry(session.to_owned())
                .or_default()
                .requested = true;
        }
        self.enqueue(session);
    }

    /// Mount time: loading the driver over existing agents never inherits
    /// hidden automatic authority (dsh `apply`'s initial disarm loop).
    pub fn disarm_existing(&self) {
        let sessions = match self.seams.agent_list() {
            Ok(sessions) => sessions,
            Err(error) => {
                self.seams.warn(&format!(
                    "could not list live agents for the mount disarm: {error}"
                ));
                return;
            }
        };
        for session in sessions {
            self.disarm(&session);
        }
    }

    /// Removes process-local continuation authority for one session,
    /// logging the failure (dsh `disarm`).
    fn disarm(&self, session: &str) {
        if let Err(error) = self.seams.goals_disarm(session) {
            self.seams
                .warn(&format!("could not disarm agent \"{session}\": {error}"));
        }
    }

    /// Handles one `agent/status` flip.
    pub fn on_agent_status(&self, session: &str, status: &str) {
        let idle = status == "idle";
        self.with_state(session, |state| {
            state.status = Some(status.to_owned());
            if idle {
                state.competing_queued = false;
                state.settle_idle = true;
                state.requested = true;
            }
        });
        if idle {
            self.enqueue(session);
        }
    }

    /// Handles one scoped `goal/changed` edge (the payload's fresh goal
    /// view refreshes the local cache the pre-step fence reads).
    pub fn on_goal_changed(
        &self,
        session: &str,
        operation: &str,
        initiated_by: &str,
        goal: Option<&Value>,
    ) {
        let cached = if operation == "clear" {
            None
        } else {
            goal.and_then(GoalView::from_wire)
        };
        self.with_state(session, |state| {
            if operation == "clear" {
                state.goal = None;
            } else if let Some(goal) = cached {
                state.goal = Some(goal);
            }
            state.needs_checkpoint = true;
            // A host-initiated pause stops goal execution: cancel the live
            // turn so the model cannot keep acting; a model-initiated pause
            // inside its own turn finishes normally (dsh checks the
            // initiator in-process; fr carries it on the event).
            if operation == "pause" && initiated_by == "host" {
                state.pause_cancel_requested = true;
            }
            state.requested = true;
        });
        self.enqueue(session);
    }

    /// Handles one `agent/error` boundary (dsh disarms continuation).
    pub fn on_agent_error(&self, session: &str) {
        self.with_state(session, |state| {
            state.disarm_requested = true;
            state.requested = true;
        });
        self.enqueue(session);
    }

    /// Handles one `session/disposed` edge (dsh `agent/disposed` deletes
    /// the driver state).
    pub fn on_session_disposed(&self, session: &str) {
        let mut engine = self.lock();
        engine.states.remove(session);
        engine.queue.retain(|queued| queued != session);
        drop(engine);
    }

    /// Handles one `agent/inbox/inserted` edge.
    pub fn on_inbox_inserted(&self, session: &str, message: &Value, in_next_turn: bool) {
        self.with_state(session, |state| {
            let own_round = state
                .attempt
                .as_ref()
                .is_some_and(|attempt| attempt_matches_message(attempt, message));
            if own_round || !in_next_turn {
                return;
            }
            state.competing_queued = true;
            if let Some(attempt) = state.attempt.as_mut()
                && attempt.phase == AttemptPhase::Queued
            {
                attempt.stale = true;
            }
        });
    }

    /// Handles one `agent/inbox/claimed` edge.
    pub fn on_inbox_claimed(&self, session: &str, message: &Value) {
        self.with_state(session, |state| {
            if let Some(attempt) = state.attempt.as_mut()
                && attempt_matches_message(attempt, message)
            {
                attempt.phase = AttemptPhase::Claimed;
            }
        });
    }

    /// Handles one `agent/inbox/discarded` edge.
    pub fn on_inbox_discarded(&self, session: &str, message: &Value) {
        self.with_state(session, |state| {
            if let Some(attempt) = state.attempt.as_mut()
                && attempt_matches_message(attempt, message)
            {
                attempt.cancelled = true;
            }
        });
    }

    /// Handles one admitted `user/message` event (data is the message).
    pub fn on_user_message_event(&self, session: &str, data: &Value) {
        self.with_state(session, |state| {
            let Some(attempt) = state.attempt.as_mut() else {
                return;
            };
            if data.get("id").and_then(Value::as_str) != Some(attempt.message_id.as_str()) {
                return;
            }
            attempt.phase = AttemptPhase::Admitted;
            // The goal fold advances `roundsStarted` when the exact next
            // admitted round lands; keep the cached view in step without
            // a cross-plugin read.
            if let Some(goal) = state.goal.as_mut()
                && goal.phase == "active"
                && (goal.id.as_str(), goal.revision) == (attempt.goal_id.as_str(), attempt.revision)
                && attempt.round == goal.rounds_started + 1
                && attempt.round <= goal.max_goal_rounds
            {
                goal.rounds_started = attempt.round;
            }
        });
    }

    /// Handles one `turn/end` event (`data.reason`).
    pub fn on_turn_end(&self, session: &str, reason: &Value) {
        let kind = reason.get("kind").and_then(Value::as_str);
        if kind == Some("max-tokens") {
            self.flag_disarm(session);
            return;
        }
        if kind != Some("aborted") {
            return;
        }
        if reason.pointer("/reason/kind").and_then(Value::as_str) == Some("disposed") {
            self.flag_disarm(session);
            return;
        }
        let disarmed = self.with_state(session, |state| {
            let active = state.attempt.as_ref().is_some_and(|attempt| {
                matches!(
                    attempt.phase,
                    AttemptPhase::Claimed | AttemptPhase::Admitted
                )
            });
            if active {
                if let Some(attempt) = state.attempt.as_mut() {
                    attempt.cancelled = true;
                }
                false
            } else {
                state.disarm_requested = true;
                state.requested = true;
                true
            }
        });
        if disarmed {
            self.enqueue(session);
        }
    }

    fn flag_disarm(&self, session: &str) {
        self.with_state(session, |state| {
            state.disarm_requested = true;
            state.requested = true;
        });
        self.enqueue(session);
    }

    /// Pops the next queued session, blocking until work arrives or the
    /// driver stops.
    pub fn next_queued(&self) -> Option<String> {
        let mut engine = self.lock();
        loop {
            if let Some(session) = engine.queue.pop_front() {
                if let Some(state) = engine.states.get_mut(&session) {
                    state.queued = false;
                }
                return Some(session);
            }
            if self.stopping() {
                return None;
            }
            engine = self
                .signal
                .wait(engine)
                .unwrap_or_else(std::sync::PoisonError::into_inner);
        }
    }

    /// Drains every queued session synchronously (the worker loop body;
    /// tests drive it directly).
    pub fn run_ready(&self) {
        while let Some(session) = self.pop_queued() {
            self.drive_session(&session);
        }
    }

    /// Pops one queued session and clears its queued marker.
    fn pop_queued(&self) -> Option<String> {
        let mut engine = self.lock();
        let item = engine.queue.pop_front();
        if let Some(state) = item
            .as_deref()
            .and_then(|session| engine.states.get_mut(session))
        {
            state.queued = false;
        }
        drop(engine);
        item
    }

    /// Runs coalesced drive passes for one session until no pass is
    /// requested or the driver stops.
    pub fn drive_session(&self, session: &str) {
        loop {
            if self.stopping() {
                return;
            }
            if !self.take_requested(session) {
                return;
            }
            self.drive(session);
        }
    }

    /// Takes the session's requested flag; `false` when the session has
    /// no state or nothing was requested.
    fn take_requested(&self, session: &str) -> bool {
        let mut engine = self.lock();
        let Some(state) = engine.states.get_mut(session) else {
            drop(engine);
            return false;
        };
        let requested = state.requested;
        state.requested = false;
        drop(engine);
        requested
    }

    /// One serialized driver pass for one agent (dsh `drive`).
    fn drive(&self, session: &str) {
        self.flush_pending_flags(session);
        if !self.ready(session) {
            return;
        }
        if self.take_checkpoint(session) {
            if let Err(error) = self.seams.flush(session) {
                self.seams.warn(&format!(
                    "durability checkpoint failed for agent \"{session}\": {error}"
                ));
                self.disarm(session);
                return;
            }
            if !self.ready_after_checkpoint(session) {
                return;
            }
        }
        if self.take_admitted_attempt(session) {
            return;
        }
        let goal = match self.seams.goals_get(session) {
            Ok(Some(goal)) => {
                self.set_cached_goal(session, Some(goal.clone()));
                goal
            }
            Ok(None) => {
                self.set_cached_goal(session, None);
                return;
            }
            Err(error) => {
                self.seams.warn(&format!(
                    "goal read failed for agent \"{session}\": {error}"
                ));
                self.disarm(session);
                return;
            }
        };
        if !goal.drivable() {
            return;
        }
        if !self.wait_for_tree(session) {
            return;
        }
        if goal.rounds_started >= goal.max_goal_rounds {
            self.block_goal(
                session,
                &goal,
                "round-limit",
                &format!(
                    "Goal reached its configured limit of {} rounds.",
                    goal.max_goal_rounds
                ),
            );
            return;
        }
        let round = goal.rounds_started + 1;
        let content = render_goal_round_prompt(&goal.objective, round, goal.max_goal_rounds);
        let message_id = uuid::Uuid::new_v4().to_string();
        let source = json!({
            "kind": "goal",
            "goalId": goal.id,
            "revision": goal.revision,
            "round": round,
        });
        let message = json!({
            "role": "user",
            "id": message_id,
            "content": content,
            "source": source,
        });
        self.with_state(session, |state| {
            state.attempt = Some(Attempt {
                goal_id: goal.id.clone(),
                revision: goal.revision,
                round,
                message_id,
                content,
                phase: AttemptPhase::Queued,
                cancelled: false,
                stale: false,
            });
        });
        if let Err(error) = self.seams.followup(session, &message) {
            self.with_state(session, |state| state.attempt = None);
            self.seams.warn(&format!(
                "could not queue round {round} for agent \"{session}\": {error}"
            ));
            if let Ok(Some(latest)) = self.seams.goals_get(session)
                && latest.id == goal.id
                && latest.revision == goal.revision
                && latest.drivable()
            {
                self.block_goal(
                    session,
                    &latest,
                    "queue-failed",
                    &format!("Could not queue goal round {round}: {error}"),
                );
            }
        }
    }

    /// Stores one fresh goal view in the local cache.
    fn set_cached_goal(&self, session: &str, goal: Option<GoalView>) {
        self.with_state(session, |state| state.goal = goal);
    }

    /// Processes the deferred flags recorded by listeners before any
    /// scheduling work.
    fn flush_pending_flags(&self, session: &str) {
        let restore = self.with_state(session, |state| std::mem::take(&mut state.pending_restore));
        // dsh prepends each retained message in reverse so the original
        // claimed order survives at the head of next-step. On the first
        // refusal, retain that message and every earlier one for the next
        // drive pass instead of dropping already-claimed input.
        for (index, message) in restore.iter().enumerate().rev() {
            if let Err(error) = self.seams.prepend(session, message) {
                let message_id = message_id_of(message).unwrap_or("<unknown>");
                self.seams.warn(&format!(
                    "could not restore claimed message \"{message_id}\" for agent \"{session}\": {error}; retaining the remaining messages for the next drive"
                ));
                let retained = restore[..=index].to_vec();
                self.with_state(session, |state| {
                    let mut merged = retained;
                    merged.append(&mut state.pending_restore);
                    state.pending_restore = merged;
                });
                break;
            }
        }
        let rejected = self.with_state(session, |state| state.pending_prompt_rejected.take());
        if let Some((goal_id, revision)) = rejected
            && let Err(error) = self.seams.goals_block(
                session,
                &goal_id,
                revision,
                "prompt-rejected",
                "Goal round was rejected before entering its step.",
            )
        {
            self.seams.warn(&format!(
                "could not block the rejected goal round for agent \"{session}\": {error}"
            ));
            self.disarm(session);
        }
        let Some((disarm, pause_cancel, settle)) = self.with_state(session, |state| {
            Some((
                std::mem::take(&mut state.disarm_requested),
                std::mem::take(&mut state.pause_cancel_requested),
                std::mem::take(&mut state.settle_idle),
            ))
        }) else {
            return;
        };
        if disarm {
            self.disarm(session);
        }
        if pause_cancel && self.session_status(session).as_deref() == Some("running") {
            let cause = json!({ "kind": "user" });
            if let Err(error) = self.seams.cancel(session, &cause, true) {
                self.seams.warn(&format!(
                    "could not cancel agent \"{session}\" for the host pause: {error}"
                ));
                self.disarm(session);
            }
        }
        if settle {
            self.settle_idle(session);
        }
    }

    /// The idle settlement (dsh `agent/status` idle arm): a reservation
    /// still queued when the agent reaches idle cannot run, so withdraw it
    /// and pause the round's goal; a claimed or admitted attempt whose
    /// turn was cancelled pauses the same armed revision.
    fn settle_idle(&self, session: &str) {
        let Some(attempt) = self.with_state(session, |state| {
            state.settle_idle = false;
            state.competing_queued = false;
            state.attempt.clone()
        }) else {
            return;
        };
        if !attempt.cancelled
            && !matches!(attempt.phase, AttemptPhase::Queued | AttemptPhase::Claimed)
        {
            return;
        }
        let goal = match self.seams.goals_get(session) {
            Ok(goal) => {
                self.set_cached_goal(session, goal.clone());
                goal
            }
            Err(error) => {
                self.seams.warn(&format!(
                    "goal read failed while settling idle agent \"{session}\": {error}"
                ));
                return;
            }
        };
        let pause = goal.as_ref().is_some_and(|current| {
            (matches!(attempt.phase, AttemptPhase::Queued | AttemptPhase::Claimed)
                || attempt.cancelled)
                && current.drivable()
                && (attempt.goal_id.as_str(), attempt.revision)
                    == (current.id.as_str(), current.revision)
        });
        let withdraw = attempt.phase == AttemptPhase::Queued;
        if !pause && !withdraw {
            return;
        }
        self.with_state(session, |state| {
            if state
                .attempt
                .as_ref()
                .is_some_and(|candidate| same_round(candidate, &attempt))
            {
                state.attempt = None;
            }
        });
        if withdraw && let Err(error) = self.seams.inbox_remove(session, &attempt.message_id) {
            self.seams.warn(&format!(
                "could not withdraw the queued goal round for agent \"{session}\": {error}"
            ));
        }
        if pause
            && let Some(goal) = goal
            && let Err(error) = self.seams.goals_pause(session, &goal.id, goal.revision)
        {
            self.seams.warn(&format!(
                "could not settle the cancelled goal round for agent \"{session}\": {error}"
            ));
            self.disarm(session);
        }
    }

    /// The agent's status from the event cache, falling back to one query
    /// when no status event has been observed yet.
    fn session_status(&self, session: &str) -> Option<String> {
        let engine = self.lock();
        let cached = engine
            .states
            .get(session)
            .and_then(|state| state.status.clone());
        drop(engine);
        cached.or_else(|| self.seams.agent_status(session))
    }

    fn ready(&self, session: &str) -> bool {
        if self.stopping() {
            return false;
        }
        let competing = {
            let engine = self.lock();
            let competing = engine
                .states
                .get(session)
                .map(|state| state.competing_queued);
            drop(engine);
            match competing {
                Some(competing) => competing,
                None => return false,
            }
        };
        if competing {
            return false;
        }
        self.session_status(session).as_deref() == Some("idle")
    }

    fn ready_after_checkpoint(&self, session: &str) -> bool {
        let needs_checkpoint = {
            let engine = self.lock();
            let flag = engine
                .states
                .get(session)
                .is_some_and(|state| state.needs_checkpoint);
            drop(engine);
            flag
        };
        !needs_checkpoint && self.ready(session)
    }

    fn take_checkpoint(&self, session: &str) -> bool {
        let mut engine = self.lock();
        let taken = match engine.states.get_mut(session) {
            Some(state) => std::mem::take(&mut state.needs_checkpoint),
            None => false,
        };
        drop(engine);
        taken
    }

    fn take_admitted_attempt(&self, session: &str) -> bool {
        let mut engine = self.lock();
        let Some(state) = engine.states.get_mut(session) else {
            drop(engine);
            return false;
        };
        if state.attempt.is_none() {
            drop(engine);
            return false;
        }
        state.attempt = None;
        state.needs_checkpoint = true;
        state.requested = true;
        // The worker loop re-checks `requested` after this pass; wake the
        // queue entry so a synchronous drain (`run_ready`) also sees it.
        drop(engine);
        self.enqueue(session);
        true
    }

    /// Waits for the agent's descendant subagent tree to settle before
    /// reserving a round (dsh `waitForTreeWork`; fr's subagents probe is
    /// non-blocking, so the worker polls it through its own condvar).
    fn wait_for_tree(&self, session: &str) -> bool {
        loop {
            if self.stopping() {
                return false;
            }
            let busy = {
                let engine = self.lock();
                let busy = engine
                    .states
                    .get(session)
                    .map(|state| state.competing_queued || state.needs_checkpoint);
                drop(engine);
                match busy {
                    Some(busy) => busy,
                    None => return false,
                }
            };
            if busy {
                return false;
            }
            match self.seams.subagent_progressing(session) {
                Ok(true) => {
                    let engine = self.lock();
                    let _ = self
                        .signal
                        .wait_timeout(engine, std::time::Duration::from_millis(100))
                        .unwrap_or_else(std::sync::PoisonError::into_inner);
                }
                Ok(false) | Err(_) => return self.ready_after_checkpoint(session),
            }
        }
    }

    fn block_goal(&self, session: &str, goal: &GoalView, code: &str, message: &str) {
        if let Err(error) = self
            .seams
            .goals_block(session, &goal.id, goal.revision, code, message)
        {
            self.seams.warn(&format!(
                "could not block goal \"{}\" for agent \"{session}\": {error}",
                goal.id
            ));
            self.disarm(session);
        }
    }

    /// The pre-step fence before the downstream chain runs (dsh
    /// `agent/pre-step` listener's pre-`next` validation).
    #[must_use]
    pub fn pre_step(&self, payload: &Value, next_available: bool) -> PreStepOutcome {
        let Some(session) = payload.get("sessionId").and_then(Value::as_str) else {
            return if next_available {
                PreStepOutcome::Defer
            } else {
                PreStepOutcome::PassThrough
            };
        };
        let Some(messages) = payload.get("messages").and_then(Value::as_array) else {
            return if next_available {
                PreStepOutcome::Defer
            } else {
                PreStepOutcome::PassThrough
            };
        };
        let Some(submitted) = messages
            .iter()
            .find(|message| goal_round(message).is_some())
        else {
            // A foreign batch passes through; when this listener is the
            // last one, answer the enter decision built from the payload
            // batch (the same shape the sibling last-listener plugins
            // emit) instead of a bare identity payload.
            return if next_available {
                PreStepOutcome::Defer
            } else {
                PreStepOutcome::Reply(json!({
                    "kind": "enter",
                    "messages": messages.clone(),
                }))
            };
        };
        let Some((goal_id, revision, round)) = goal_round(submitted) else {
            return PreStepOutcome::PassThrough;
        };
        let content = submitted.get("content").cloned().unwrap_or(Value::Null);
        let source = submitted.get("source").cloned().unwrap_or(Value::Null);
        let message_id = message_id_of(submitted).unwrap_or_default().to_owned();
        let valid = self.valid_reservation(session, &content, &source);
        if !valid {
            self.invalidate_reservation(session, &content, &source, &message_id, messages);
            return PreStepOutcome::Reply(json!({ "kind": "reject" }));
        }
        if next_available {
            let mut pending = self
                .pending_pre_steps
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            pending.0.push_back(PendingPreStep {
                session_id: session.to_owned(),
                message_id,
                goal_id,
                revision,
                round,
                content,
                source,
            });
            drop(pending);
            return PreStepOutcome::Defer;
        }
        self.mark_attempt_admitted(session, &goal_id, revision, round);
        PreStepOutcome::Reply(json!({
            "kind": "enter",
            "messages": messages.clone(),
            "startsRequestSeries": true,
        }))
    }

    /// Settles the reservation after the downstream chain value arrived
    /// (dsh's post-`next` validation, reject handling, and
    /// `startsRequestSeries` override). A continuation with no goal
    /// reservation of ours relays the chain value unchanged.
    #[must_use]
    pub fn pre_step_next(&self, chain_ok: bool, chain: Option<&Value>) -> PreStepNext {
        if !chain_ok {
            if let Some(pending) = self.take_claimed_pending() {
                self.clear_attempt(&pending.session_id, &pending.goal_id, pending.revision);
                self.request(&pending.session_id);
            }
            return PreStepNext::Fail;
        }
        let Some(chain) = chain else {
            if let Some(pending) = self.take_claimed_pending() {
                self.clear_attempt(&pending.session_id, &pending.goal_id, pending.revision);
                self.request(&pending.session_id);
            }
            return PreStepNext::Fail;
        };
        let kind = chain.get("kind").and_then(Value::as_str);
        let messages = if kind == Some("enter") {
            chain.get("messages").and_then(Value::as_array).cloned()
        } else if chain.get("messages").is_some() {
            // The identity continuation carries the original event payload.
            chain.get("messages").and_then(Value::as_array).cloned()
        } else {
            None
        };
        let pending = messages.as_ref().map_or_else(
            || {
                if kind == Some("reject") {
                    self.take_claimed_pending()
                } else {
                    None
                }
            },
            |messages| self.take_goal_pending(messages),
        );
        let Some(pending) = pending else {
            // A pass-through continuation (the batch carries no goal
            // round of ours): relay the settled chain value verbatim.
            return PreStepNext::Reply(chain.clone());
        };
        if kind == Some("reject") {
            self.post_reject(&pending);
            return PreStepNext::Reply(chain.clone());
        }
        let Some(messages) = messages else {
            self.clear_attempt(&pending.session_id, &pending.goal_id, pending.revision);
            self.request(&pending.session_id);
            return PreStepNext::Fail;
        };
        let valid = self.valid_reservation(&pending.session_id, &pending.content, &pending.source);
        if !valid {
            self.clear_attempt(&pending.session_id, &pending.goal_id, pending.revision);
            self.queue_restore(&pending.session_id, &messages, &pending.message_id);
            self.request(&pending.session_id);
            return PreStepNext::Reply(json!({ "kind": "reject" }));
        }
        self.mark_attempt_admitted(
            &pending.session_id,
            &pending.goal_id,
            pending.revision,
            pending.round,
        );
        PreStepNext::Reply(json!({
            "kind": "enter",
            "messages": messages,
            "startsRequestSeries": true,
        }))
    }

    /// Removes the pending pre-step reservation whose goal tuple matches a
    /// goal-round message in the chain value.
    fn take_goal_pending(&self, messages: &[Value]) -> Option<PendingPreStep> {
        let (goal_id, revision, round) = messages.iter().find_map(goal_round)?;
        let mut pending = self
            .pending_pre_steps
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let position = pending.0.iter().position(|entry| {
            entry.goal_id == goal_id && entry.revision == revision && entry.round == round
        });
        let found = position.and_then(|index| pending.0.remove(index));
        drop(pending);
        found
    }

    /// Removes the oldest pending reservation whose attempt is still
    /// claimed (the downstream reject/failure correlation).
    fn take_claimed_pending(&self) -> Option<PendingPreStep> {
        let mut pending = self
            .pending_pre_steps
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let engine = self.lock();
        let position = pending.0.iter().position(|entry| {
            engine.states.get(&entry.session_id).is_some_and(|state| {
                state.attempt.as_ref().is_some_and(|attempt| {
                    attempt.phase == AttemptPhase::Claimed
                        && attempt.goal_id == entry.goal_id
                        && attempt.revision == entry.revision
                        && attempt.round == entry.round
                })
            })
        });
        drop(engine);
        let found = position.and_then(|index| pending.0.remove(index));
        drop(pending);
        found
    }

    /// Marks the reserved attempt admitted once the pre-step fence lets
    /// its batch enter (the fr durable `user/message` event trails the
    /// turn through the pump, so the fence result is the admission point;
    /// the session event later advances the cached rounds counter).
    fn mark_attempt_admitted(&self, session: &str, goal_id: &str, revision: i64, round: i64) {
        self.with_state(session, |state| {
            if let Some(attempt) = state.attempt.as_mut()
                && attempt.goal_id == goal_id
                && attempt.revision == revision
                && attempt.round == round
            {
                attempt.phase = AttemptPhase::Admitted;
            }
        });
    }

    /// Before-`next` reservation validation (dsh `validReservation`; the
    /// goal view comes from the local cache so the fence never performs a
    /// cross-plugin call while the waterfall holds this plugin's lock).
    fn valid_reservation(&self, session: &str, content: &Value, source: &Value) -> bool {
        let Some((goal_id, revision, round)) = source_tuple(source) else {
            return false;
        };
        let engine = self.lock();
        let Some(state) = engine.states.get(session) else {
            return false;
        };
        let claimed = state.attempt.as_ref().is_some_and(|attempt| {
            !self.stopping()
                && attempt.phase == AttemptPhase::Claimed
                && !attempt.stale
                && same_queued(attempt, content, source)
        });
        let goal_ok = state.goal.as_ref().is_some_and(|goal| {
            goal.id == goal_id
                && goal.revision == revision
                && goal.drivable()
                && round == goal.rounds_started + 1
        });
        drop(engine);
        claimed && goal_ok
    }

    fn invalidate_reservation(
        &self,
        session: &str,
        content: &Value,
        source: &Value,
        message_id: &str,
        messages: &[Value],
    ) {
        if let Some((goal_id, revision, _)) = source_tuple(source) {
            let mut engine = self.lock();
            if let Some(state) = engine.states.get_mut(session)
                && let Some(attempt) = state.attempt.as_mut()
                && attempt.goal_id == goal_id
                && attempt.revision == revision
                && same_queued(attempt, content, source)
            {
                attempt.stale = true;
                state.attempt = None;
            }
            drop(engine);
        }
        self.queue_restore(session, messages, message_id);
        self.request(session);
    }

    /// Queues the `prompt-rejected` block for a downstream-rejected
    /// reservation (executed by the worker; the cached goal must still name
    /// the same armed revision).
    fn post_reject(&self, pending: &PendingPreStep) {
        self.clear_attempt(&pending.session_id, &pending.goal_id, pending.revision);
        self.with_state(&pending.session_id, |state| {
            let matches = state.goal.as_ref().is_some_and(|goal| {
                (goal.id.as_str(), goal.revision) == (pending.goal_id.as_str(), pending.revision)
                    && goal.drivable()
            });
            if matches {
                state.pending_prompt_rejected = Some((pending.goal_id.clone(), pending.revision));
            }
        });
        self.request(&pending.session_id);
    }

    fn clear_attempt(&self, session: &str, goal_id: &str, revision: i64) {
        let mut engine = self.lock();
        if let Some(state) = engine.states.get_mut(session)
            && state
                .attempt
                .as_ref()
                .is_some_and(|attempt| attempt.goal_id == goal_id && attempt.revision == revision)
        {
            state.attempt = None;
        }
        drop(engine);
    }

    /// Queues the other messages a rejected step batch claimed for the
    /// next-step restore (dsh `restoreOtherClaimed`): the submitted round
    /// message and round-zero goal messages stay dropped; the worker
    /// prepends the rest back at the head of next-step in their original
    /// order.
    fn queue_restore(&self, session: &str, messages: &[Value], submitted_id: &str) {
        self.with_state(session, |state| {
            let retained: Vec<Value> = messages
                .iter()
                .filter(|message| {
                    if message_id_of(message) == Some(submitted_id) {
                        return false;
                    }
                    let is_round_zero = message.pointer("/source/kind").and_then(Value::as_str)
                        == Some("goal")
                        && message.pointer("/source/round").and_then(Value::as_i64) == Some(0);
                    !is_round_zero
                })
                .cloned()
                .collect();
            state.pending_restore.extend(retained);
        });
    }

    /// Teardown (dsh's composite effect close): close admission, disarm
    /// every live agent, mark attempts stale, cancel running rounds with
    /// the parent cause, and wake the worker to join.
    pub fn begin_shutdown(&self) {
        self.stopping.store(true, Ordering::Release);
        let sessions = self.seams.agent_list().unwrap_or_default();
        for session in &sessions {
            self.disarm(session);
        }
        let active: Vec<String> = {
            let mut engine = self.lock();
            let mut active = Vec::new();
            for (session, state) in &mut engine.states {
                if let Some(attempt) = state.attempt.as_mut() {
                    attempt.stale = true;
                    active.push(session.clone());
                }
            }
            drop(engine);
            active
        };
        let cause = json!({ "kind": "parent" });
        for session in active {
            if self.seams.agent_status(&session).as_deref() == Some("running")
                && let Err(error) = self.seams.cancel(&session, &cause, false)
            {
                self.seams.warn(&format!(
                    "could not cancel in-flight goal round for agent \"{session}\": {error}"
                ));
            }
        }
        let engine = self.lock();
        drop(engine);
        self.signal.notify_all();
    }
}

/// Whether one message is an automatic, positive-numbered goal round
/// (dsh `isGoalRoundSource`).
fn goal_round(message: &Value) -> Option<(String, i64, i64)> {
    let source = message.get("source")?;
    if source.get("kind").and_then(Value::as_str) != Some("goal") {
        return None;
    }
    let round = source.get("round").and_then(Value::as_i64)?;
    if round <= 0 {
        return None;
    }
    source_tuple(source)
}

/// Extracts `(goalId, revision, round)` from a goal source object.
fn source_tuple(source: &Value) -> Option<(String, i64, i64)> {
    if source.get("kind").and_then(Value::as_str) != Some("goal") {
        return None;
    }
    Some((
        source.get("goalId")?.as_str()?.to_owned(),
        source.get("revision")?.as_i64()?,
        source.get("round")?.as_i64()?,
    ))
}

fn message_id_of(message: &Value) -> Option<&str> {
    message.get("id").and_then(Value::as_str)
}

fn same_round(left: &Attempt, right: &Attempt) -> bool {
    left.goal_id == right.goal_id && left.revision == right.revision && left.round == right.round
}

/// The complete queued-record comparison (dsh `sameQueued`).
fn same_queued(attempt: &Attempt, content: &Value, source: &Value) -> bool {
    let Some((goal_id, revision, round)) = source_tuple(source) else {
        return false;
    };
    attempt.goal_id == goal_id
        && attempt.revision == revision
        && attempt.round == round
        && &attempt.content == content
}

/// Whether one inbox message record is the reserved round.
fn attempt_matches_message(attempt: &Attempt, message: &Value) -> bool {
    if message_id_of(message) != Some(attempt.message_id.as_str()) {
        return false;
    }
    let content = message.get("content").cloned().unwrap_or(Value::Null);
    let source = message.get("source").cloned().unwrap_or(Value::Null);
    same_queued(attempt, &content, &source)
}

/// Spawns the driver worker thread.
///
/// # Errors
///
/// Returns the thread-spawn refusal text.
pub fn spawn_worker(driver: Arc<Driver>) -> Result<std::thread::JoinHandle<()>, String> {
    std::thread::Builder::new()
        .name("fr-goal-round-driver".to_owned())
        .spawn(move || {
            while let Some(session) = driver.next_queued() {
                driver.drive_session(&session);
            }
        })
        .map_err(|error| format!("could not spawn the goal-round driver worker: {error}"))
}
