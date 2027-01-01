// Rust guideline compliant 2026-10-30
//! The same-session goal service over the owning session log (dsh
//! `@deepseek-ai/dash-goal` `index.ts` service half).
//!
//! M1 structural facts: the agents registry has no counterpart (the
//! dsh `assertLive` live-identity arm is unreachable — the composition
//! binds the caller to the live driver's session; the 16a jobs-local
//! ruling), so the mutations fence on the session id string alone. The
//! scoped `goal/changed` and process-local `goal/activation-changed`
//! notifications ride the emit seam (`emit_changed` /
//! `emit_activation_changed`, wired by the shell and consumed by the
//! goal-round driver). The activation machine keeps
//! the dsh semantics minus the eager listeners: runtime states start
//! disarmed per process (the `WeakMap`-fresh shape), and the commit
//! applies its pending edge by comparing the captured pre-append
//! offset with the landed seq — the interleaving mismatch arm is the
//! defensive dead arm under the M1 single-writer fact and stays
//! implemented for parity.

use std::collections::HashMap;
use std::sync::Mutex;

use serde_json::{Value, json};

use crate::goal::{
    GOAL_CHANGE_VERSION, GoalBlockReason, GoalChange, GoalClearChange, GoalProjection,
    GoalProjectionState, GoalRef, GoalSnapshot, GoalSnapshotChange, MAX_SAFE_INTEGER,
};

/// The deployment default round cap (dsh `Config.defaultMaxGoalRounds`
/// default).
///
/// The headless bundle adds no goal config row, so the baked default is
/// the only arm — the dylib receives no config, the fr-shell judgment.
pub const BAKED_DEFAULT_MAX_GOAL_ROUNDS: i64 = 256;

/// Whether this live process may automatically continue an active goal
/// (dsh `GoalActivation`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GoalActivation {
    /// The driver may continue the goal automatically.
    Armed,
    /// Continuation waits for a human-authorized resume.
    Disarmed,
}

impl GoalActivation {
    /// The wire word (the protocol exemption).
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Armed => "armed",
            Self::Disarmed => "disarmed",
        }
    }
}

/// The process-local runtime state crossing the synchronous append
/// boundary (dsh `GoalRuntimeState`).
#[derive(Debug, Clone, Copy)]
struct RuntimeState {
    activation: GoalActivation,
    pending: Option<(i64, GoalActivation)>,
}

impl Default for RuntimeState {
    fn default() -> Self {
        Self {
            activation: GoalActivation::Disarmed,
            pending: None,
        }
    }
}

/// The full live goal view the service hands out (dsh `GoalView`; the
/// detached current shape the tools serialize).
#[derive(Debug, Clone)]
pub struct GoalView {
    /// The durable snapshot.
    pub snapshot: GoalSnapshot,
    /// Highest admitted round number.
    pub rounds_started: i64,
    /// Epoch milliseconds of the create mutation.
    pub created_at: i64,
    /// Epoch milliseconds of the latest mutation.
    pub updated_at: i64,
    /// Process-local continuation eligibility.
    pub activation: GoalActivation,
}

/// The wire seams: the cold log read, the durable append (returning
/// the landed seq), and the third-party projection relay read.
pub trait GoalSeams: std::fmt::Debug + Send + Sync {
    /// Cold-reads the session's stored log (`None` when absent).
    ///
    /// # Errors
    ///
    /// The persistence refusal text.
    fn read_log(&self, session: &str) -> Result<Option<ColdGoalLog>, String>;

    /// Appends one durable `goal/change` record; returns the landed
    /// seq.
    ///
    /// # Errors
    ///
    /// The persistence refusal text.
    fn append_change(&self, session: &str, change: &Value) -> Result<i64, String>;

    /// Reads one registered projection through the relay (`None` when
    /// the key is unregistered — the omitted-state reply).
    ///
    /// # Errors
    ///
    /// The relay or decode refusal text.
    fn projection_state(&self, session: &str, key: &str) -> Result<Option<Value>, String>;

    /// Publishes one process-local activation edge (the dsh
    /// `ctx.emit('goal/activation-changed', payload)` face; the shell
    /// layer holds the copied emit vtable — the service layer has no
    /// emit seam, so the notification failure text surfaces here and
    /// is dropped by the caller: the payload is advisory and the next
    /// read compensates).
    ///
    /// The default arm drops the edge (the tool-body and test hosts
    /// without a bus).
    fn emit_activation_changed(&self, _session: &str, _payload: &Value) {}

    /// Publishes the scoped `goal/changed` edge after one durable
    /// mutation committed (the dsh `agentEvents(...).emit('goal/changed')`
    /// face; fr's wire names the session and carries the origin). The
    /// default arm drops the edge (test hosts without a bus).
    fn emit_changed(&self, _session: &str, _payload: &Value) {}
}

/// Who initiated one goal mutation (fr extension: dsh's driver reads
/// `agents.currentInitiator()` in-process; fr carries the origin on the
/// `goal/changed` event so a host pause can be told from a model-tool
/// pause inside the running turn).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum GoalOrigin {
    /// A host caller (service wire, command, web, or the round driver).
    Host,
    /// The model's `update_goal` tool inside its own turn.
    Model,
}

impl GoalOrigin {
    /// The wire word (the protocol exemption).
    const fn as_str(self) -> &'static str {
        match self {
            Self::Host => "host",
            Self::Model => "model",
        }
    }
}

/// The cold-read log the fold consumes (the session-read face shape).
#[derive(Debug, Clone)]
pub struct ColdGoalLog {
    /// The exact inherited prefix length.
    pub inherited_event_count: u64,
    /// The preserved events in log order.
    pub events: Vec<Value>,
    /// Whether the session header carries the subagent origin (dsh
    /// `session.header.origin === 'subagent'`; the direct-human gate).
    pub is_subagent: bool,
}

/// A validated create request with every default materialized.
#[derive(Debug, Clone)]
pub struct CreateGoalRequest {
    /// The objective, pre-normalization.
    pub objective: String,
    /// The caller round cap, when present.
    pub max_goal_rounds: Option<i64>,
}

/// A validated edit request.
#[derive(Debug, Clone)]
pub struct EditGoalRequest {
    /// The replacement objective, when present.
    pub objective: Option<String>,
    /// The replacement cap, when present.
    pub max_goal_rounds: Option<i64>,
}

/// The goal domain boundary error (dsh `GoalError` extends
/// `HarnessError`, so the code stays routable and the class name rides
/// as `GoalError`; the fs-domain judgment shape).
#[derive(Debug, Clone)]
pub struct GoalError {
    /// The stable machine-routable classification.
    pub code: String,
    /// The human-readable rejection reason.
    pub message: String,
}

impl GoalError {
    /// One coded boundary failure.
    #[must_use]
    pub fn new(code: &str, message: impl Into<String>) -> Self {
        Self {
            code: code.to_owned(),
            message: message.into(),
        }
    }

    /// A plain relayed failure (a dsh plain `Error`: the projection
    /// replay failure surfaces verbatim, unroutable).
    #[must_use]
    pub fn plain(message: impl Into<String>) -> Self {
        Self {
            code: String::new(),
            message: message.into(),
        }
    }
}

/// Validates a caller-visible positive safe-integer round cap (dsh
/// `resolveMaxGoalRounds`).
fn resolve_max_goal_rounds(value: i64) -> Result<i64, GoalError> {
    if (1..=MAX_SAFE_INTEGER).contains(&value) {
        Ok(value)
    } else {
        Err(GoalError::new(
            "GOAL_INVALID_MAX_ROUNDS",
            "maxGoalRounds must be a positive safe integer",
        ))
    }
}

/// Validates and normalizes an objective at the domain boundary (dsh
/// `resolveObjective`).
fn resolve_objective(value: Option<&str>) -> Result<String, GoalError> {
    value
        .filter(|text| !text.trim().is_empty())
        .map(|text| text.trim().to_owned())
        .ok_or_else(|| {
            GoalError::new(
                "GOAL_INVALID_OBJECTIVE",
                "goal objective must be a non-empty string",
            )
        })
}

/// Validates and detaches one policy-owned blocker explanation (dsh
/// `resolveBlockReason`; the shape mirrors the fold's lower-kebab
/// rule).
fn resolve_block_reason(
    code: Option<&str>,
    message: Option<&str>,
) -> Result<GoalBlockReason, GoalError> {
    let refusal = || {
        GoalError::new(
            "GOAL_INVALID_BLOCK_REASON",
            "goal block reason requires a lower-kebab-case code and a non-empty message",
        )
    };
    let Some(code) = code else {
        return Err(refusal());
    };
    let Some(message) = message.filter(|text| !text.trim().is_empty()) else {
        return Err(refusal());
    };
    let mut chars = code.chars();
    let shaped = match chars.next() {
        Some(first) if first.is_ascii_lowercase() => {
            let body =
                chars.all(|rest| rest.is_ascii_lowercase() || rest.is_ascii_digit() || rest == '-');
            body && !code.ends_with('-') && !code.contains("--")
        }
        _ => false,
    };
    if !shaped {
        return Err(refusal());
    }
    Ok(GoalBlockReason {
        code: code.to_owned(),
        message: message.trim().to_owned(),
    })
}

/// Renders a stable invalid-transition error (dsh
/// `transitionError`).
fn transition_error(current: &GoalSnapshot, operation: &str, allowed: &[&str]) -> GoalError {
    GoalError::new(
        "GOAL_INVALID_TRANSITION",
        format!(
            "cannot {operation} goal \"{}\" from phase \"{}\"; expected {}",
            current.id,
            current.phase,
            allowed.join(" or ")
        ),
    )
}

/// The goal service backed exclusively by the owning session log (dsh
/// `GoalService`).
pub struct Goals {
    resolved_max_goal_rounds: i64,
    states: Mutex<HashMap<String, RuntimeState>>,
    seams: Box<dyn GoalSeams>,
    now: Box<dyn Fn() -> i64 + Send + Sync>,
}

impl std::fmt::Debug for Goals {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Goals")
            .field("resolved_max_goal_rounds", &self.resolved_max_goal_rounds)
            .finish_non_exhaustive()
    }
}

impl Goals {
    /// Assembles the service over the baked default round cap and the
    /// wire seams, under the real wall clock.
    #[must_use]
    pub fn new(seams: Box<dyn GoalSeams>) -> Self {
        Self::with_clock(
            seams,
            Box::new(|| {
                std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .map_or(0, |duration| {
                        i64::try_from(duration.as_millis()).unwrap_or(i64::MAX)
                    })
            }),
        )
    }

    /// Assembles the service under an injected clock (the wall-clock
    /// rollback pin tests).
    ///
    /// # Panics
    ///
    /// Never in practice: the baked default is a constant in range, so
    /// the static resolution cannot refuse.
    ///
    #[must_use]
    pub fn with_clock(seams: Box<dyn GoalSeams>, now: Box<dyn Fn() -> i64 + Send + Sync>) -> Self {
        // The baked default resolves statically (a constant in range by
        // construction; the resolve fn stays for the parity pin).
        Self {
            resolved_max_goal_rounds: resolve_max_goal_rounds(BAKED_DEFAULT_MAX_GOAL_ROUNDS)
                .expect("the baked default is in range"),
            states: Mutex::new(HashMap::new()),
            seams,
            now,
        }
    }

    /// The hosted wire seams (the tool bodies' authority reads ride
    /// the same faces).
    #[must_use]
    pub fn seams(&self) -> &dyn GoalSeams {
        self.seams.as_ref()
    }

    /// Reads the current goal for one exact live agent session (dsh
    /// `get`).
    ///
    /// # Errors
    ///
    /// The relayed replay-failure text or the read refusal (plain).
    pub fn get(&self, session: &str) -> Result<Option<GoalView>, GoalError> {
        let state = self.projection(session).map_err(GoalError::plain)?;
        let activation = self.activation_of(session);
        Ok(view(&state, activation))
    }

    /// Creates and arms a goal. A completed goal may be replaced; every
    /// other current phase must be cleared or resumed instead (dsh
    /// `create`).
    ///
    /// # Errors
    ///
    /// The dsh `GoalError` family, verbatim.
    ///
    /// # Panics
    ///
    /// Never: the existence check proved the current goal present
    /// immediately before the read-back.
    pub fn create(
        &self,
        session: &str,
        request: &CreateGoalRequest,
    ) -> Result<GoalView, GoalError> {
        let max_goal_rounds = resolve_max_goal_rounds(
            request
                .max_goal_rounds
                .unwrap_or(self.resolved_max_goal_rounds),
        )?;
        let objective = resolve_objective(Some(&request.objective))?;
        let state = self.projection(session).map_err(GoalError::plain)?;
        if let Some(current) = state
            .current
            .as_ref()
            .filter(|current| current.goal.phase != "complete")
        {
            return Err(GoalError::new(
                "GOAL_ALREADY_EXISTS",
                format!(
                    "goal \"{}\" already exists with phase \"{}\"",
                    current.goal.id, current.goal.phase
                ),
            ));
        }
        let now = (self.now)();
        let goal = GoalSnapshot {
            id: format!("goal-{}", uuid::Uuid::new_v4()),
            revision: 1,
            objective,
            phase: "active".to_owned(),
            max_goal_rounds,
            blocked_reason: None,
        };
        self.commit_snapshot(
            session,
            "create",
            &goal,
            0,
            now,
            now,
            GoalActivation::Armed,
            GoalOrigin::Host,
        )
    }

    /// Edits objective and/or round cap without changing phase (dsh
    /// `edit`).
    ///
    /// # Errors
    ///
    /// The dsh `GoalError` family, verbatim.
    pub fn edit(
        &self,
        session: &str,
        reference: &GoalRef,
        request: &EditGoalRequest,
    ) -> Result<GoalView, GoalError> {
        let state = self.prepare_mutation(session, reference)?;
        let Some(current) = &state.current else {
            return Err(GoalError::new("GOAL_NOT_FOUND", "no current goal"));
        };
        if request.objective.is_none() && request.max_goal_rounds.is_none() {
            return Err(GoalError::new(
                "GOAL_INVALID_EDIT",
                "goal edit requires objective and/or maxGoalRounds",
            ));
        }
        let mut goal = current.goal.clone();
        goal.revision += 1;
        if let Some(objective) = &request.objective {
            goal.objective = resolve_objective(Some(objective))?;
        }
        if let Some(max_goal_rounds) = request.max_goal_rounds {
            goal.max_goal_rounds = resolve_max_goal_rounds(max_goal_rounds)?;
        }
        self.commit_current(
            session,
            current,
            "edit",
            &goal,
            self.activation_of(session),
            GoalOrigin::Host,
        )
    }

    /// Pauses an active goal and disarms automatic continuation (dsh
    /// `pause`).
    ///
    /// # Errors
    ///
    /// The dsh `GoalError` family, verbatim.
    pub fn pause(&self, session: &str, reference: &GoalRef) -> Result<GoalView, GoalError> {
        self.transition_with_origin(
            session,
            reference,
            "pause",
            &["active"],
            "paused",
            GoalActivation::Disarmed,
            GoalOrigin::Host,
        )
    }

    /// Pauses an active goal from the model's `update_goal` tool (the
    /// mutation is recorded with the `model` origin so the round driver
    /// does not cancel the tool's own turn).
    ///
    /// # Errors
    ///
    /// The dsh `GoalError` family, verbatim.
    pub fn pause_from_model(
        &self,
        session: &str,
        reference: &GoalRef,
    ) -> Result<GoalView, GoalError> {
        self.transition_with_origin(
            session,
            reference,
            "pause",
            &["active"],
            "paused",
            GoalActivation::Disarmed,
            GoalOrigin::Model,
        )
    }

    /// Removes process-local continuation authority without changing the
    /// durable phase or revision (dsh `goals.disarm`).
    ///
    /// # Errors
    ///
    /// The relayed replay-failure text or the read refusal (plain).
    pub fn disarm(&self, session: &str) -> Result<Option<GoalView>, GoalError> {
        let activation = self.set_activation(session, GoalActivation::Disarmed);
        let state = self.projection(session).map_err(GoalError::plain)?;
        Ok(view(&state, activation))
    }

    /// Applies one process-local activation without a durable mutation
    /// (the dsh `setActivation`; publishes the edge only when the value
    /// changed).
    fn set_activation(&self, session: &str, activation: GoalActivation) -> GoalActivation {
        let mut states = self
            .states
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let runtime = states.entry(session.to_owned()).or_default();
        runtime.pending = None;
        let previous = runtime.activation;
        runtime.activation = activation;
        drop(states);
        if activation != previous {
            self.publish_activation_edge(session, activation);
        }
        activation
    }

    /// Resumes and arms a stopped goal, or rearms an active goal after
    /// a session-start edge, while its round budget still has capacity
    /// (dsh `resume`).
    ///
    /// # Errors
    ///
    /// The dsh `GoalError` family, verbatim.
    pub fn resume(&self, session: &str, reference: &GoalRef) -> Result<GoalView, GoalError> {
        let state = self.prepare_mutation(session, reference)?;
        let Some(current) = &state.current else {
            return Err(GoalError::new("GOAL_NOT_FOUND", "no current goal"));
        };
        let resumable = ["active", "paused", "blocked"];
        if !resumable.contains(&current.goal.phase.as_str()) {
            return Err(transition_error(&current.goal, "resume", &resumable));
        }
        if current.goal.phase == "active" && self.activation_of(session) == GoalActivation::Armed {
            return Err(GoalError::new(
                "GOAL_INVALID_TRANSITION",
                format!("goal \"{}\" is already active and armed", current.goal.id),
            ));
        }
        if current.rounds_started >= current.goal.max_goal_rounds {
            return Err(GoalError::new(
                "GOAL_INVALID_TRANSITION",
                format!(
                    "goal \"{}\" exhausted {} goal rounds; increase maxGoalRounds before resuming",
                    current.goal.id, current.goal.max_goal_rounds
                ),
            ));
        }
        let mut goal = current.goal.clone();
        goal.revision += 1;
        goal.phase = "active".to_string();
        goal.blocked_reason = None;
        self.commit_current(
            session,
            current,
            "resume",
            &goal,
            GoalActivation::Armed,
            GoalOrigin::Host,
        )
    }

    /// Marks a current non-complete goal complete and disarms it (dsh
    /// `complete`).
    ///
    /// # Errors
    ///
    /// The dsh `GoalError` family, verbatim.
    pub fn complete(&self, session: &str, reference: &GoalRef) -> Result<GoalView, GoalError> {
        self.transition(
            session,
            reference,
            "complete",
            &["active", "paused", "blocked"],
            "complete",
            GoalActivation::Disarmed,
        )
    }

    /// Marks an active goal blocked and disarms it, validating and
    /// detaching the policy-owned explanation (dsh `block` over
    /// `resolveBlockReason`).
    ///
    /// # Errors
    ///
    /// The dsh `GoalError` family, verbatim.
    pub fn block(
        &self,
        session: &str,
        reference: &GoalRef,
        code: &str,
        message: &str,
    ) -> Result<GoalView, GoalError> {
        let reason = resolve_block_reason(Some(code), Some(message))?;
        let state = self.prepare_mutation(session, reference)?;
        let Some(current) = &state.current else {
            return Err(GoalError::new("GOAL_NOT_FOUND", "no current goal"));
        };
        if current.goal.phase != "active" {
            return Err(transition_error(&current.goal, "block", &["active"]));
        }
        let mut goal = current.goal.clone();
        goal.revision += 1;
        goal.phase = "blocked".to_string();
        goal.blocked_reason = Some(reason);
        self.commit_current(
            session,
            current,
            "block",
            &goal,
            GoalActivation::Disarmed,
            GoalOrigin::Host,
        )
    }

    /// Clears the current goal while retaining a durable tombstone (dsh
    /// `clear`); returns the tombstone ref one past the cleared
    /// snapshot.
    ///
    /// # Errors
    ///
    /// The dsh `GoalError` family, verbatim.
    pub fn clear(&self, session: &str, reference: &GoalRef) -> Result<GoalRef, GoalError> {
        let state = self.prepare_mutation(session, reference)?;
        let Some(current) = &state.current else {
            return Err(GoalError::new("GOAL_NOT_FOUND", "no current goal"));
        };
        let tombstone = GoalRef {
            id: current.goal.id.clone(),
            revision: current.goal.revision + 1,
        };
        let change = GoalChange::Clear(GoalClearChange {
            cleared: tombstone.clone(),
            cleared_at: self.next_mutation_time(current.updated_at),
        });
        self.commit(session, &change, GoalActivation::Disarmed, GoalOrigin::Host)?;
        Ok(tombstone)
    }

    /// Resolves the durable projection used by a mutation and rejects
    /// stale or missing refs (dsh `prepareMutation` +
    /// `expectCurrent`).
    fn prepare_mutation(
        &self,
        session: &str,
        reference: &GoalRef,
    ) -> Result<GoalProjectionState, GoalError> {
        let state = self.projection(session).map_err(GoalError::plain)?;
        let Some(current) = &state.current else {
            return Err(GoalError::new("GOAL_NOT_FOUND", "no current goal"));
        };
        if reference.id != current.goal.id || reference.revision != current.goal.revision {
            return Err(GoalError::new(
                "GOAL_STALE_REVISION",
                format!(
                    "stale goal ref \"{}\" revision {}; current is \"{}\" revision {}",
                    reference.id, reference.revision, current.goal.id, current.goal.revision
                ),
            ));
        }
        Ok(state)
    }

    /// The shared validated phase transition (dsh `transition`).
    fn transition(
        &self,
        session: &str,
        reference: &GoalRef,
        operation: &str,
        allowed: &[&str],
        phase: &str,
        activation: GoalActivation,
    ) -> Result<GoalView, GoalError> {
        self.transition_with_origin(
            session,
            reference,
            operation,
            allowed,
            phase,
            activation,
            GoalOrigin::Host,
        )
    }

    /// The shared validated phase transition carrying the mutation's
    /// origin.
    #[expect(
        clippy::too_many_arguments,
        reason = "the tuple mirrors the dsh transition helper one field per parameter"
    )]
    fn transition_with_origin(
        &self,
        session: &str,
        reference: &GoalRef,
        operation: &str,
        allowed: &[&str],
        phase: &str,
        activation: GoalActivation,
        origin: GoalOrigin,
    ) -> Result<GoalView, GoalError> {
        let state = self.prepare_mutation(session, reference)?;
        let Some(current) = &state.current else {
            return Err(GoalError::new("GOAL_NOT_FOUND", "no current goal"));
        };
        if !allowed.contains(&current.goal.phase.as_str()) {
            return Err(transition_error(&current.goal, operation, allowed));
        }
        let mut goal = current.goal.clone();
        goal.revision += 1;
        goal.phase = phase.to_string();
        // The dsh `withPhase` rebuild carries no blocker: only `block`
        // attaches one, so leaving the blocked phase drops it.
        goal.blocked_reason = None;
        self.commit_current(session, current, operation, &goal, activation, origin)
    }

    /// Commits a mutation that retains the current goal's derived
    /// counters and times (dsh `commitCurrent`).
    fn commit_current(
        &self,
        session: &str,
        current: &GoalProjection,
        operation: &str,
        goal: &GoalSnapshot,
        activation: GoalActivation,
        origin: GoalOrigin,
    ) -> Result<GoalView, GoalError> {
        self.commit_snapshot(
            session,
            operation,
            goal,
            current.rounds_started,
            current.created_at,
            self.next_mutation_time(current.updated_at),
            activation,
            origin,
        )
    }

    /// Clamps a current goal's next timestamp across backward
    /// wall-clock movement (dsh `nextMutationTime`).
    fn next_mutation_time(&self, updated_at: i64) -> i64 {
        (self.now)().max(updated_at)
    }

    /// Builds and commits one full-snapshot mutation (dsh
    /// `commitSnapshot`).
    #[expect(
        clippy::too_many_arguments,
        reason = "the tuple mirrors the dsh commitSnapshot signature one field per parameter"
    )]
    fn commit_snapshot(
        &self,
        session: &str,
        operation: &str,
        goal: &GoalSnapshot,
        rounds_started: i64,
        created_at: i64,
        updated_at: i64,
        activation: GoalActivation,
        origin: GoalOrigin,
    ) -> Result<GoalView, GoalError> {
        let change = GoalChange::Snapshot(GoalSnapshotChange {
            operation: operation.to_owned(),
            goal: goal.clone(),
            rounds_started,
            created_at,
            updated_at,
        });
        let view_activation = self.commit(session, &change, activation, origin)?;
        Ok(GoalView {
            snapshot: goal.clone(),
            rounds_started,
            created_at,
            updated_at,
            activation: view_activation,
        })
    }

    /// Commits one mutation into the goal log and applies the
    /// process-local activation edge (dsh `commit`; the pending-edge
    /// offset comparison rides the append reply's landed seq).
    fn commit(
        &self,
        session: &str,
        change: &GoalChange,
        activation: GoalActivation,
        origin: GoalOrigin,
    ) -> Result<GoalActivation, GoalError> {
        // The pre-append offset capture (the dsh `agent.session.seq`):
        // one cold read under the mutation, before the lock.
        let offset = self.next_seq(session).map_err(GoalError::plain)?;
        {
            let mut states = self
                .states
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            states.entry(session.to_owned()).or_default().pending = Some((offset, activation));
        }
        let landed = match self.seams.append_change(session, &encode_change(change)) {
            Ok(seq) => seq,
            Err(message) => {
                if let Some(runtime) = self
                    .states
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner)
                    .get_mut(session)
                {
                    runtime.pending = None;
                }
                return Err(GoalError::plain(format!(
                    "goal commit append failed: {message}"
                )));
            }
        };
        let unrelated_interleaved =
            offset != landed && self.only_unrelated_events_interleaved(session, offset, landed);
        let mut states = self
            .states
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let Some(runtime) = states.get_mut(session) else {
            return Err(GoalError::plain(
                "goal runtime entry missing during commit".to_owned(),
            ));
        };
        let applied = runtime.pending == Some((landed, activation));
        runtime.pending = None;
        let previous = runtime.activation;
        runtime.activation = if applied {
            activation
        } else if unrelated_interleaved {
            // An unrelated writer appended between the offset capture and
            // this goal change (dsh's synchronous in-process append has no
            // such window): our goal change is still the latest mutation,
            // so the requested activation edge applies.
            activation
        } else {
            // A competing `goal/change` interleaved (or the log is
            // unreadable): fail closed to disarmed (the dsh listener's
            // mismatch arm).
            GoalActivation::Disarmed
        };
        let view_activation = runtime.activation;
        drop(states);
        // The activation edge (dsh `setActivation`: publish only when
        // the process-local value actually changed, with the exact
        // current goal identity — the payload omits `goal` when the
        // projection carries no current goal after a clear).
        if view_activation != previous {
            self.publish_activation_edge(session, view_activation);
        }
        // The scoped `goal/changed` edge after the durable mutation
        // committed (dsh `commit`: notification carries the operation,
        // exact ref, and the fresh view; absent goal for a clear
        // tombstone). fr carries the origin beside the change so the
        // round driver can tell a host pause from a model-tool pause.
        self.emit_changed_edge(session, change, view_activation, origin);
        Ok(view_activation)
    }

    /// Whether every event appended between the captured offset and the
    /// goal change's landed seq is unrelated to goals (no interleaved
    /// `goal/change` record). A read failure answers `false` (fail closed).
    fn only_unrelated_events_interleaved(&self, session: &str, offset: i64, landed: i64) -> bool {
        let Ok(Some(log)) = self.seams.read_log(session) else {
            return false;
        };
        log.events
            .iter()
            .filter(|event| {
                event
                    .get("seq")
                    .and_then(Value::as_i64)
                    .is_some_and(|seq| seq >= offset && seq < landed)
            })
            .all(|event| {
                event.get("type").and_then(Value::as_str) != Some(crate::goal::CHANGE_EVENT)
            })
    }

    /// Publishes the `goal/changed` payload for one committed mutation
    /// (dsh `commit`'s `GoalChanged`; fr adds `sessionId` and
    /// `initiatedBy`).
    fn emit_changed_edge(
        &self,
        session: &str,
        change: &GoalChange,
        activation: GoalActivation,
        origin: GoalOrigin,
    ) {
        let (operation, reference, goal) = match change {
            GoalChange::Snapshot(snapshot) => (
                snapshot.operation.as_str(),
                GoalRef {
                    id: snapshot.goal.id.clone(),
                    revision: snapshot.goal.revision,
                },
                Some(
                    GoalView {
                        snapshot: snapshot.goal.clone(),
                        rounds_started: snapshot.rounds_started,
                        created_at: snapshot.created_at,
                        updated_at: snapshot.updated_at,
                        activation,
                    }
                    .to_value(),
                ),
            ),
            GoalChange::Clear(clear) => ("clear", clear.cleared.clone(), None),
        };
        let mut body = serde_json::Map::new();
        body.insert("operation".to_owned(), json!(operation));
        body.insert(
            "ref".to_owned(),
            json!({ "id": reference.id, "revision": reference.revision }),
        );
        if let Some(goal) = goal {
            body.insert("goal".to_owned(), goal);
        }
        let payload = json!({
            "sessionId": session,
            "change": Value::Object(body),
            "initiatedBy": origin.as_str(),
        });
        self.seams.emit_changed(session, &payload);
    }

    /// Publishes the `goal/activation-changed` payload for one session
    /// (dsh `setActivation` :496-516): the goal key carries the exact
    /// current `{id, revision, activation}` when the projection holds
    /// one; a projection read failure or absent current goal leaves the
    /// key out (`{sessionId}` alone). A latched projection replay failure
    /// suppresses the whole edge (the dsh failure arm). The notification
    /// failure is dropped — the event is advisory and the next `goals.get`
    /// read compensates.
    fn publish_activation_edge(&self, session: &str, activation: GoalActivation) {
        // The dsh `setActivation` failure arm: a latched replay failure
        // suppresses the whole edge — publishing `{sessionId}` alone would
        // read as "the goal was cleared" to the badge consumer.
        let Ok(state) = self.projection(session) else {
            return;
        };
        if state.failure.is_some() {
            return;
        }
        let goal = state.current.map(|current| {
            json!({
                "id": current.goal.id,
                "revision": current.goal.revision,
                "activation": activation.as_str(),
            })
        });
        let payload = goal.map_or_else(
            || json!({ "sessionId": session }),
            |goal| json!({ "sessionId": session, "goal": goal }),
        );
        self.seams.emit_activation_changed(session, &payload);
    }

    /// The next sequence number the session's log will land (the
    /// pre-append offset capture).
    fn next_seq(&self, session: &str) -> Result<i64, String> {
        self.seams.read_log(session)?.map_or(Ok(0), |log| {
            let inherited = i64::try_from(log.inherited_event_count).unwrap_or(i64::MAX);
            let count = i64::try_from(log.events.len()).unwrap_or(i64::MAX);
            Ok(inherited.saturating_add(count))
        })
    }

    /// Reads the durable projection through the self-held fold (the
    /// Q110A-prime registrant self-read: cold-read the log tail, fold
    /// locally).
    fn projection(&self, session: &str) -> Result<GoalProjectionState, String> {
        let Some(log) = self.seams.read_log(session)? else {
            return Ok(GoalProjectionState::default());
        };
        let state = crate::goal::fold_log(&log.events);
        // The dsh `state()` reads: a latched replay failure surfaces
        // verbatim (a plain Error) while the failure is set.
        if let Some(failure) = &state.failure {
            return Err(failure.clone());
        }
        Ok(state)
    }

    /// Returns the process-local activation state, initially disarmed
    /// (dsh `runtimeState`; the lazy fresh-process shape).
    fn activation_of(&self, session: &str) -> GoalActivation {
        self.states
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .get(session)
            .map_or(GoalActivation::Disarmed, |runtime| runtime.activation)
    }
}

impl GoalView {
    /// The wire object (the dsh `GoalView` constructor key order:
    /// snapshot fields first, then the derived counters and activation).
    #[must_use]
    pub fn to_value(&self) -> Value {
        let mut value = self.snapshot.to_value();
        if let Some(object) = value.as_object_mut() {
            object.insert("roundsStarted".to_owned(), json!(self.rounds_started));
            object.insert("createdAt".to_owned(), json!(self.created_at));
            object.insert("updatedAt".to_owned(), json!(self.updated_at));
            object.insert("activation".to_owned(), json!(self.activation.as_str()));
        }
        value
    }
}

/// Builds a detached current view (dsh `view`).
fn view(state: &GoalProjectionState, activation: GoalActivation) -> Option<GoalView> {
    let current = state.current.as_ref()?;
    Some(GoalView {
        snapshot: current.goal.clone(),
        rounds_started: current.rounds_started,
        created_at: current.created_at,
        updated_at: current.updated_at,
        activation,
    })
}

/// Encodes one mutation onto the durable wire shape (the dsh change
/// key order).
fn encode_change(change: &GoalChange) -> Value {
    match change {
        GoalChange::Snapshot(snapshot) => {
            let mut object = serde_json::Map::new();
            object.insert("kind".to_owned(), json!(crate::goal::CHANGE_EVENT));
            object.insert("version".to_owned(), json!(GOAL_CHANGE_VERSION));
            object.insert("operation".to_owned(), json!(snapshot.operation));
            object.insert("goal".to_owned(), snapshot.goal.to_value());
            object.insert("roundsStarted".to_owned(), json!(snapshot.rounds_started));
            object.insert("createdAt".to_owned(), json!(snapshot.created_at));
            object.insert("updatedAt".to_owned(), json!(snapshot.updated_at));
            Value::Object(object)
        }
        GoalChange::Clear(clear) => {
            let mut object = serde_json::Map::new();
            object.insert("kind".to_owned(), json!(crate::goal::CHANGE_EVENT));
            object.insert("version".to_owned(), json!(GOAL_CHANGE_VERSION));
            object.insert("operation".to_owned(), json!("clear"));
            object.insert(
                "cleared".to_owned(),
                json!({ "id": clear.cleared.id, "revision": clear.cleared.revision }),
            );
            object.insert("clearedAt".to_owned(), json!(clear.cleared_at));
            Value::Object(object)
        }
    }
}

#[cfg(test)]
mod tests;
