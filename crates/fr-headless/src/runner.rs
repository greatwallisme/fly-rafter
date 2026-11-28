//! The one-shot runner (the dsh `headless/src/index.ts` port over the
//! fr wire).
//!
//! Behavior contract: parse the startup row, read the task (argument or
//! stdin), resolve the Agent (fresh identity or exact adoption with the
//! four refusals plus the live refusal and the resume re-check), drive the
//! task to quiescence, stream provider reasoning to stderr (default mode),
//! flush the session, summarize the durable log for the final answer, and
//! request process exit through the `headless/exit` event. With `--json`
//! the run projects newline-delimited events instead of the final text.
//!
//! Quiescence rides the decision-46 face (the `agent/status` event stream
//! plus a non-blocking query — a blocking require would violate the
//! shell's fast-path invariant): the runner consumes its own bus queue and
//! parks on it, so the whenIdle semantics are the event-driven twin of the
//! dsh `activityDone` do-while — wait for the claim (the Running flip)
//! after a followup, then the Idle commit. The `waitForChildren` lane
//! asks the `subagents` service after every Idle commit (the dsh
//! `subagents?.waitForChildren` projection); a settled parent with no
//! progressing descendants and an unchanged seq leaves the loop, and an
//! absent or refusing service reads as "no children" (the dsh optional
//! chaining face).
//!
//! Completion is log-authoritative: collection reads the durable run
//! slice once and projects the events the advisory pump did not deliver,
//! in seq order (filling mid-slice gaps and de-duplicating), applies the
//! failure cure from that log, and summarizes the same slice. A driver
//! thread that dies without an Idle commit (an uncontained panic) parks
//! the runner forever, exactly like the dsh promise never settling —
//! containment is the driver's own contract.

use std::collections::{BTreeMap, VecDeque};
use std::io::{IsTerminal, Read as _, Write as _};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex};

use fr_agent_loop::assistant_stream::AssistantStreamFrame;
use fr_agent_loop::outbound::Outbound;
use fr_agent_loop::phase::AgentStatus;
use fr_wire::call_config::Failure;
use fr_wire::event::{
    SessionEvent, SessionEventData, SessionHeader, TurnEndReason, TurnEndReasonKind,
};
use fr_wire::services::agent;
use fr_wire::services::agent_default_model;
use fr_wire::services::session_persistence as persistence;
use fr_wire::services::session_query;
use fr_wire::services::subagents;

use crate::adopt::{assert_adoptable, refusals};
use crate::help_text::HEADLESS_HELP;
use crate::json_stream::{JsonProjection, JsonSink, bound_json_line};
use crate::reasoning::ReasoningStream;
use crate::startup::{StartupOutcome, StartupValues, parse};

/// The one decoded bus event the runner consumes.
#[derive(Debug)]
pub enum BusEvent {
    /// One `agent/status` flip (payload `{"sessionId","status"}`).
    Status {
        /// The session whose loop flipped.
        session_id: String,
        /// The new status.
        status: AgentStatus,
    },
    /// One `agent/error` boundary failure (the Q4B payload).
    Failure {
        /// The session whose boundary reported the failure.
        session_id: String,
        /// The session log seq at the failure (the consumer's `atOffset`).
        seq: u64,
        /// The structured failure facts.
        error: Failure,
    },
    /// One `agent/assistant-stream` bus batch (payload
    /// `{"sessionId","frames":[...]}`).
    Frames {
        /// The session whose driver emitted the batch.
        session_id: String,
        /// The attempt frames, in emission order.
        frames: Vec<AssistantStreamFrame>,
    },
    /// One `session/event` pump record (payload `{"sessionId","event"}`).
    SessionEvent {
        /// The session the event belongs to.
        session_id: String,
        /// The full event document; boxed so this variant does not dominate
        /// the enum's size (the event is 376 bytes).
        event: Box<SessionEvent>,
    },
}

/// The runner's event queue: the dylib `on_event` face pushes, the runner
/// thread pops (and parks on the condition when it needs the next event).
///
/// The `close` face breaks every wait at teardown: the runner is a
/// long-lived waiter on composition events, and the owner's coordinated
/// shutdown signals it before the join (the dsh twin: an early process
/// dispose while settlement is pending makes the runner return quietly).
#[derive(Debug, Default)]
pub struct RunnerBus {
    inner: Mutex<RunnerBusState>,
    signal: Condvar,
}

#[derive(Debug, Default)]
struct RunnerBusState {
    queue: VecDeque<BusEvent>,
    closed: bool,
}

impl RunnerBus {
    /// An empty queue.
    #[must_use]
    pub const fn new() -> Self {
        Self {
            inner: Mutex::new(RunnerBusState {
                queue: VecDeque::new(),
                closed: false,
            }),
            signal: Condvar::new(),
        }
    }

    /// Pushes one decoded event and wakes the parked runner.
    ///
    /// # Panics
    ///
    /// Panics if the queue lock is poisoned (a holder panicked).
    pub fn push(&self, event: BusEvent) {
        {
            let mut state = self.inner.lock().expect("runner bus lock poisoned");
            state.queue.push_back(event);
        }
        self.signal.notify_all();
    }

    /// Closes the bus: every current and future wait drains the remaining
    /// events and then ends with [`None`] (the teardown's wake-before-join
    /// discipline).
    ///
    /// # Panics
    ///
    /// Panics if the queue lock is poisoned (a holder panicked).
    pub fn close(&self) {
        {
            let mut state = self.inner.lock().expect("runner bus lock poisoned");
            state.closed = true;
        }
        self.signal.notify_all();
    }

    /// Whether the bus is closed (the composition is tearing down); a
    /// poisoned lock reports closed so the caller takes the quiet path.
    #[must_use]
    pub fn is_closed(&self) -> bool {
        self.inner.lock().map_or(true, |state| state.closed)
    }

    /// Pops the next event, parking until one arrives; `None` once the
    /// bus is closed and drained.
    ///
    /// # Panics
    ///
    /// Panics if the queue lock is poisoned (a holder panicked).
    pub fn pop_wait(&self) -> Option<BusEvent> {
        let mut state = self.inner.lock().expect("runner bus lock poisoned");
        loop {
            if let Some(event) = state.queue.pop_front() {
                return Some(event);
            }
            if state.closed {
                return None;
            }
            state = self.signal.wait(state).expect("runner bus wait poisoned");
        }
    }

    /// Pops the next event, parking at most `timeout`; `None` on timeout,
    /// on a closed-and-drained bus, or a poisoned wait.
    ///
    /// The settle loop needs this: its fence probes (two cross-plugin
    /// reads per iteration) can stay false without any bus event arriving,
    /// and [`Self::pop_wait`] would park forever while a spin on the
    /// probes would peg a core. A bounded park re-probes at the timeout
    /// rate instead of either extreme.
    ///
    /// # Panics
    ///
    /// Panics if the queue lock is poisoned (a holder panicked).
    pub fn pop_wait_timeout(&self, timeout: std::time::Duration) -> Option<BusEvent> {
        let deadline = std::time::Instant::now() + timeout;
        let mut state = self.inner.lock().expect("runner bus lock poisoned");
        loop {
            if let Some(event) = state.queue.pop_front() {
                return Some(event);
            }
            if state.closed {
                return None;
            }
            let remaining = deadline.saturating_duration_since(std::time::Instant::now());
            if remaining.is_zero() {
                return None;
            }
            let (next, _) = self
                .signal
                .wait_timeout(state, remaining)
                .expect("runner bus wait poisoned");
            state = next;
        }
    }
}

/// The runner's outbound faces: the copied vtable seam plus its own bus
/// queue (the `on_event` fan-in target).
#[derive(Debug, Clone)]
pub struct RunnerDeps {
    /// The activation's outbound seam (require + the exit emit).
    pub outbound: Outbound,
    /// The event queue the shell's `on_event` feeds.
    pub bus: Arc<RunnerBus>,
}

/// One cross-plugin service call, flattened to the failure text the dsh
/// error carries (`Error.message`).
fn require(
    deps: &RunnerDeps,
    service: &str,
    method: u32,
    payload: &[u8],
) -> Result<Vec<u8>, String> {
    deps.outbound
        .require(service, method, payload)
        .map_err(|error| error.to_string())
}

/// Encodes one JSON payload, failing loud on the encode (serde over
/// owned values cannot fail in practice; the arm keeps the face total).
fn encode(value: &serde_json::Value, what: &str) -> Result<Vec<u8>, String> {
    serde_json::to_vec(value).map_err(|error| format!("{what} payload encode failed: {error}"))
}

/// The default model selection the runner reads before creating an Agent
/// (the dsh `agentDefaultModel.currentSelection`).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ModelSelection {
    /// The provider route key.
    pub provider: Option<String>,
    /// The model id.
    pub model: Option<String>,
    /// The adapter-owned reasoning effort.
    pub reasoning_effort: Option<String>,
}

impl ModelSelection {
    /// Reads the selection through the `agent-default-model` service (the
    /// dsh `ctx.agentDefaultModel.currentSelection()` read; the runner
    /// injects that face, exactly as dsh's runner injects
    /// `[agentDefaultModel, agents, sessions]`).
    ///
    /// A refused read answers the empty selection: the create/resume arms
    /// then carry no route and the driver fails the turn with its own
    /// `has no provider/model` diagnostic, which is the same closed state a
    /// missing provider produces upstream. The refusal text is reported once
    /// so the cause is not silent.
    ///
    /// # Errors
    ///
    /// The selection reply decode failure (a live service answered garbage);
    /// a refused require answers the empty selection with a stderr note.
    pub fn read(deps: &RunnerDeps) -> Result<Self, String> {
        let reply = match require(
            deps,
            agent_default_model::SERVICE_NAME,
            agent_default_model::METHOD_CURRENT_SELECTION,
            b"{}",
        ) {
            Ok(reply) => reply,
            Err(error) => {
                let _ = writeln!(
                    std::io::stderr(),
                    "fr: headless: the agent-default-model read failed ({error}); creating Agents without a route"
                );
                return Ok(Self::default());
            }
        };
        let document: serde_json::Value = serde_json::from_slice(&reply)
            .map_err(|error| format!("agent-default-model reply decode: {error}"))?;
        let text = |key: &str| {
            document
                .get(key)
                .and_then(serde_json::Value::as_str)
                .map(str::to_owned)
        };
        Ok(Self {
            provider: text("provider"),
            model: text("model"),
            reasoning_effort: text("reasoningEffort"),
        })
    }
}

/// The run's final facts: the answer text and the turn outcome.
#[derive(Debug)]
pub struct RunOutcome {
    /// The last non-empty committed assistant text.
    pub text: String,
    /// The last `turn/end` reason on the run's slice.
    pub reason: Option<TurnEndReason>,
}

/// How one run ends: the exit code, or a quiet stop (the composition
/// tore down under the runner — the dsh `settlement pending` return; no
/// output faces, no exit request, the thread just ends).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DriveEnd {
    /// The run completed: request this exit code.
    Code(u32),
    /// The composition tore down under the runner: stop quietly.
    Shutdown,
}

/// One observation snapshot the adoption checks read.
struct Observation {
    /// The session header.
    header: SessionHeader,
    /// The durable events the snapshot carries.
    events: Vec<SessionEvent>,
}

/// Decodes one observation reply (`{"source","header","inheritedEventCount","events",...}`).
fn decode_observation(reply: &[u8]) -> Result<Observation, String> {
    #[derive(serde::Deserialize)]
    #[serde(rename_all = "camelCase")]
    struct Reply {
        header: SessionHeader,
        events: Vec<SessionEvent>,
    }
    let reply: Reply =
        serde_json::from_slice(reply).map_err(|error| format!("observation decode: {error}"))?;
    Ok(Observation {
        header: reply.header,
        events: reply.events,
    })
}

/// Decodes one log read reply (`{"events","total","header",...}`).
fn decode_read(reply: &[u8]) -> Result<(Vec<SessionEvent>, u64), String> {
    #[derive(serde::Deserialize)]
    #[serde(rename_all = "camelCase")]
    struct Reply {
        events: Vec<SessionEvent>,
        total: u64,
    }
    let reply: Reply =
        serde_json::from_slice(reply).map_err(|error| format!("log read decode: {error}"))?;
    Ok((reply.events, reply.total))
}

/// Reads the session's durable log length (the dsh `session.seq` read).
fn read_total(deps: &RunnerDeps, session_id: &str) -> Result<u64, String> {
    // An empty range returns the authoritative length without shipping the
    // whole log (a full read can exceed the cross-plugin reply ceiling on
    // long sessions).
    let payload = encode(
        &serde_json::json!({ "id": session_id, "from": 0, "to": 0 }),
        "log read",
    )?;
    let reply = require(
        deps,
        persistence::SERVICE_NAME,
        persistence::METHOD_SESSION_READ,
        &payload,
    )?;
    let (_, total) = decode_read(&reply)?;
    Ok(total)
}

/// Whether any descendant of the session is still progressing (the dsh
/// `subagents?.waitForChildren` projection over the wire join probe).
///
/// The probe is advisory and fail-soft: an absent service reads as "no
/// children" (the dsh optional-chaining face — a headless composition
/// without the subagent plugin must not hang the run). `present` caches
/// the positive capability: once the subagents service answered
/// anything, a query error reads as "still progressing" so the loop
/// retries instead of completing under a late settlement (the
/// closing-message teardown race).
fn children_progressing(deps: &RunnerDeps, session_id: &str, present: &mut bool) -> bool {
    let Ok(payload) = encode(
        &serde_json::json!({ "sessionId": session_id }),
        "children probe",
    ) else {
        return false;
    };
    let Ok(reply) = require(
        deps,
        subagents::SERVICE_NAME,
        subagents::METHOD_WAIT_FOR_CHILDREN,
        &payload,
    ) else {
        if *present {
            return true;
        }
        *present = service_present(deps, subagents::SERVICE_NAME, subagents::METHOD_DESCRIBE);
        return *present;
    };
    *present = true;
    let Ok(reply): Result<serde_json::Value, _> = serde_json::from_slice(&reply) else {
        return false;
    };
    reply
        .get("progressing")
        .and_then(serde_json::Value::as_bool)
        .unwrap_or(false)
}

/// One `agent/status` reply as the settle gate reads it.
///
/// Decoded through `AgentStatus` (the same vocabulary the agent service
/// serializes) so a status rename or an added variant is a compile error
/// here instead of a silent never-settles hang.
#[derive(serde::Deserialize)]
#[serde(rename_all = "camelCase")]
struct StatusReply {
    status: AgentStatus,
}

/// The synchronous whenIdle fence (decision 46's query face): the
/// event-observed status lags the queue — a settlement notice enqueued
/// between the turns publishes no new event until the queued turn's
/// driver wakes — so the completion check must probe the agent's query
/// face, which folds undrained inbound commands into Running.
///
/// Fail-soft ONLY while the service is absent (a headless composition
/// without the agent plugin must not hang the run). `present` caches the
/// positive capability: once the agent service answered anything, a
/// query error is a transient contention (the settlement-notice turn's
/// startup window) and reads as NOT settled so the loop retries; the
/// negative is never cached, so one unlucky describe error cannot
/// permanently disable the fence for this run.
fn agent_settled(deps: &RunnerDeps, session_id: &str, present: &mut bool) -> bool {
    let Ok(payload) = encode(
        &serde_json::json!({ "sessionId": session_id }),
        "agent status probe",
    ) else {
        return true;
    };
    let Ok(reply) = require(deps, agent::SERVICE_NAME, agent::METHOD_STATUS, &payload) else {
        if *present {
            return false;
        }
        *present = service_present(deps, agent::SERVICE_NAME, agent::METHOD_DESCRIBE);
        return !*present;
    };
    *present = true;
    // Fail-closed, and typed: only the positive `idle` word reads as
    // settled (dsh requires `agent.status === 'idle'`, `index.ts:372`).
    // Decoding through `AgentStatus` rather than a string literal makes a
    // vocabulary change a compile error instead of a silent never-settles
    // hang; a reply that fails to decode holds the wait.
    serde_json::from_slice::<StatusReply>(&reply)
        .is_ok_and(|value| value.status == AgentStatus::Idle)
}

/// Whether the named service answers its describe face (the capability
/// probe behind the fence's fail-soft legs: only an ABSENT service reads
/// as "nothing to wait for"; a present service whose query errors
/// transiently must hold the wait, or the runner tears the agent down
/// under a queued turn — the `acp_delegate` closing-message flake).
fn service_present(deps: &RunnerDeps, service: &str, describe_method: u32) -> bool {
    deps.outbound
        .require(service, describe_method, b"{}")
        .is_ok()
}

/// Resolves the Agent for one run by adopting the persisted Session with
/// the requested id: the two presence double-checks, the live refusal,
/// the observation refusal family, the resume, and the post-lease
/// re-check (the dsh `resolveAgent` order, wording verbatim).
fn resolve_agent(
    deps: &RunnerDeps,
    session_id: &str,
    selection: &ModelSelection,
    cwd: &str,
) -> Result<(), String> {
    // Resuming promises the caller a log a later process can continue; a
    // composition without the persistence face would lose the history at
    // exit, so the miscomposed profile fails loud before the resume.
    if deps
        .outbound
        .require(
            persistence::SERVICE_NAME,
            persistence::METHOD_DESCRIBE,
            b"{}",
        )
        .is_err()
    {
        return Err(refusals::PERSISTENCE_REQUIRED.to_owned());
    }
    // A later process holds no live Agent and has to find the id through
    // the query service, so every `--session-id` run requires it.
    if deps
        .outbound
        .require(
            session_query::SERVICE_NAME,
            session_query::METHOD_DESCRIBE,
            b"{}",
        )
        .is_err()
    {
        return Err(refusals::QUERY_REQUIRED.to_owned());
    }
    let live = live_probe(deps, session_id)?;
    if live {
        // The adoptability rules run first so a real mismatch is named
        // instead of the generic refusal (the dsh order).
        let observation = observe(deps, session_id)?;
        assert_adoptable(&observation.header, &observation.events, session_id, cwd)?;
        return Err(refusals::live_agent(session_id));
    }
    let observation = match observe(deps, session_id) {
        Ok(observation) => observation,
        Err(error) => {
            if error.contains("SESSION_QUERY_SESSION_NOT_FOUND") {
                // `--session-id` resumes a conversation that already
                // exists; starting a new one is the no-id path, which
                // generates its own identity. Creating the requested id
                // here would turn a typo into a brand-new empty history
                // the caller believes it is continuing.
                return Err(refusals::not_found(session_id));
            }
            return Err(error);
        }
    };
    assert_adoptable(&observation.header, &observation.events, session_id, cwd)?;
    resume_driver(deps, session_id, selection)?;
    // The observation is a snapshot: another writer may have appended
    // before this process took the write lease. Re-check the log the
    // resume actually attached, now that no other process can append.
    let recheck = observe(deps, session_id)?;
    assert_adoptable(&recheck.header, &recheck.events, session_id, cwd)?;
    Ok(())
}

/// Probes the driver registry without minting a mailbox (the no-create
/// live read, the dsh `agents.get` face).
fn live_probe(deps: &RunnerDeps, session_id: &str) -> Result<bool, String> {
    #[derive(serde::Deserialize)]
    struct Reply {
        live: bool,
    }
    let payload = encode(
        &serde_json::json!({ "sessionId": session_id }),
        "live probe",
    )?;
    let reply = require(deps, agent::SERVICE_NAME, agent::METHOD_LIVE, &payload)?;
    let reply: Reply =
        serde_json::from_slice(&reply).map_err(|error| format!("live probe decode: {error}"))?;
    Ok(reply.live)
}

/// Reads one exact observation through the session-query face.
fn observe(deps: &RunnerDeps, session_id: &str) -> Result<Observation, String> {
    let payload = encode(&serde_json::json!({ "id": session_id }), "observe")?;
    let reply = require(
        deps,
        session_query::SERVICE_NAME,
        session_query::METHOD_OBSERVE,
        &payload,
    )?;
    decode_observation(&reply)
}

/// Resumes the session driver over the agent face (the Q9A payload).
fn resume_driver(
    deps: &RunnerDeps,
    session_id: &str,
    selection: &ModelSelection,
) -> Result<(), String> {
    let payload = encode(
        &serde_json::json!({
            "sessionId": session_id,
            "provider": selection.provider,
            "model": selection.model,
            "reasoningEffort": selection.reasoning_effort,
        }),
        "resume",
    )?;
    let reply = require(deps, agent::SERVICE_NAME, agent::METHOD_RESUME, &payload)?;
    expect_session_handle(&reply, session_id, "resume")
}

/// Creates the session driver over the agent face (the Q9A payload with
/// the workspace root).
fn create_driver(
    deps: &RunnerDeps,
    session_id: &str,
    cwd: &str,
    selection: &ModelSelection,
) -> Result<(), String> {
    let payload = encode(
        &serde_json::json!({
            "sessionId": session_id,
            "cwd": cwd,
            "provider": selection.provider,
            "model": selection.model,
            "reasoningEffort": selection.reasoning_effort,
        }),
        "create",
    )?;
    let reply = require(deps, agent::SERVICE_NAME, agent::METHOD_CREATE, &payload)?;
    expect_session_handle(&reply, session_id, "create")
}

/// Validates the lifecycle reply carries the session handle (the spec's
/// session-handle face).
fn expect_session_handle(reply: &[u8], session_id: &str, what: &str) -> Result<(), String> {
    let reply: serde_json::Value =
        serde_json::from_slice(reply).map_err(|error| format!("{what} reply decode: {error}"))?;
    let echoed = reply
        .get("sessionId")
        .and_then(serde_json::Value::as_str)
        .ok_or_else(|| format!("{what} reply carries no sessionId"))?;
    if echoed != session_id {
        return Err(format!(
            "{what} reply names session \"{echoed}\", expected \"{session_id}\""
        ));
    }
    Ok(())
}

/// The runner's own view of the consumed stream: the status mirror, the
/// post-followup claim latch, the failure tracker, and the projection
/// catch-up counters. All state flows through this one consumer, so the
/// whenIdle wait is race-free by construction (events arrive in order per
/// name and every observation happens on the consuming thread).
#[derive(Debug, Default)]
struct Observer {
    /// The last `agent/status` seen for the session.
    status: Option<AgentStatus>,
    /// Whether a Running flip was seen since the followup was submitted.
    running_latched: bool,
    /// The uncured `agent/error` (the dsh failure tracker: cleared by the
    /// first same-session `turn/end` at or past the failure offset).
    failure: Option<(Failure, u64)>,
    /// The next run-slice seq the JSON projection expects (the ordered
    /// gate); `None` in default mode, where nothing is projected live.
    next_seq: Option<u64>,
    /// Run-slice events that arrived out of order. The live lane projects
    /// only a contiguous prefix; the durable log supersedes this map at
    /// collection time (it also fills mid-slice gaps).
    pending: BTreeMap<u64, Box<SessionEvent>>,
    /// An inbox splice landed whose followup turn has not committed idle
    /// yet (the dsh `whenIdle` drains scheduled work before resolving;
    /// the log mirror cannot see the driver's queued decision, so the
    /// splice announces it).
    splice_pending: bool,
}

/// Feeds one run-slice event to the JSON projection when the mode has one.
fn project_event<O: JsonSink>(event: &SessionEvent, sinks: &mut Sinks<'_, O>) {
    if let Some(projection) = sinks.projection.as_mut() {
        projection.observe(event);
    }
}

/// Whether one `agent/inbox/spliced` event removed queued work as a
/// cancellation (`outcome: "canceled"`): that splice consumes the queued
/// followup instead of promising one, so it must clear the pending flag
/// (foundation.md item 8).
///
/// The word is stamped by every discarding deletion, which includes the
/// driver's own pre-step instruction sweep (`driver.rs`'s `remove`). That is
/// safe here only because the settle gate also reads the agent service's
/// `status`, which folds a non-empty pending inbox into `running`
/// (`fr-agent-loop` `METHOD_STATUS`): clearing this flag mid-turn cannot
/// settle the run early while the inbox still holds work. If that status
/// fold is ever removed, this predicate must learn to distinguish the
/// driver sweep from the user cancel.
fn splice_is_canceled(event: &SessionEvent) -> bool {
    let SessionEventData::Unknown(unknown) = &event.data else {
        return false;
    };
    unknown
        .data
        .get("outcome")
        .and_then(serde_json::Value::as_str)
        .is_some_and(|outcome| outcome == "canceled")
}

impl Observer {
    /// Absorbs one bus event, feeding the sinks it owns.
    fn absorb<O: JsonSink, E: JsonSink>(
        &mut self,
        event: BusEvent,
        session_id: &str,
        sinks: &mut Sinks<'_, O>,
        err: &mut E,
    ) {
        match event {
            BusEvent::Status {
                session_id: subject,
                status,
            } => {
                if subject != session_id {
                    return;
                }
                if status == AgentStatus::Running {
                    self.running_latched = true;
                }
                self.status = Some(status);
            }
            BusEvent::Failure {
                session_id: subject,
                seq,
                error,
            } => {
                if subject != session_id {
                    return;
                }
                self.failure = Some((error, seq));
            }
            BusEvent::Frames {
                session_id: subject,
                frames,
            } => {
                // A foreign session's frames never reach this run's
                // reasoning feed: one process may host an in-process
                // subagent child beside the observed session.
                if subject != session_id {
                    return;
                }
                let Some(reasoning) = sinks.reasoning.as_mut() else {
                    return;
                };
                for frame in &frames {
                    reasoning.observe(frame, err);
                }
            }
            BusEvent::SessionEvent {
                session_id: subject,
                event,
            } => {
                if subject != session_id {
                    return;
                }
                let seq = event.seq.get();
                // The failure cure: the first same-session terminal at or
                // past the failure offset (the dsh tracker).
                if event.event_type() == "turn/end" {
                    // The turn cycle committed: any splice it consumed is
                    // drained, and the tracker cures at or past the offset.
                    self.splice_pending = false;
                    if let Some((_, at_offset)) = self.failure
                        && seq >= at_offset
                    {
                        self.failure = None;
                    }
                } else if event.event_type() == "agent/inbox/spliced" {
                    // A next-turn splice announces queued driver work: the
                    // idle mirror must not settle before that turn cycle.
                    // A splice that REMOVED queued work (cancel's
                    // `outcome: "canceled"` discard) clears the pending
                    // flag again — otherwise a cancel with a non-empty
                    // inbox leaves the flag latched forever and the idle
                    // gate never settles (foundation.md item 8).
                    self.splice_pending = !splice_is_canceled(&event);
                }
                // Ordered projection: the live lane projects only a
                // contiguous prefix of the run slice; an out-of-order
                // event waits for its gap, and the durable log fills any
                // gap that never closes.
                let Some(next) = self.next_seq else {
                    return;
                };
                if seq < next {
                    return;
                }
                if seq == next {
                    project_event(&event, sinks);
                    self.next_seq = Some(next.saturating_add(1));
                    self.drain_pending(sinks);
                } else {
                    self.pending.entry(seq).or_insert(event);
                }
            }
        }
    }

    /// Projects every buffered event that now extends the contiguous
    /// prefix.
    fn drain_pending<O: JsonSink>(&mut self, sinks: &mut Sinks<'_, O>) {
        while let Some(next) = self.next_seq {
            let Some(event) = self.pending.remove(&next) else {
                break;
            };
            project_event(&event, sinks);
            self.next_seq = Some(next.saturating_add(1));
        }
    }

    /// Parks the runner until the turn cycle the followup started has
    /// committed idle (the event-driven `whenIdle`): the no-news state is
    /// idle (the driver starts idle and only ever publishes flips), so
    /// before any activity is pending this returns immediately; after a
    /// followup it waits for the claim first, then the idle commit.
    /// Returns `false` when the bus closed (the composition is tearing
    /// down): every caller aborts the run quietly.
    fn wait_turn_cycle<O: JsonSink, E: JsonSink>(
        &mut self,
        deps: &RunnerDeps,
        session_id: &str,
        expect_activity: bool,
        sinks: &mut Sinks<'_, O>,
        err: &mut E,
    ) -> bool {
        while {
            let idle = self.status.is_none_or(|status| status == AgentStatus::Idle)
                && !self.splice_pending;
            !idle || (expect_activity && !self.running_latched)
        } {
            let Some(event) = deps.bus.pop_wait() else {
                return false;
            };
            self.absorb(event, session_id, sinks, err);
        }
        true
    }
}

/// The per-run output sinks over one borrowed stdout face.
struct Sinks<'a, O: JsonSink> {
    /// The `--json` projection (`None` in default mode).
    projection: Option<JsonProjection<&'a mut O>>,
    /// The default-mode reasoning projection (`None` in `--json` mode).
    reasoning: Option<ReasoningStream>,
}

/// The process stdout face (the runner is the sole stdout writer). A write
/// failure is sticky: the first failure (a closed consumer pipe — EPIPE —
/// being the common case) is remembered, and the exit mapping escalates to
/// a non-zero code, so a `--json` consumer that goes away mid-stream
/// cannot silently cost exit 0 with the final frame lost (foundation.md
/// item 11; dsh exposes the equivalent through Node's stream error).
#[derive(Clone)]
struct StdoutSink {
    failed: &'static AtomicBool,
}

impl JsonSink for StdoutSink {
    fn write(&mut self, chunk: &str) {
        let mut out = std::io::stdout().lock();
        let result = out.write_all(chunk.as_bytes()).and_then(|()| out.flush());
        if result.is_err() {
            self.failed.store(true, Ordering::Release);
        }
    }
}

/// The process stderr face. A write failure is deliberately not tracked:
/// the diagnostic channel is the only place such a failure could be
/// reported, so a sticky flag here would be state no reader can act on
/// (stderr loss must never escalate the exit code, and the caller that
/// would print the escalation has nowhere to print it).
#[derive(Clone, Default)]
struct StderrSink;

impl JsonSink for StderrSink {
    fn write(&mut self, chunk: &str) {
        let mut out = std::io::stderr().lock();
        let _ = out.write_all(chunk.as_bytes()).and_then(|()| out.flush());
    }
}

/// The process-facing output pair (the dsh `HeadlessIo` twin). The real
/// runner uses the stdio faces; tests substitute captures.
#[derive(Debug)]
pub struct Faces<O: JsonSink, E: JsonSink> {
    /// The stdout face (the answer or the event stream).
    pub out: O,
    /// The stderr face (reasoning, usage text, failure lines).
    pub err: E,
}

/// Aggregates the last assistant text and turn outcome over one run's
/// slice of the durable log (the dsh `summarize`; a hole in the slice is
/// a loud error, not a silent skip).
///
/// # Errors
///
/// Fails when the log read leaves a gap inside the run's slice (the dsh
/// `headless summary cannot read seq` refusal).
fn summarize(events: &[SessionEvent], first_seq: u64, total: u64) -> Result<RunOutcome, String> {
    let mut started = false;
    let mut text = String::new();
    let mut reason: Option<TurnEndReason> = None;
    let mut selected = 0_u64;
    for event in events.iter().filter(|event| event.seq.get() >= first_seq) {
        selected += 1;
        if matches!(&event.data, fr_wire::event::SessionEventData::TurnStart(_)) {
            started = true;
            continue;
        }
        if !started {
            continue;
        }
        if let fr_wire::event::SessionEventData::AssistantMessage(message) = &event.data
            && let fr_wire::Message::Known(message) = &message.message
            && let fr_wire::KnownMessage::Assistant { content, .. } = message.as_ref()
        {
            let joined = content
                .iter()
                .filter_map(|block| match block {
                    fr_wire::ContentBlock::Known(fr_wire::KnownContentBlock::Text {
                        text, ..
                    }) => Some(text.as_str()),
                    _ => None,
                })
                .collect::<String>();
            if !joined.is_empty() {
                text = joined;
            }
        }
        if let fr_wire::event::SessionEventData::TurnEnd(turn_end) = &event.data {
            reason = Some(turn_end.reason.clone());
        }
    }
    // The dsh reader walks `firstSeq..length` by offset and throws on a
    // hole; the equivalent integrity check over the seq-filtered slice.
    let expected = total.saturating_sub(first_seq);
    if selected != expected {
        return Err(format!(
            "headless summary cannot read the run slice: {selected} events read below captured length {total} from {first_seq}"
        ));
    }
    Ok(RunOutcome { text, reason })
}

/// The exit request event (the 退出轨 ruling; the host's watcher listens
/// for exactly this name — the fr crate owns the listening side, so the
/// name is pinned here and in the host's own face pin).
pub const EXIT_EVENT: &str = "headless/exit";

/// The settle loop's re-probe interval when its fence probes are false but
/// no bus event is due. The probes are cross-plugin reads; re-running them
/// in a tight loop pegs a core forever (the positive `idle` gate can stay
/// false across a status vocabulary change or a malformed reply), so a
/// false gate parks for this interval and re-probes.
const SETTLE_BACKOFF: std::time::Duration = std::time::Duration::from_millis(25);

/// The total budget one settlement-probe read retries a non-teardown
/// failure before the run reports it. The probe rides a live bus where the
/// loop itself is still being woken by events, so a transient busy reply
/// there is a hiccup, not a run failure; a persistent refusal still fails
/// the run once the budget runs out.
const SETTLE_PROBE_BUDGET: std::time::Duration = std::time::Duration::from_secs(2);

/// Requests the process exit through the exit event (the plugin-to-host
/// push face). A failed emit means the bus is already gone (the host is
/// tearing down or dead), so direct exit is the fail-closed fallback —
/// never a silent hang. When the process still runs (the bus died while
/// the host is alive, e.g. an unrelated slot's teardown broadcast), the
/// fallback asks the OS to flush stdout first: the JSON contract's last
/// `final` frame must reach the consumer before the process leaves
/// (foundation.md item 9 — the spec line "插件不直接退出进程" governs the
/// normal path; this arm only runs when the host exit channel is gone).
fn request_exit(deps: &RunnerDeps, code: u32) {
    let payload = serde_json::json!({ "code": code }).to_string();
    if deps.outbound.emit(EXIT_EVENT, payload.as_bytes()).is_err() {
        // Best-effort flush of the output faces before the raw exit: the
        // accumulated stdout (the final frame) must not be lost to the
        // exit. Errors are swallowed because there is no channel left to
        // report them through. A sticky stdout failure escalates the code
        // here too — the failed-emit arm is the exit owner when the bus is
        // gone, and "final 写失败必须影响退出码" holds on both exit paths
        // (gate finding incomplete-fix-exit-mapping).
        let _ = std::io::stdout().lock().flush();
        let escalated = stdout_failed_flag().load(Ordering::Acquire);
        if escalated {
            eprintln!(
                "fr: stdout write failed (the consumer closed the pipe); \
                 the run's final output was not delivered — exiting 74"
            );
            std::process::exit(74);
        }
        std::process::exit(code.cast_signed());
    }
}

/// The process-wide sticky stdout-failure flag (the shared `Arc` the
/// process-face sink holds and `request_exit`'s fallback consults).
fn stdout_failed_flag() -> &'static AtomicBool {
    static FLAG: AtomicBool = AtomicBool::new(false);
    &FLAG
}

/// Runs one startup row to completion: the runner-level task resolution,
/// the session resolution, the run interval, and the output faces.
/// Returns the process exit code, or the failure message the dsh `fail`
/// twin reports.
#[expect(
    clippy::too_many_lines,
    reason = "the body is the dsh run() flow one arm per face; splitting it would hide the dsh order"
)]
fn run_values<O: JsonSink + Clone, E: JsonSink>(
    deps: &RunnerDeps,
    values: &StartupValues,
    selection: &ModelSelection,
    read_stdin: impl FnOnce() -> Result<String, String>,
    io: &mut Faces<O, E>,
) -> Result<DriveEnd, String> {
    let Faces { out, err } = io;
    // The answer face for the default mode: cloned before the projection
    // can consume the stdout face, so both faces reach the same stream
    // (the capture sinks share the buffer; the stdio unit is stateless).
    let mut answer_face = out.clone();
    // A cordis-style overlay could set the row directly and bypass the
    // CLI trim check, so the same public setting must fail here rather
    // than become a blank identity.
    if values
        .session_id
        .as_ref()
        .is_some_and(|session_id| session_id.trim().is_empty())
    {
        return Err("headless-runner: sessionId must not be blank".to_owned());
    }
    let task = match values.task.as_deref() {
        // The bare `-` defers to stdin (the dsh run face); None is the
        // omitted argument.
        Some("-") | None => read_stdin()?,
        Some(task) => task.to_owned(),
    };
    if task.trim().is_empty() {
        return Err("a task is required, for example: fr headless \"run the tests\"".to_owned());
    }
    let cwd = match std::env::current_dir() {
        Ok(dir) => dir.to_string_lossy().into_owned(),
        Err(error) => return Err(format!("working directory resolve failed: {error}")),
    };
    let session_id = values
        .session_id
        .clone()
        .unwrap_or_else(|| format!("session-{}", uuid::Uuid::new_v4()));
    match &values.session_id {
        None => create_driver(deps, &session_id, &cwd, selection)?,
        Some(requested) => {
            if requested != &session_id {
                return Err("session identity resolution diverged".to_owned());
            }
            resolve_agent(deps, requested, selection, &cwd)?;
        }
    }
    // The first `whenIdle`: a fresh or resumed driver starts idle, so
    // this returns immediately (the dsh pre-followup await).
    let mut observer = Observer::default();
    let mut sinks = Sinks {
        projection: None,
        reasoning: None,
    };
    if !observer.wait_turn_cycle(deps, &session_id, false, &mut sinks, err) {
        return Ok(DriveEnd::Shutdown);
    }
    if values.session_id.is_some() {
        // The resume-time check read a snapshot; an overlay could still
        // have appended a preset selection between it and the interval
        // this run now owns, so re-read the log before submitting the
        // task (the dsh order).
        let recheck = observe(deps, &session_id)?;
        assert_adoptable(&recheck.header, &recheck.events, &session_id, &cwd)?;
    }
    let first_seq = read_total(deps, &session_id)?;
    // The JSON projection advances in log order from the run's first seq;
    // default mode projects nothing live (the final answer comes from the
    // summary).
    observer.next_seq = values.json.then_some(first_seq);
    if values.json {
        sinks.projection = Some(JsonProjection::new(out, &session_id, &cwd));
    } else {
        sinks.reasoning = Some(ReasoningStream::new());
    }
    // The run interval, with the reasoning stop as its twin finally.
    let activity: Result<Option<DriveEnd>, String> = (|| {
        let message = serde_json::json!({
            "sessionId": session_id,
            "message": {
                "role": "user",
                "id": uuid::Uuid::new_v4().to_string(),
                "content": [{ "type": "text", "text": task }],
                "source": { "kind": "user" },
            },
        });
        let payload = encode(&message, "followup")?;
        require(deps, agent::SERVICE_NAME, agent::METHOD_FOLLOWUP, &payload)?;
        let mut first = true;
        // The fence probes' positive-capability latches: once a probe
        // service answered anything, its transient errors hold the wait
        // instead of reading as "settled" (the closing-message race).
        let mut agent_query_present = false;
        let mut children_probe_present = false;
        loop {
            if !observer.wait_turn_cycle(deps, &session_id, first, &mut sinks, err) {
                return Ok(Some(DriveEnd::Shutdown));
            }
            first = false;
            // Child settlement can wake the parent before the child wait
            // observes it (dsh `subagents?.waitForChildren`): the loop
            // leaves only when no descendant is progressing and the
            // parent stayed idle with an unchanged seq.
            let Some(idle_seq) = read_total_or_shutdown(deps, &session_id)? else {
                return Ok(Some(DriveEnd::Shutdown));
            };
            let unchanged = if !children_progressing(deps, &session_id, &mut children_probe_present)
                && observer.status == Some(AgentStatus::Idle)
                && agent_settled(deps, &session_id, &mut agent_query_present)
            {
                let Some(total) = read_total_or_shutdown(deps, &session_id)? else {
                    return Ok(Some(DriveEnd::Shutdown));
                };
                total == idle_seq
            } else {
                // The probes said "not settled" but no bus event is due:
                // park briefly so a persistent false gate re-probes at the
                // backoff rate instead of spinning the thread. A delivery
                // is absorbed (never dropped), a closed bus returns `None`
                // (the teardown quiet return).
                match deps.bus.pop_wait_timeout(SETTLE_BACKOFF) {
                    Some(event) => observer.absorb(event, &session_id, &mut sinks, err),
                    None if deps.bus.is_closed() => return Ok(Some(DriveEnd::Shutdown)),
                    None => {}
                }
                false
            };
            if unchanged {
                break;
            }
        }
        Ok(None)
    })();
    // The inner finally: terminate an unterminated reasoning line.
    if let Some(reasoning) = sinks.reasoning.as_mut() {
        reasoning.close(err);
    }
    if activity? == Some(DriveEnd::Shutdown) {
        return Ok(DriveEnd::Shutdown);
    }
    let collected = flush_and_collect(deps, &mut observer, &mut sinks, err, &session_id, first_seq);
    let result = match collected {
        Ok(None) => Ok(DriveEnd::Shutdown),
        Ok(Some(outcome)) => {
            // Take the projection out so the answer write and the
            // terminal frame share the stdout face without overlapping
            // borrows; the json arm disposes before the drop.
            let projection = sinks.projection.take();
            if values.json {
                let Some(mut projection) = projection else {
                    return Err("the json projection is not installed".to_owned());
                };
                projection.finish(&outcome.text);
                projection.dispose();
            } else {
                JsonSink::write(&mut answer_face, &(outcome.text.clone() + "\n"));
            }
            if let Some(TurnEndReason::Known(TurnEndReasonKind::Error { error })) = &outcome.reason
            {
                JsonSink::write(err, &format!("fr: {}: {}\n", error.code, error.message));
            }
            let code = match &outcome.reason {
                Some(TurnEndReason::Known(TurnEndReasonKind::Completed)) => 0,
                _ => 1,
            };
            Ok(DriveEnd::Code(code))
        }
        Err(message) => Err(message),
    };
    // The outer finally (the throw paths): the projection stops observing.
    if let Some(mut projection) = sinks.projection.take() {
        projection.dispose();
    }
    result
}

/// A collection-step failure after the turn settled is the dsh quiet
/// return when the composition is tearing down; with the bus live it is a
/// real failure.
///
/// A quiet swallow must stay observable: the bus closes on ANY teardown
/// (including an unrelated slot's failure), so a genuine persistence
/// error — session not in the store, disk full, corrupt log — arriving in
/// that window would otherwise vanish with a host-mapped exit code and
/// the operator could not tell "clean shutdown" from "data loss"
/// (foundation.md item 10). The swallowed message goes to stderr as one
/// line; the exit path stays the host's.
fn shutdown_or_error<E: JsonSink>(
    deps: &RunnerDeps,
    err: &mut E,
    message: String,
) -> Result<Option<RunOutcome>, String> {
    if is_teardown_failure(deps, &message) {
        // A benign teardown failure (provider gone / activation tearing
        // down — the routine Ctrl-C interrupt shape) stays silent: every
        // interrupted run would otherwise log a data-loss-shaped line
        // (gate finding error-reporting-noise). Any OTHER message swallowed
        // in the window — the real persistence failure item 10 targets —
        // leaves the stderr trace the operator needs.
        let benign = message.contains("provider_gone") || message.contains("tearing down");
        if !benign {
            err.write(&format!("fr: swallowed during teardown: {message}\n"));
        }
        Ok(None)
    } else {
        Err(message)
    }
}

/// One settlement-probe log read, routed like [`shutdown_or_error`]: a
/// require failure during teardown is the quiet shutdown rather than a
/// failed run. The settle loop used to propagate with `?`, so a require
/// that failed inside the exit window turned a supervisor's stop request
/// into `fr: <message>` plus exit 1 racing the host's mapped exit code.
///
/// A failure that is NOT teardown is retried at the settle backoff rate
/// until [`SETTLE_PROBE_BUDGET`] runs out. The probe is a cross-plugin
/// `require` issued from the settle loop, where the bus is demonstrably
/// live (the loop's own `pop_wait_timeout` keeps answering) — a single busy
/// or transiently failing reply there used to propagate, turning an already
/// completed turn into "run failed" and dropping the final frame. Only a
/// failure that persists past the budget is a real run failure.
fn read_total_or_shutdown(deps: &RunnerDeps, session_id: &str) -> Result<Option<u64>, String> {
    let deadline = std::time::Instant::now() + SETTLE_PROBE_BUDGET;
    loop {
        match read_total(deps, session_id) {
            Ok(total) => return Ok(Some(total)),
            Err(message) if is_teardown_failure(deps, &message) => return Ok(None),
            Err(message) => {
                if std::time::Instant::now() >= deadline {
                    return Err(message);
                }
                // A delivery is absorbed (never dropped): the wakeup that
                // ends the backoff belongs to the observer, so this probe
                // takes a plain sleep and re-reads.
                std::thread::sleep(SETTLE_BACKOFF);
            }
        }
    }
}

/// Whether a require failure happened inside the host's teardown window.
///
/// The bus's own closed flag is not enough: during retire the kernel
/// uninstalls consumed services (failing their requires with the
/// `provider_gone` wire pair, "activation is tearing down") before the
/// headless shell calls `bus.close()`, so a read failing in that interval
/// still reads as a live-bus error. Both signals count as teardown — the
/// closed bus, or the kernel's own teardown detail.
fn is_teardown_failure(deps: &RunnerDeps, message: &str) -> bool {
    deps.bus.is_closed() || message.contains("provider_gone") || message.contains("tearing down")
}

/// The post-quiescence collection face: durability, the ordered projection
/// replay, the uncured-failure throw, and the summary. The answer output
/// and the sink disposal stay with the caller (the dsh face order: finish,
/// then the error line, then the outer finally).
fn flush_and_collect<O: JsonSink, E: JsonSink>(
    deps: &RunnerDeps,
    observer: &mut Observer,
    sinks: &mut Sinks<'_, O>,
    err: &mut E,
    session_id: &str,
    first_seq: u64,
) -> Result<Option<RunOutcome>, String> {
    let payload = encode(&serde_json::json!({ "id": session_id }), "flush")?;
    if let Err(message) = require(
        deps,
        persistence::SERVICE_NAME,
        persistence::METHOD_SESSION_FLUSH,
        &payload,
    ) {
        return shutdown_or_error(deps, err, message);
    }
    // The durable log is the authoritative completion source. The
    // session/event pump is advisory (order, duplication, and loss are all
    // tolerated), so the runner reads the run slice itself instead of
    // waiting for the pump. `from` keeps the read proportional to the run
    // (a full-log read can exceed the reply ceiling on long sessions); the
    // reply still carries the authoritative `total`.
    let payload = encode(
        &serde_json::json!({ "id": session_id, "from": first_seq }),
        "log read",
    )?;
    let reply = match require(
        deps,
        persistence::SERVICE_NAME,
        persistence::METHOD_SESSION_READ,
        &payload,
    ) {
        Ok(reply) => reply,
        Err(message) => return shutdown_or_error(deps, err, message),
    };
    let (events, total) = decode_read(&reply)?;
    // The log is ordered and authoritative: project every event the live
    // lane did not (filling mid-slice gaps), and apply the failure cure
    // regardless of the order the bus delivered the failure and terminal.
    for event in &events {
        let seq = event.seq.get();
        if event.event_type() == "turn/end"
            && let Some((_, at_offset)) = observer.failure
            && seq >= at_offset
        {
            observer.failure = None;
        }
        if let Some(next) = observer.next_seq
            && seq >= next
        {
            project_event(event, sinks);
            observer.next_seq = Some(seq.saturating_add(1));
        }
    }
    observer.pending.clear();
    // An uncured boundary failure ends the run with that failure (the
    // dsh `throw failure.error`; the fail face reports the message).
    if let Some((error, _)) = &observer.failure {
        return Err(error.message.clone());
    }
    summarize(&events, first_seq, total).map(Some)
}

/// The process face: parse the startup row, read stdin when asked, run,
/// and request the exit. This is the runner thread's body (the stdio
/// faces); tests drive the same shape with capture faces.
pub fn run<O: JsonSink + Clone, E: JsonSink>(
    argv: &[String],
    deps: &RunnerDeps,
    tty: bool,
    io: &mut Faces<O, E>,
    read_stdin: impl FnOnce() -> Result<String, String>,
) {
    let outcome = parse(argv, tty);
    match outcome {
        StartupOutcome::Help => {
            JsonSink::write(&mut io.out, HEADLESS_HELP);
            request_exit(deps, 0);
        }
        StartupOutcome::Usage(usage) => {
            // The two faces diverge, exactly as dsh splits them
            // (`packages/bundle/headless/src/startup.ts:82-94`): the
            // `--json` event carries the message with commander's
            // `error: ` prefix stripped (it matches the runner's runtime
            // errors, which carry no prefix) and the JSON contract keeps
            // stderr to `fr:` diagnostics, so nothing is written there.
            // The plain mode keeps the prefixed line on stderr.
            if usage.json_requested {
                let line = bound_json_line(
                    &serde_json::json!({
                        "type": "error",
                        "message": usage.message.strip_prefix("error: ").unwrap_or(&usage.message),
                    }),
                    crate::json_stream::MAX_STRING_BYTES,
                    crate::json_stream::MAX_EVENT_BYTES,
                );
                JsonSink::write(&mut io.out, &format!("{line}\n"));
            } else {
                JsonSink::write(&mut io.err, &format!("{}\n", usage.message));
            }
            request_exit(deps, 1);
        }
        StartupOutcome::Values(values) => {
            let result = match ModelSelection::read(deps) {
                Ok(selection) => run_values(deps, &values, &selection, read_stdin, io),
                Err(message) => Err(message),
            };
            match result {
                // The composition tore down under the runner: the dsh
                // quiet return (no output faces, no exit request — the
                // teardown owns the process from here).
                Ok(DriveEnd::Shutdown) => {}
                Ok(DriveEnd::Code(code)) => request_exit(deps, code),
                Err(message) => {
                    if values.json {
                        let line = bound_json_line(
                            &serde_json::json!({ "type": "error", "message": message }),
                            crate::json_stream::MAX_STRING_BYTES,
                            crate::json_stream::MAX_EVENT_BYTES,
                        );
                        JsonSink::write(&mut io.out, &format!("{line}\n"));
                    }
                    JsonSink::write(&mut io.err, &format!("fr: {message}\n"));
                    request_exit(deps, 1);
                }
            }
        }
    }
}

/// The stdio entry the runner thread calls.
pub fn run_stdio(argv: &[String], deps: &RunnerDeps) {
    let read_stdin = || -> Result<String, String> {
        let mut text = String::new();
        std::io::stdin()
            .read_to_string(&mut text)
            .map_err(|error| format!("stdin read failed: {error}"))?;
        Ok(text)
    };
    let mut io = Faces {
        out: StdoutSink {
            failed: stdout_failed_flag(),
        },
        err: StderrSink,
    };
    // `run`'s parameter is named `stdin_is_tty`: it gates the dsh rule
    // "no TASK and stdin is a TTY -> usage error". Negating this probe
    // inverted the whole rule, so piped tasks were refused and a real TTY
    // hung on the stdin read.
    run(
        argv,
        deps,
        std::io::stdin().is_terminal(),
        &mut io,
        read_stdin,
    );
    // A stdout write failure (the consumer closed the pipe) escalates the
    // exit past the exit request, with a stderr line so the unmapped code
    // is diagnosable (foundation.md item 11; gate findings
    // contract-violation-direct-exit / missing-escalation-diagnostic).
    // The escalation fires ONLY when the run's own exit request went
    // through (the bus is alive): when the bus is gone the failed-emit
    // fallback owns the exit and consults the same flag, so both paths
    // honor "final 写失败必须影响退出码" without preempting the host's
    // bounded shutdown mid-flight.
    if stdout_failed_flag().load(Ordering::Acquire) {
        eprintln!(
            "fr: stdout write failed (the consumer closed the pipe); \
             the run's final output was not delivered — exiting 74"
        );
        std::process::exit(74);
    }
}

/// Decodes one `agent/status` payload (`{"sessionId","status"}`).
///
/// # Errors
///
/// Returns the decode refusal for a malformed payload.
pub fn decode_status(payload: &[u8]) -> Result<BusEvent, String> {
    #[derive(serde::Deserialize)]
    #[serde(rename_all = "camelCase")]
    struct Reply {
        session_id: String,
        status: AgentStatus,
    }
    let reply: Reply =
        serde_json::from_slice(payload).map_err(|error| format!("status decode: {error}"))?;
    Ok(BusEvent::Status {
        session_id: reply.session_id,
        status: reply.status,
    })
}

/// Decodes one `agent/error` payload (the Q4B `{sessionId,turn,step,error,seq}`;
/// the runner consumes the identity, the offset, and the facts).
///
/// # Errors
///
/// Returns the decode refusal for a malformed payload.
pub fn decode_failure(payload: &[u8]) -> Result<BusEvent, String> {
    #[derive(serde::Deserialize)]
    #[serde(rename_all = "camelCase")]
    struct Reply {
        session_id: String,
        seq: u64,
        error: Failure,
    }
    let reply: Reply =
        serde_json::from_slice(payload).map_err(|error| format!("error decode: {error}"))?;
    Ok(BusEvent::Failure {
        session_id: reply.session_id,
        seq: reply.seq,
        error: reply.error,
    })
}

/// Decodes one `agent/assistant-stream` bus batch
/// (`{"sessionId","frames":[...]}`).
///
/// # Errors
///
/// Returns the decode refusal for a malformed payload.
pub fn decode_frames(payload: &[u8]) -> Result<BusEvent, String> {
    #[derive(serde::Deserialize)]
    #[serde(rename_all = "camelCase")]
    struct Reply {
        session_id: String,
        frames: Vec<AssistantStreamFrame>,
    }
    let reply: Reply =
        serde_json::from_slice(payload).map_err(|error| format!("frames decode: {error}"))?;
    Ok(BusEvent::Frames {
        session_id: reply.session_id,
        frames: reply.frames,
    })
}

/// Decodes one `session/event` pump record (`{"sessionId","event"}`).
///
/// # Errors
///
/// Returns the decode refusal for a malformed payload.
pub fn decode_session_event(payload: &[u8]) -> Result<BusEvent, String> {
    #[derive(serde::Deserialize)]
    #[serde(rename_all = "camelCase")]
    struct Reply {
        session_id: String,
        event: SessionEvent,
    }
    let reply: Reply = serde_json::from_slice(payload)
        .map_err(|error| format!("session event decode: {error}"))?;
    Ok(BusEvent::SessionEvent {
        session_id: reply.session_id,
        event: Box::new(reply.event),
    })
}

#[cfg(test)]
mod tests {
    use super::{
        AgentStatus, BusEvent, DriveEnd, Faces, ModelSelection, Observer, RunnerBus, RunnerDeps,
        SETTLE_PROBE_BUDGET, Sinks, agent_settled, children_progressing, decode_failure,
        decode_frames, decode_session_event, decode_status, parse, read_total_or_shutdown, run,
        run_values, shutdown_or_error, splice_is_canceled, summarize,
    };
    use crate::json_stream::JsonSink;
    use crate::startup::{StartupOutcome, StartupValues};
    use fr_agent_loop::outbound::Outbound;
    use fr_wire::event::{SessionEvent, SessionHeader, TurnEndReasonKind};
    use fr_wire::services::{
        agent, agent_default_model, session_persistence as persistence, session_query, subagents,
    };
    use std::collections::HashMap;
    use std::sync::atomic::Ordering;
    use std::sync::{Arc, Mutex};

    /// The scripted host: `(service, method)` handlers plus the recorded
    /// emits (the fake `HostExports` the runner's vtable calls land on).
    type Script = Box<dyn Fn(&[u8]) -> Result<Vec<u8>, String> + Send>;
    type ScriptTable = Mutex<HashMap<(String, u32), Script>>;

    struct ScriptedHost {
        handlers: ScriptTable,
        emits: Mutex<Vec<(String, Vec<u8>)>>,
    }

    impl ScriptedHost {
        fn new() -> Self {
            Self {
                handlers: Mutex::new(HashMap::new()),
                emits: Mutex::new(Vec::new()),
            }
        }

        fn on(
            &self,
            service: &str,
            method: u32,
            handler: impl Fn(&[u8]) -> Result<Vec<u8>, String> + Send + 'static,
        ) {
            self.handlers
                .lock()
                .expect("handlers lock")
                .insert((service.to_owned(), method), Box::new(handler));
        }

        fn emitted(&self) -> Vec<(String, serde_json::Value)> {
            self.emits
                .lock()
                .expect("emits lock")
                .iter()
                .map(|(name, payload)| {
                    let payload =
                        serde_json::from_slice(payload).unwrap_or(serde_json::Value::Null);
                    (name.clone(), payload)
                })
                .collect()
        }
    }

    #[expect(
        clippy::significant_drop_tightening,
        reason = "the scripted handler runs against the table's own lock; the table is static within one test case"
    )]
    unsafe extern "C" fn scripted_require(
        host: *mut std::ffi::c_void,
        service: *const u8,
        service_len: usize,
        method: u32,
        in_data: *const u8,
        in_len: usize,
        out: *mut u8,
        cap: usize,
        out_len: *mut usize,
    ) -> i32 {
        // SAFETY: the host handle is the `ScriptedHost` the test installed
        // in the vtable; the raw pointer stays valid for the whole case.
        let host = unsafe { &*(host.cast::<ScriptedHost>()) };
        // SAFETY: the vtable contract passes valid slices for their lengths.
        let service = unsafe { std::slice::from_raw_parts(service, service_len) };
        let service = String::from_utf8_lossy(service).to_string();
        let payload: &[u8] = if in_len == 0 {
            &[]
        } else {
            // SAFETY: the vtable contract passes `in_len` readable bytes
            // at `in_data` (null/0 pairs with the empty slice).
            unsafe { std::slice::from_raw_parts(in_data, in_len) }
        };
        let handlers = host.handlers.lock().expect("handlers lock");
        let Some(handler) = handlers
            .get(&(service.clone(), method))
            .map(|handler| handler.as_ref())
        else {
            let detail = format!("unscripted call {service}/{method}");
            // SAFETY: host buffer contract.
            let _ = unsafe { dougong_abi::write_out(detail.as_bytes(), out, cap, out_len) };
            return dougong_abi::STATUS_FAILED;
        };
        match handler(payload) {
            Ok(reply) => {
                // SAFETY: host buffer contract.
                if unsafe { dougong_abi::write_out(&reply, out, cap, out_len) } {
                    dougong_abi::STATUS_OK
                } else {
                    dougong_abi::STATUS_CAPACITY
                }
            }
            Err(text) => {
                let body = serde_json::json!({ "error": text }).to_string();
                // SAFETY: host buffer contract.
                let _ = unsafe { dougong_abi::write_out(body.as_bytes(), out, cap, out_len) };
                dougong_abi::STATUS_FAILED
            }
        }
    }

    unsafe extern "C" fn scripted_emit(
        host: *mut std::ffi::c_void,
        event: *const u8,
        event_len: usize,
        payload: *const u8,
        payload_len: usize,
    ) -> i32 {
        // SAFETY: the host handle is the `ScriptedHost` the test installed
        // in the vtable.
        let host = unsafe { &*(host.cast::<ScriptedHost>()) };
        // SAFETY: the vtable contract passes a valid event slice.
        let event = unsafe { std::slice::from_raw_parts(event, event_len) }.to_vec();
        // SAFETY: the vtable contract passes a valid payload slice.
        let payload = unsafe { std::slice::from_raw_parts(payload, payload_len) }.to_vec();
        host.emits
            .lock()
            .expect("emits lock")
            .push((String::from_utf8_lossy(&event).to_string(), payload));
        dougong_abi::STATUS_OK
    }

    unsafe extern "C" fn quiet_grant(
        _host: *mut std::ffi::c_void,
        _target: *const u8,
        _target_len: usize,
        _granted: *const u8,
        _granted_len: usize,
    ) -> i32 {
        dougong_abi::STATUS_OK
    }

    unsafe extern "C" fn noop_dispatch(
        _host: *mut std::ffi::c_void,
        _event: *const u8,
        _event_len: usize,
        _mode: u32,
        _payload: *const u8,
        _payload_len: usize,
        _out: *mut u8,
        _cap: usize,
        _out_len: *mut usize,
    ) -> i32 {
        dougong_abi::STATUS_FAILED
    }

    /// The runner faces over one scripted host plus its bus.
    fn rig(host: &Arc<ScriptedHost>) -> (RunnerDeps, Arc<RunnerBus>) {
        let bus = Arc::new(RunnerBus::new());
        let outbound = Outbound::new(dougong_abi::HostExports {
            grant: quiet_grant,
            dispatch: noop_dispatch,
            // SAFETY: the raw pointer rides the vtable only; the test
            // holds the owning `Arc` for the whole case.
            host_handle: Arc::as_ptr(host).cast_mut().cast::<std::ffi::c_void>(),
            require: scripted_require,
            emit: scripted_emit,
            realm_spawn: fr_wire::vtable::realm_stubs::spawn,
            realm_retire: fr_wire::vtable::realm_stubs::retire,
            realm_require: fr_wire::vtable::realm_stubs::require,
            ..fr_wire::vtable::inert_host_exports()
        });
        (
            RunnerDeps {
                outbound,
                bus: Arc::clone(&bus),
            },
            bus,
        )
    }

    /// The cancel-splice fixture the pending-flag test absorbs.
    fn fixture_event() -> SessionEvent {
        event(
            1,
            "agent/inbox/spliced",
            &serde_json::json!({
                "target": "next-turn",
                "start": 0,
                "removedCount": 1,
                "inserted": [],
                "outcome": "canceled"
            }),
        )
    }

    /// One durable event decoded from its full wire envelope.
    fn event(seq: u64, kind: &str, data: &serde_json::Value) -> SessionEvent {
        serde_json::from_value(serde_json::json!({
            "type": kind,
            "seq": seq,
            "time": 0,
            "data": data,
        }))
        .expect("fixture event")
    }

    fn header_with_cwd(cwd: Option<&str>) -> SessionHeader {
        serde_json::from_value(serde_json::json!({
            "version": 4,
            "id": "session-fixture",
            "createdAt": 0,
            "cwd": cwd,
            "isSeeded": false,
            "delegationDepth": 0,
        }))
        .expect("fixture header")
    }

    /// The capture faces over shared buffers.
    fn capture_faces() -> Faces<CaptureSink, CaptureSink> {
        Faces {
            out: CaptureSink::default(),
            err: CaptureSink::default(),
        }
    }

    /// A string-capturing sink whose clones share one buffer.
    #[derive(Clone, Default, Debug)]
    struct CaptureSink(Arc<Mutex<String>>);

    impl JsonSink for CaptureSink {
        fn write(&mut self, chunk: &str) {
            self.0.lock().expect("capture lock").push_str(chunk);
        }
    }

    fn captured(sink: &CaptureSink) -> String {
        sink.0.lock().expect("capture lock").clone()
    }

    fn values_of(argv: &[String]) -> StartupValues {
        match crate::startup::parse(argv, true) {
            crate::startup::StartupOutcome::Values(values) => values,
            other => panic!("expected values, got {other:?}"),
        }
    }

    fn current_cwd() -> String {
        std::env::current_dir()
            .expect("test cwd")
            .to_string_lossy()
            .into_owned()
    }

    const SESSION: &str = "session-fixture";

    /// The followup arm's body: the claim, the durable slice (with the
    /// optional boundary failure and its cure), then the idle commit.
    fn followup_arm(
        bus: &RunnerBus,
        events: &Mutex<Vec<SessionEvent>>,
        payload: &[u8],
        failure: Option<&(u64, String, String)>,
        terminal: bool,
        expected_task: &str,
    ) -> Result<Vec<u8>, String> {
        let request: serde_json::Value =
            serde_json::from_slice(payload).map_err(|error| format!("decode: {error}"))?;
        assert_eq!(
            request["message"]["content"][0]["text"].as_str(),
            Some(expected_task),
            "the followup carries the task text"
        );
        // The created identity is the runner's own fresh uuid (the dsh
        // no-id path), so the turn rides the payload's session id.
        let session_id = request["sessionId"]
            .as_str()
            .ok_or("no sessionId")?
            .to_owned();
        // The turn runs: the claim, the durable slice, then idle.
        bus.push(BusEvent::Status {
            session_id: session_id.clone(),
            status: fr_agent_loop::phase::AgentStatus::Running,
        });
        let mut slice = vec![
            event(0, "turn/start", &serde_json::json!({ "turn": 1 })),
            event(
                1,
                "user/message",
                &serde_json::json!({
                    "turn": 1,
                    "message": {
                        "role": "user",
                        "id": "u1",
                        "content": [{ "type": "text", "text": "run the tests" }],
                        "source": { "kind": "user" },
                    },
                }),
            ),
            event(
                2,
                "assistant/message",
                &serde_json::json!({
                    "turn": 1,
                    "step": 1,
                    "message": {
                        "role": "assistant",
                        "id": "a1",
                        "content": [{ "type": "text", "text": "all green" }],
                        "source": { "kind": "model", "provider": "p", "model": "m" },
                    },
                    "stream": [],
                }),
            ),
        ];
        // A contained boundary failure leaves the turn terminal-less (the
        // dsh tracker's uncured shape); a healthy run commits its
        // terminal, which also cures any earlier failure at or past it.
        if terminal {
            slice.push(event(
                3,
                "turn/end",
                &serde_json::json!({
                    "turn": 1,
                    "reason": { "kind": "completed" },
                }),
            ));
        }
        *events.lock().expect("events lock") = slice.clone();
        // The bus order mirrors the live turn: the slice up to the
        // failure boundary, the boundary error, then the terminal (the
        // cure), then the idle commit.
        let pre_terminal = if failure.is_some() && terminal {
            3
        } else {
            slice.len()
        };
        for item in &slice[..pre_terminal] {
            bus.push(BusEvent::SessionEvent {
                session_id: session_id.clone(),
                event: Box::new(item.clone()),
            });
        }
        if let Some((seq, code, message)) = failure {
            bus.push(
                decode_failure(
                    &serde_json::to_vec(&serde_json::json!({
                        "sessionId": session_id,
                        "turn": 1,
                        "step": 1,
                        "error": { "message": message, "code": code },
                        "seq": seq,
                    }))
                    .expect("error payload"),
                )
                .expect("decode"),
            );
        }
        for item in &slice[pre_terminal..] {
            bus.push(BusEvent::SessionEvent {
                session_id: session_id.clone(),
                event: Box::new(item.clone()),
            });
        }
        bus.push(BusEvent::Status {
            session_id,
            status: fr_agent_loop::phase::AgentStatus::Idle,
        });
        Ok(serde_json::to_vec(&serde_json::json!({ "queued": true })).expect("reply"))
    }

    /// Installs the default-model read script (the `agent-default-model`
    /// face the create/resume arms read before touching the agent).
    fn script_default_model(host: &ScriptedHost) {
        host.on(
            agent_default_model::SERVICE_NAME,
            agent_default_model::METHOD_CURRENT_SELECTION,
            |_payload| {
                Ok(serde_json::to_vec(&serde_json::json!({
                    "provider": "deepseek-official",
                    "model": "deepseek-flash",
                }))
                .expect("reply"))
            },
        );
    }

    /// Installs the happy-path lifecycle script: CREATE echoes the id,
    /// FOLLOWUP runs the turn (status flips + the four durable events),
    /// FLUSH participates, READ serves the live log length.
    fn script_happy_turn(
        host: &ScriptedHost,
        bus: &Arc<RunnerBus>,
        events: &Arc<Mutex<Vec<SessionEvent>>>,
        failure: Option<(u64, &str, &str)>,
        terminal: bool,
    ) {
        host.on(agent::SERVICE_NAME, agent::METHOD_CREATE, |payload| {
            let request: serde_json::Value =
                serde_json::from_slice(payload).map_err(|error| format!("decode: {error}"))?;
            let id = request
                .get("sessionId")
                .and_then(serde_json::Value::as_str)
                .ok_or("no sessionId")?
                .to_owned();
            Ok(serde_json::to_vec(&serde_json::json!({ "sessionId": id })).expect("reply"))
        });
        let followup_bus = Arc::clone(bus);
        let followup_events = Arc::clone(events);
        let failure =
            failure.map(|(seq, code, message)| (seq, code.to_owned(), message.to_owned()));
        host.on(
            agent::SERVICE_NAME,
            agent::METHOD_FOLLOWUP,
            move |payload| {
                followup_arm(
                    &followup_bus,
                    &followup_events,
                    payload,
                    failure.as_ref(),
                    terminal,
                    "run the tests",
                )
            },
        );
        host.on(
            persistence::SERVICE_NAME,
            persistence::METHOD_SESSION_FLUSH,
            |_| Ok(br#"{"participated": true}"#.to_vec()),
        );
        let read_events = Arc::clone(events);
        host.on(
            persistence::SERVICE_NAME,
            persistence::METHOD_SESSION_READ,
            move |_| {
                let (items, total) = {
                    let events = read_events.lock().expect("events lock");
                    let items: Vec<serde_json::Value> = events
                        .iter()
                        .map(|event| serde_json::to_value(event).expect("event encode"))
                        .collect();
                    (items, events.len())
                };
                Ok(serde_json::to_vec(&serde_json::json!({
                    "events": items,
                    "total": total,
                    "header": header_with_cwd(Some("cwd")),
                    "inheritedEventCount": 0,
                }))
                .expect("read reply"))
            },
        );
    }

    fn empty_observation_script(host: &ScriptedHost, live: bool) {
        host.on(agent::SERVICE_NAME, agent::METHOD_LIVE, move |_| {
            Ok(serde_json::to_vec(&serde_json::json!({ "live": live })).expect("reply"))
        });
        host.on(
            session_query::SERVICE_NAME,
            session_query::METHOD_DESCRIBE,
            |_| Ok(br"{}".to_vec()),
        );
        host.on(
            persistence::SERVICE_NAME,
            persistence::METHOD_DESCRIBE,
            |_| Ok(br"{}".to_vec()),
        );
        host.on(
            session_query::SERVICE_NAME,
            session_query::METHOD_OBSERVE,
            |_| {
                Ok(serde_json::to_vec(&serde_json::json!({
                    "source": "live",
                    "header": header_with_cwd(Some(&current_cwd())),
                    "inheritedEventCount": 0,
                    "events": [],
                }))
                .expect("observe reply"))
            },
        );
    }

    #[test]
    fn create_path_drives_to_completion_and_prints_the_answer() {
        let host = Arc::new(ScriptedHost::new());
        let (deps, bus) = rig(&host);
        let events = Arc::new(Mutex::new(Vec::new()));
        script_happy_turn(&host, &bus, &events, None, true);
        script_default_model(&host);
        let values = values_of(&["run the tests".to_owned()]);
        let selection = ModelSelection::read(&deps).expect("the default model reads");
        let mut io = capture_faces();
        let code = run_values(&deps, &values, &selection, || Ok(String::new()), &mut io)
            .expect("the run completes");
        assert_eq!(code, DriveEnd::Code(0), "completed exits zero");
        assert_eq!(captured(&io.out), "all green\n");
        assert_eq!(captured(&io.err), "");
    }

    #[test]
    fn json_mode_projects_the_frames_and_the_final_answer() {
        let host = Arc::new(ScriptedHost::new());
        let (deps, bus) = rig(&host);
        let events = Arc::new(Mutex::new(Vec::new()));
        script_happy_turn(&host, &bus, &events, None, true);
        let values = values_of(&["--json".to_owned(), "run the tests".to_owned()]);
        assert!(values.json);
        let selection = ModelSelection::default();
        let mut io = capture_faces();
        let code = run_values(&deps, &values, &selection, || Ok(String::new()), &mut io)
            .expect("the run completes");
        assert_eq!(code, DriveEnd::Code(0));
        let stream = captured(&io.out);
        let lines: Vec<serde_json::Value> = stream
            .lines()
            .map(|line| serde_json::from_str(line).expect("json line"))
            .collect();
        assert_eq!(
            lines.first().expect("frames")["type"],
            "session",
            "the opening frame"
        );
        let opened = lines.first().expect("frames")["sessionId"]
            .as_str()
            .expect("session id");
        assert!(
            opened.starts_with("session-"),
            "the fresh identity: {opened}"
        );
        let texts: Vec<&str> = lines
            .iter()
            .filter(|frame| frame["type"] == "text")
            .map(|frame| frame["text"].as_str().expect("text"))
            .collect();
        assert_eq!(texts, ["all green"], "the committed text projects once");
        assert_eq!(lines.last().expect("frames")["type"], "final");
        assert_eq!(lines.last().expect("frames")["text"], "all green");
    }

    #[test]
    fn reasoning_streams_to_stderr_in_default_mode() {
        let host = Arc::new(ScriptedHost::new());
        let (deps, bus) = rig(&host);
        let events = Arc::new(Mutex::new(Vec::new()));
        script_happy_turn(&host, &bus, &events, None, true);
        // One reasoning burst rides the bus ahead of the turn slice: the
        // followup handler pushes the frames, then runs the shared arm.
        let reasoning_bus = Arc::clone(&bus);
        let events_for_frames = Arc::clone(&events);
        host.on(
            agent::SERVICE_NAME,
            agent::METHOD_FOLLOWUP,
            move |payload| {
                // The frames name the session the followup targets: the
                // fresh-uuid path mints the id at run time, so the fixture
                // reads it back rather than assuming one.
                let session_id = serde_json::from_slice::<serde_json::Value>(payload)
                    .ok()
                    .and_then(|request| {
                        request
                            .get("sessionId")
                            .and_then(serde_json::Value::as_str)
                            .map(str::to_owned)
                    })
                    .expect("the followup names its session");
                let frames = decode_frames(
                    &serde_json::to_vec(&serde_json::json!({ "sessionId": session_id, "frames": [
                    { "type": "chunk", "attemptId": "att-1", "revision": 1, "index": 0, "time": 0,
                      "chunk": { "type": "reasoning-delta", "index": 0, "text": "thinking" } },
                ] }))
                    .expect("frames payload"),
                )
                .expect("decode");
                reasoning_bus.push(frames);
                followup_arm(
                    &reasoning_bus,
                    &events_for_frames,
                    payload,
                    None,
                    true,
                    "run the tests",
                )
            },
        );
        let values = values_of(&["run the tests".to_owned()]);
        let mut io = capture_faces();
        let code = run_values(
            &deps,
            &values,
            &ModelSelection::default(),
            || Ok(String::new()),
            &mut io,
        )
        .expect("the run completes");
        assert_eq!(code, DriveEnd::Code(0));
        assert!(captured(&io.err).starts_with("fr: reasoning:\n"));
        assert!(captured(&io.err).contains("thinking"));
    }

    /// A batch naming another session never reaches this run's reasoning
    /// feed: one process may host an in-process subagent child whose
    /// deltas would otherwise print beside the observed session's.
    #[test]
    fn foreign_session_frames_never_reach_this_runs_reasoning_feed() {
        let host = Arc::new(ScriptedHost::new());
        let (deps, bus) = rig(&host);
        let events = Arc::new(Mutex::new(Vec::new()));
        script_happy_turn(&host, &bus, &events, None, true);
        let reasoning_bus = Arc::clone(&bus);
        let events_for_frames = Arc::clone(&events);
        host.on(
            agent::SERVICE_NAME,
            agent::METHOD_FOLLOWUP,
            move |payload| {
                let frames = decode_frames(
                    &serde_json::to_vec(&serde_json::json!({ "sessionId": "child", "frames": [
                        { "type": "chunk", "attemptId": "child:1", "revision": 1, "index": 0, "time": 0,
                          "chunk": { "type": "reasoning-delta", "index": 0, "text": "child thinking" } },
                    ] }))
                    .expect("frames payload"),
                )
                .expect("decode");
                reasoning_bus.push(frames);
                followup_arm(
                    &reasoning_bus,
                    &events_for_frames,
                    payload,
                    None,
                    true,
                    "run the tests",
                )
            },
        );
        let values = values_of(&["run the tests".to_owned()]);
        let mut io = capture_faces();
        let code = run_values(
            &deps,
            &values,
            &ModelSelection::default(),
            || Ok(String::new()),
            &mut io,
        )
        .expect("the run completes");
        assert_eq!(code, DriveEnd::Code(0));
        assert!(
            !captured(&io.err).contains("child thinking"),
            "a foreign session's reasoning never prints: {}",
            captured(&io.err)
        );
    }

    #[test]
    fn uncured_agent_error_fails_the_run() {
        let host = Arc::new(ScriptedHost::new());
        let (deps, bus) = rig(&host);
        let events = Arc::new(Mutex::new(Vec::new()));
        // The failure at seq 2 with no terminal at or past it.
        script_happy_turn(
            &host,
            &bus,
            &events,
            Some((2, "boom-code", "the model exploded")),
            false,
        );
        let mut io = capture_faces();
        // Through the run() face so the fail output and the exit request
        // pin together (the dsh `fail` twin).
        run(&["run the tests".to_owned()], &deps, true, &mut io, || {
            Ok(String::new())
        });
        assert_eq!(captured(&io.out), "", "no answer text prints");
        assert_eq!(captured(&io.err), "fr: the model exploded\n");
        let exits: Vec<u32> = host
            .emitted()
            .iter()
            .filter(|(name, _)| name == "headless/exit")
            .map(|(_, payload)| {
                u32::try_from(payload["code"].as_u64().expect("code")).expect("code")
            })
            .collect();
        assert_eq!(exits, [1]);
    }

    #[test]
    fn cured_agent_error_completes_the_run() {
        let host = Arc::new(ScriptedHost::new());
        let (deps, bus) = rig(&host);
        let events = Arc::new(Mutex::new(Vec::new()));
        // The terminal at seq 3 (>= the failure offset) cures the tracker.
        script_happy_turn(
            &host,
            &bus,
            &events,
            Some((2, "boom-code", "the model exploded")),
            true,
        );
        let values = values_of(&["run the tests".to_owned()]);
        let mut io = capture_faces();
        let code = run_values(
            &deps,
            &values,
            &ModelSelection::default(),
            || Ok(String::new()),
            &mut io,
        )
        .expect("the cured failure completes");
        assert_eq!(code, DriveEnd::Code(0));
        assert_eq!(captured(&io.out), "all green\n");
    }

    /// The durable log alone completes the run: the advisory pump pushes
    /// only status flips, so a lost `session/event` lane must not park the
    /// post-turn collection.
    #[test]
    fn pump_loss_does_not_block_completion() {
        let host = Arc::new(ScriptedHost::new());
        let (deps, bus) = rig(&host);
        let events = Arc::new(Mutex::new(Vec::new()));
        script_happy_turn(&host, &bus, &events, None, true);
        let followup_bus = Arc::clone(&bus);
        let followup_events = Arc::clone(&events);
        host.on(
            agent::SERVICE_NAME,
            agent::METHOD_FOLLOWUP,
            move |payload| {
                let request: serde_json::Value =
                    serde_json::from_slice(payload).map_err(|error| format!("decode: {error}"))?;
                let session_id = request["sessionId"]
                    .as_str()
                    .ok_or("no sessionId")?
                    .to_owned();
                followup_bus.push(BusEvent::Status {
                    session_id: session_id.clone(),
                    status: fr_agent_loop::phase::AgentStatus::Running,
                });
                let slice = vec![
                    event(0, "turn/start", &serde_json::json!({ "turn": 1 })),
                    event(
                        1,
                        "user/message",
                        &serde_json::json!({
                            "turn": 1,
                            "message": {
                                "role": "user",
                                "id": "u1",
                                "content": [{ "type": "text", "text": "run the tests" }],
                                "source": { "kind": "user" },
                            },
                        }),
                    ),
                    event(
                        2,
                        "assistant/message",
                        &serde_json::json!({
                            "turn": 1, "step": 1,
                            "message": {
                                "role": "assistant",
                                "id": "a1",
                                "content": [{ "type": "text", "text": "all green" }],
                                "source": { "kind": "model", "provider": "p", "model": "m" },
                            },
                            "stream": [],
                        }),
                    ),
                    event(
                        3,
                        "turn/end",
                        &serde_json::json!({
                            "turn": 1,
                            "reason": { "kind": "completed" },
                        }),
                    ),
                ];
                *followup_events.lock().expect("events lock") = slice;
                followup_bus.push(BusEvent::Status {
                    session_id,
                    status: fr_agent_loop::phase::AgentStatus::Idle,
                });
                Ok(serde_json::to_vec(&serde_json::json!({ "queued": true })).expect("reply"))
            },
        );
        let values = values_of(&["run the tests".to_owned()]);
        let mut io = capture_faces();
        let code = run_values(
            &deps,
            &values,
            &ModelSelection::default(),
            || Ok(String::new()),
            &mut io,
        )
        .expect("the durable log completes the run without the pump");
        assert_eq!(code, DriveEnd::Code(0));
        assert_eq!(captured(&io.out), "all green\n");
    }

    /// A mid-slice pump gap closes from the durable log: the skipped event
    /// still projects, in order and exactly once.
    #[test]
    fn json_projection_fills_mid_slice_gaps() {
        let host = Arc::new(ScriptedHost::new());
        let (deps, bus) = rig(&host);
        let events = Arc::new(Mutex::new(Vec::new()));
        script_happy_turn(&host, &bus, &events, None, true);
        let followup_bus = Arc::clone(&bus);
        let followup_events = Arc::clone(&events);
        host.on(
            agent::SERVICE_NAME,
            agent::METHOD_FOLLOWUP,
            move |payload| {
                let request: serde_json::Value =
                    serde_json::from_slice(payload).map_err(|error| format!("decode: {error}"))?;
                let session_id = request["sessionId"]
                    .as_str()
                    .ok_or("no sessionId")?
                    .to_owned();
                followup_bus.push(BusEvent::Status {
                    session_id: session_id.clone(),
                    status: fr_agent_loop::phase::AgentStatus::Running,
                });
                let slice = vec![
                    event(0, "turn/start", &serde_json::json!({ "turn": 1 })),
                    event(
                        1,
                        "user/message",
                        &serde_json::json!({
                            "turn": 1,
                            "message": {
                                "role": "user",
                                "id": "u1",
                                "content": [{ "type": "text", "text": "run the tests" }],
                                "source": { "kind": "user" },
                            },
                        }),
                    ),
                    event(
                        2,
                        "assistant/message",
                        &serde_json::json!({
                            "turn": 1, "step": 1,
                            "message": {
                                "role": "assistant",
                                "id": "a1",
                                "content": [{ "type": "text", "text": "all green" }],
                                "source": { "kind": "model", "provider": "p", "model": "m" },
                            },
                            "stream": [],
                        }),
                    ),
                    event(
                        3,
                        "turn/end",
                        &serde_json::json!({
                            "turn": 1,
                            "reason": { "kind": "completed" },
                        }),
                    ),
                ];
                *followup_events.lock().expect("events lock") = slice.clone();
                // The pump delivers the opening and the assistant event only;
                // seq 1 and seq 3 never arrive live.
                followup_bus.push(BusEvent::SessionEvent {
                    session_id: session_id.clone(),
                    event: Box::new(slice[0].clone()),
                });
                followup_bus.push(BusEvent::SessionEvent {
                    session_id: session_id.clone(),
                    event: Box::new(slice[2].clone()),
                });
                followup_bus.push(BusEvent::Status {
                    session_id,
                    status: fr_agent_loop::phase::AgentStatus::Idle,
                });
                Ok(serde_json::to_vec(&serde_json::json!({ "queued": true })).expect("reply"))
            },
        );
        let values = values_of(&["--json".to_owned(), "run the tests".to_owned()]);
        let mut io = capture_faces();
        let code = run_values(
            &deps,
            &values,
            &ModelSelection::default(),
            || Ok(String::new()),
            &mut io,
        )
        .expect("the durable log fills the gap");
        assert_eq!(code, DriveEnd::Code(0));
        let lines: Vec<serde_json::Value> = captured(&io.out)
            .lines()
            .map(|line| serde_json::from_str(line).expect("json line"))
            .collect();
        let texts: Vec<&str> = lines
            .iter()
            .filter(|line| line["type"] == "text")
            .map(|line| line["text"].as_str().expect("text"))
            .collect();
        assert_eq!(texts, ["all green"], "the gap-filled text projects once");
        assert_eq!(lines.last().expect("final")["type"], "final");
    }

    /// The durable terminal cures a boundary failure even when the failure
    /// event arrives after it on the bus.
    #[test]
    fn late_failure_is_cured_by_the_log_terminal() {
        let host = Arc::new(ScriptedHost::new());
        let (deps, bus) = rig(&host);
        let events = Arc::new(Mutex::new(Vec::new()));
        script_happy_turn(&host, &bus, &events, None, true);
        let followup_bus = Arc::clone(&bus);
        let followup_events = Arc::clone(&events);
        host.on(
            agent::SERVICE_NAME,
            agent::METHOD_FOLLOWUP,
            move |payload| {
                let request: serde_json::Value =
                    serde_json::from_slice(payload).map_err(|error| format!("decode: {error}"))?;
                let session_id = request["sessionId"]
                    .as_str()
                    .ok_or("no sessionId")?
                    .to_owned();
                followup_bus.push(BusEvent::Status {
                    session_id: session_id.clone(),
                    status: fr_agent_loop::phase::AgentStatus::Running,
                });
                let slice = vec![
                    event(0, "turn/start", &serde_json::json!({ "turn": 1 })),
                    event(
                        1,
                        "user/message",
                        &serde_json::json!({
                            "turn": 1,
                            "message": {
                                "role": "user",
                                "id": "u1",
                                "content": [{ "type": "text", "text": "run the tests" }],
                                "source": { "kind": "user" },
                            },
                        }),
                    ),
                    event(
                        2,
                        "assistant/message",
                        &serde_json::json!({
                            "turn": 1, "step": 1,
                            "message": {
                                "role": "assistant",
                                "id": "a1",
                                "content": [{ "type": "text", "text": "all green" }],
                                "source": { "kind": "model", "provider": "p", "model": "m" },
                            },
                            "stream": [],
                        }),
                    ),
                    event(
                        3,
                        "turn/end",
                        &serde_json::json!({
                            "turn": 1,
                            "reason": { "kind": "completed" },
                        }),
                    ),
                ];
                *followup_events.lock().expect("events lock") = slice.clone();
                for item in &slice {
                    followup_bus.push(BusEvent::SessionEvent {
                        session_id: session_id.clone(),
                        event: Box::new(item.clone()),
                    });
                }
                let failure = decode_failure(
                    &serde_json::to_vec(&serde_json::json!({
                        "sessionId": session_id,
                        "turn": 1,
                        "step": 1,
                        "error": { "message": "late failure", "code": "TRANSPORT" },
                        "seq": 2,
                    }))
                    .expect("failure payload"),
                )
                .expect("decode");
                followup_bus.push(failure);
                followup_bus.push(BusEvent::Status {
                    session_id,
                    status: fr_agent_loop::phase::AgentStatus::Idle,
                });
                Ok(serde_json::to_vec(&serde_json::json!({ "queued": true })).expect("reply"))
            },
        );
        let values = values_of(&["run the tests".to_owned()]);
        let mut io = capture_faces();
        let code = run_values(
            &deps,
            &values,
            &ModelSelection::default(),
            || Ok(String::new()),
            &mut io,
        )
        .expect("the log terminal cures the late failure");
        assert_eq!(code, DriveEnd::Code(0));
        assert_eq!(captured(&io.out), "all green\n");
    }

    /// A collection-step failure during teardown is the quiet return, not
    /// an exit-1 failure.
    #[test]
    fn teardown_during_collection_returns_quietly() {
        let host = Arc::new(ScriptedHost::new());
        let (deps, bus) = rig(&host);
        let events = Arc::new(Mutex::new(Vec::new()));
        script_happy_turn(&host, &bus, &events, None, true);
        let flush_bus = Arc::clone(&bus);
        host.on(
            persistence::SERVICE_NAME,
            persistence::METHOD_SESSION_FLUSH,
            move |_| {
                flush_bus.close();
                Err("provider_gone".to_owned())
            },
        );
        let values = values_of(&["run the tests".to_owned()]);
        let mut io = capture_faces();
        let code = run_values(
            &deps,
            &values,
            &ModelSelection::default(),
            || Ok(String::new()),
            &mut io,
        )
        .expect("teardown is quiet");
        assert_eq!(code, DriveEnd::Shutdown);
        assert_eq!(captured(&io.out), "");
    }

    #[test]
    fn resume_path_adopts_and_rechecks() {
        let host = Arc::new(ScriptedHost::new());
        let (deps, bus) = rig(&host);
        let events = Arc::new(Mutex::new(Vec::new()));
        empty_observation_script(&host, false);
        script_happy_turn(&host, &bus, &events, None, true);
        host.on(agent::SERVICE_NAME, agent::METHOD_RESUME, |payload| {
            let request: serde_json::Value =
                serde_json::from_slice(payload).map_err(|error| format!("decode: {error}"))?;
            let id = request["sessionId"]
                .as_str()
                .ok_or("no sessionId")?
                .to_owned();
            Ok(serde_json::to_vec(&serde_json::json!({ "sessionId": id })).expect("reply"))
        });
        let values = values_of(&[
            "--session-id".to_owned(),
            SESSION.to_owned(),
            "run the tests".to_owned(),
        ]);
        let mut io = capture_faces();
        let code = run_values(
            &deps,
            &values,
            &ModelSelection::default(),
            || Ok(String::new()),
            &mut io,
        )
        .expect("the adoption completes");
        assert_eq!(code, DriveEnd::Code(0));
    }

    #[test]
    fn missing_session_maps_to_the_omission_refusal() {
        let host = Arc::new(ScriptedHost::new());
        let (deps, _bus) = rig(&host);
        empty_observation_script(&host, false);
        host.on(
            session_query::SERVICE_NAME,
            session_query::METHOD_OBSERVE,
            |_| Err("SESSION_QUERY_SESSION_NOT_FOUND: session \"ghost\" not found".to_owned()),
        );
        let values = values_of(&[
            "--session-id".to_owned(),
            "ghost".to_owned(),
            "run the tests".to_owned(),
        ]);
        let mut io = capture_faces();
        let error = run_values(
            &deps,
            &values,
            &ModelSelection::default(),
            || Ok(String::new()),
            &mut io,
        )
        .expect_err("a missing session refuses");
        assert_eq!(
            error,
            "session \"ghost\" does not exist; omit --session-id to start a new Session"
        );
    }

    #[test]
    fn live_session_refuses_after_the_adoptability_rules() {
        let host = Arc::new(ScriptedHost::new());
        let (deps, _bus) = rig(&host);
        empty_observation_script(&host, true);
        let values = values_of(&[
            "--session-id".to_owned(),
            SESSION.to_owned(),
            "run the tests".to_owned(),
        ]);
        let mut io = capture_faces();
        let error = run_values(
            &deps,
            &values,
            &ModelSelection::default(),
            || Ok(String::new()),
            &mut io,
        )
        .expect_err("a live session refuses");
        assert_eq!(
            error,
            format!(
                "session \"{SESSION}\" is live in this process, so the one-shot runner cannot own an exclusive run interval"
            )
        );
    }

    #[test]
    fn preset_mismatch_is_named_before_the_live_refusal() {
        let host = Arc::new(ScriptedHost::new());
        let (deps, _bus) = rig(&host);
        host.on(agent::SERVICE_NAME, agent::METHOD_LIVE, |_| {
            Ok(br#"{"live": true}"#.to_vec())
        });
        host.on(
            session_query::SERVICE_NAME,
            session_query::METHOD_DESCRIBE,
            |_| Ok(br"{}".to_vec()),
        );
        host.on(
            persistence::SERVICE_NAME,
            persistence::METHOD_DESCRIBE,
            |_| Ok(br"{}".to_vec()),
        );
        host.on(
            session_query::SERVICE_NAME,
            session_query::METHOD_OBSERVE,
            |_| {
                Ok(serde_json::to_vec(&serde_json::json!({
                    "source": "live",
                    "header": header_with_cwd(Some(&current_cwd())),
                    "inheritedEventCount": 0,
                    "events": [serde_json::json!({
                        "type": "agent-preset/selected",
                        "seq": 0,
                        "time": 0,
                        "data": { "agentPreset": "compact" },
                    })],
                }))
                .expect("observe reply"))
            },
        );
        let values = values_of(&[
            "--session-id".to_owned(),
            SESSION.to_owned(),
            "run the tests".to_owned(),
        ]);
        let mut io = capture_faces();
        let error = run_values(
            &deps,
            &values,
            &ModelSelection::default(),
            || Ok(String::new()),
            &mut io,
        )
        .expect_err("a preset session refuses");
        assert!(
            error.contains("runs under agent preset \"compact\""),
            "{error}"
        );
    }

    #[test]
    fn persistence_absence_fails_the_double_check() {
        let host = Arc::new(ScriptedHost::new());
        let (deps, _bus) = rig(&host);
        host.on(
            session_query::SERVICE_NAME,
            session_query::METHOD_DESCRIBE,
            |_| Ok(br"{}".to_vec()),
        );
        let values = values_of(&[
            "--session-id".to_owned(),
            SESSION.to_owned(),
            "run the tests".to_owned(),
        ]);
        let mut io = capture_faces();
        let error = run_values(
            &deps,
            &values,
            &ModelSelection::default(),
            || Ok(String::new()),
            &mut io,
        )
        .expect_err("the persistence check refuses");
        assert_eq!(
            error,
            "headless --session-id requires the sessionPersistence service; the Session would not survive this process"
        );
    }

    #[test]
    fn blank_session_id_and_blank_task_fail_verbatim() {
        let host = Arc::new(ScriptedHost::new());
        let (deps, _bus) = rig(&host);
        // The runner-level checks guard the overlay path (the CLI parse
        // rejects blanks with its own usage face), so the rows arrive
        // constructed directly.
        let values = StartupValues {
            task: Some("run the tests".to_owned()),
            session_id: Some("   ".to_owned()),
            json: false,
        };
        let mut io = capture_faces();
        let error = run_values(
            &deps,
            &values,
            &ModelSelection::default(),
            || Ok(String::new()),
            &mut io,
        )
        .expect_err("blank identity");
        assert_eq!(error, "headless-runner: sessionId must not be blank");

        let values = StartupValues {
            task: Some("   ".to_owned()),
            session_id: None,
            json: false,
        };
        let mut io = capture_faces();
        let error = run_values(
            &deps,
            &values,
            &ModelSelection::default(),
            || Ok(String::new()),
            &mut io,
        )
        .expect_err("blank task");
        assert_eq!(
            error,
            "a task is required, for example: fr headless \"run the tests\""
        );
    }

    #[test]
    fn run_face_reports_help_usage_and_failures() {
        let host = Arc::new(ScriptedHost::new());
        let (deps, _bus) = rig(&host);
        // Help.
        let mut io = capture_faces();
        run(&["--help".to_owned()], &deps, true, &mut io, || {
            Ok(String::new())
        });
        assert!(captured(&io.out).starts_with("Usage:"));
        assert_eq!(captured(&io.err), "");
        let exits: Vec<u32> = host
            .emitted()
            .iter()
            .filter(|(name, _)| name == "headless/exit")
            .map(|(_, payload)| {
                u32::try_from(payload["code"].as_u64().expect("code")).expect("code")
            })
            .collect();
        assert_eq!(exits.last(), Some(&0));
        // Usage error.
        let mut io = capture_faces();
        run(&[], &deps, true, &mut io, || Ok(String::new()));
        assert!(captured(&io.err).starts_with("error: "));
        // The blank task at the CLI layer surfaces the usage face (the
        // runner-level wording guards the overlay path, the blank test).
        let mut io = capture_faces();
        run(&["   ".to_owned()], &deps, true, &mut io, || {
            Ok(String::new())
        });
        assert_eq!(
            captured(&io.err),
            "error: a task is required, for example: fr headless \"run the tests\"\n"
        );
    }

    #[test]
    fn json_usage_error_also_emits_the_error_event() {
        let host = Arc::new(ScriptedHost::new());
        let (deps, _bus) = rig(&host);
        let mut io = capture_faces();
        run(&["--json".to_owned()], &deps, true, &mut io, || {
            Ok(String::new())
        });
        let stream = captured(&io.out);
        let line: serde_json::Value = serde_json::from_str(stream.trim()).expect("json line");
        assert_eq!(line["type"], "error");
        // dsh strips commander's prefix from the event message because the
        // runner's runtime errors carry none; the caller must not receive
        // two shapes of `message`.
        assert_eq!(
            line["message"],
            "a task is required, for example: fr headless \"run the tests\""
        );
        // The JSON contract keeps stderr to `fr:` diagnostics, so a usage
        // error writes nothing there (dsh pins `err === ''`).
        assert_eq!(captured(&io.err), "");
    }

    #[test]
    fn summarize_takes_the_last_nonempty_text_and_the_final_reason() {
        let events = vec![
            event(0, "turn/start", &serde_json::json!({ "turn": 1 })),
            event(
                1,
                "assistant/message",
                &serde_json::json!({
                    "turn": 1, "step": 1,
                    "message": { "role": "assistant", "id": "a", "content": [], "source": { "kind": "model", "provider": "p", "model": "m" } }, "stream": [],
                }),
            ),
            event(
                2,
                "assistant/message",
                &serde_json::json!({
                    "turn": 1, "step": 2,
                    "message": { "role": "assistant", "id": "b", "content": [
                        { "type": "text", "text": "first " },
                        { "type": "text", "text": "answer" },
                    ], "source": { "kind": "model", "provider": "p", "model": "m" } }, "stream": [],
                }),
            ),
            event(
                3,
                "turn/end",
                &serde_json::json!({ "turn": 1, "reason": { "kind": "completed" } }),
            ),
        ];
        let outcome = summarize(&events, 0, 4).expect("the slice is intact");
        assert_eq!(outcome.text, "first answer");
        assert!(matches!(
            outcome.reason,
            Some(fr_wire::event::TurnEndReason::Known(
                TurnEndReasonKind::Completed
            ))
        ));
        // A later turn's non-empty text wins.
        let events = vec![
            event(0, "turn/start", &serde_json::json!({ "turn": 1 })),
            event(
                1,
                "assistant/message",
                &serde_json::json!({
                    "turn": 1, "step": 1,
                    "message": { "role": "assistant", "id": "a", "content": [{ "type": "text", "text": "stale" }], "source": { "kind": "model", "provider": "p", "model": "m" } }, "stream": [],
                }),
            ),
            event(
                2,
                "turn/end",
                &serde_json::json!({ "turn": 1, "reason": { "kind": "completed" } }),
            ),
            event(3, "turn/start", &serde_json::json!({ "turn": 2 })),
            event(
                4,
                "assistant/message",
                &serde_json::json!({
                    "turn": 2, "step": 1,
                    "message": { "role": "assistant", "id": "c", "content": [{ "type": "text", "text": "fresh" }], "source": { "kind": "model", "provider": "p", "model": "m" } }, "stream": [],
                }),
            ),
            event(
                5,
                "turn/end",
                &serde_json::json!({ "turn": 2, "reason": { "kind": "completed" } }),
            ),
        ];
        let outcome = summarize(&events, 0, 6).expect("the slice is intact");
        assert_eq!(outcome.text, "fresh");
    }

    #[test]
    fn stdin_task_flows_when_the_argument_is_the_bare_hyphen() {
        let host = Arc::new(ScriptedHost::new());
        let (deps, bus) = rig(&host);
        let events = Arc::new(Mutex::new(Vec::new()));
        script_happy_turn(&host, &bus, &events, None, true);
        // The bare `-` hands the task to stdin: the runner-level followup
        // carries the piped text (the arm asserts the exact task).
        let stdin_bus = Arc::clone(&bus);
        let stdin_events = Arc::clone(&events);
        host.on(
            agent::SERVICE_NAME,
            agent::METHOD_FOLLOWUP,
            move |payload| {
                followup_arm(
                    &stdin_bus,
                    &stdin_events,
                    payload,
                    None,
                    true,
                    "the piped task",
                )
            },
        );
        let values = values_of(&["-".to_owned()]);
        assert_eq!(values.task.as_deref(), Some("-"), "the bare hyphen");
        let mut io = capture_faces();
        let code = run_values(
            &deps,
            &values,
            &ModelSelection::default(),
            || Ok("the piped task".to_owned()),
            &mut io,
        )
        .expect("the piped run completes");
        assert_eq!(code, DriveEnd::Code(0));
    }

    #[test]
    fn given_task_skips_the_stdin_read() {
        let host = Arc::new(ScriptedHost::new());
        let (deps, bus) = rig(&host);
        let events = Arc::new(Mutex::new(Vec::new()));
        script_happy_turn(&host, &bus, &events, None, true);
        let values = values_of(&["run the tests".to_owned()]);
        let mut io = capture_faces();
        // The reader face fails the run if it is ever touched: the run
        // completing proves the argument short-circuited stdin.
        let code = run_values(
            &deps,
            &values,
            &ModelSelection::default(),
            || Err("stdin must not be read".to_owned()),
            &mut io,
        )
        .expect("the argument run completes");
        assert_eq!(code, DriveEnd::Code(0));
    }

    #[test]
    fn uncured_json_run_emits_the_error_event_without_final() {
        let host = Arc::new(ScriptedHost::new());
        let (deps, bus) = rig(&host);
        let events = Arc::new(Mutex::new(Vec::new()));
        script_happy_turn(
            &host,
            &bus,
            &events,
            Some((2, "boom-code", "the model exploded")),
            false,
        );
        let mut io = capture_faces();
        // Through the run() face: the fail face owns the error event line.
        run(
            &["--json".to_owned(), "run the tests".to_owned()],
            &deps,
            true,
            &mut io,
            || Ok(String::new()),
        );
        // The fail face: the error event line, never a final frame.
        let stream = captured(&io.out);
        let lines: Vec<serde_json::Value> = stream
            .lines()
            .map(|line| serde_json::from_str(line).expect("json line"))
            .collect();
        let kinds: Vec<&str> = lines
            .iter()
            .filter_map(|frame| frame["type"].as_str())
            .collect();
        assert!(kinds.contains(&"error"), "the error event prints: {stream}");
        assert!(!kinds.contains(&"final"), "no final frames: {stream}");
    }

    #[test]
    fn bus_decoders_pin_the_four_payload_shapes() {
        let status = decode_status(br#"{"sessionId":"s","status":"running"}"#).expect("status");
        let BusEvent::Status { session_id, status } = status else {
            panic!("status shape");
        };
        assert_eq!(session_id, "s");
        assert_eq!(status, fr_agent_loop::phase::AgentStatus::Running);
        let failure = decode_failure(
            br#"{"sessionId":"s","turn":1,"step":0,"error":{"message":"m","code":"c"},"seq":5}"#,
        )
        .expect("failure");
        let BusEvent::Failure { seq, error, .. } = failure else {
            panic!("failure shape");
        };
        assert_eq!(seq, 5);
        assert_eq!(error.message, "m");
        let frames = decode_frames(
            br#"{"sessionId":"s","frames":[{"type":"start","attemptId":"att-1","revision":1,"turn":1,"step":1}]}"#,
        )
        .expect("frames");
        let BusEvent::Frames {
            session_id,
            frames: decoded,
        } = frames
        else {
            panic!("frames shape");
        };
        assert_eq!(session_id, "s", "the batch names its session");
        assert_eq!(decoded.len(), 1);
        let session_event = decode_session_event(
            br#"{"sessionId":"s","event":{"type":"turn/start","seq":0,"time":0,"data":{"turn":1}}}"#,
        )
        .expect("session event");
        let BusEvent::SessionEvent { session_id, event } = session_event else {
            panic!("session event shape");
        };
        assert_eq!(session_id, "s");
        assert_eq!(event.seq.get(), 0);
    }

    #[test]
    fn fence_probes_hold_the_wait_on_transient_query_errors() {
        let host = Arc::new(ScriptedHost::new());
        host.on(agent::SERVICE_NAME, agent::METHOD_STATUS, |_| {
            Err("transient contention".to_owned())
        });
        host.on(agent::SERVICE_NAME, agent::METHOD_DESCRIBE, |_| {
            Ok(br#"{"service":"agent"}"#.to_vec())
        });
        host.on(
            subagents::SERVICE_NAME,
            subagents::METHOD_WAIT_FOR_CHILDREN,
            |_| Err("transient contention".to_owned()),
        );
        host.on(subagents::SERVICE_NAME, subagents::METHOD_DESCRIBE, |_| {
            Ok(br#"{"service":"subagents"}"#.to_vec())
        });
        let (deps, _bus) = rig(&host);
        // The describe face latches the positive capability on the first
        // error already, so even the first transient error holds the
        // wait instead of reading as settled.
        let mut agent_present = false;
        assert!(!agent_settled(&deps, "s", &mut agent_present));
        assert!(agent_present, "the describe answer latches the capability");
        assert!(!agent_settled(&deps, "s", &mut agent_present));

        let mut children_present = false;
        assert!(children_progressing(&deps, "s", &mut children_present));
        assert!(children_present);
        assert!(children_progressing(&deps, "s", &mut children_present));
    }

    #[test]
    fn fence_probes_fail_soft_only_for_absent_services() {
        let host = Arc::new(ScriptedHost::new());
        // No handlers at all: every require errors, including describe,
        // so the composition reads as without the plugins.
        let (deps, _bus) = rig(&host);
        assert!(agent_settled(&deps, "s", &mut false));
        assert!(!children_progressing(&deps, "s", &mut false));
    }

    /// The settle gate is positive: only `idle` reads as settled. A
    /// status word this build does not know, a malformed reply, and an
    /// unexpected vocabulary all hold the wait — reading "not running" as
    /// settled tore the agent down under a queued turn (dsh requires
    /// `agent.status === 'idle'`).
    #[test]
    fn the_settle_gate_requires_the_idle_word() {
        let host = Arc::new(ScriptedHost::new());
        host.on(agent::SERVICE_NAME, agent::METHOD_STATUS, |_| {
            Ok(br#"{"status":"maintenance"}"#.to_vec())
        });
        let (deps, _bus) = rig(&host);
        assert!(
            !agent_settled(&deps, "s", &mut true),
            "an unknown status word must hold the wait, not read as settled"
        );
        assert!(
            !agent_settled(&deps, "s", &mut true),
            "the gate must not degrade to settled on a repeated probe"
        );

        let host = Arc::new(ScriptedHost::new());
        host.on(agent::SERVICE_NAME, agent::METHOD_STATUS, |_| {
            Ok(br"not json at all".to_vec())
        });
        let (deps, _bus) = rig(&host);
        assert!(
            !agent_settled(&deps, "s", &mut true),
            "a malformed status reply must hold the wait (fail-closed)"
        );

        let host = Arc::new(ScriptedHost::new());
        host.on(agent::SERVICE_NAME, agent::METHOD_STATUS, |_| {
            Ok(br#"{"status":"running"}"#.to_vec())
        });
        let (deps, _bus) = rig(&host);
        assert!(!agent_settled(&deps, "s", &mut true));

        let host = Arc::new(ScriptedHost::new());
        host.on(agent::SERVICE_NAME, agent::METHOD_STATUS, |_| {
            Ok(br#"{"status":"idle"}"#.to_vec())
        });
        let (deps, _bus) = rig(&host);
        assert!(agent_settled(&deps, "s", &mut true));
    }

    #[test]
    fn fence_probes_trust_successful_answers() {
        let host = Arc::new(ScriptedHost::new());
        host.on(agent::SERVICE_NAME, agent::METHOD_STATUS, |_| {
            Ok(br#"{"status":"idle"}"#.to_vec())
        });
        host.on(
            subagents::SERVICE_NAME,
            subagents::METHOD_WAIT_FOR_CHILDREN,
            |_| Ok(br#"{"progressing":false}"#.to_vec()),
        );
        let (deps, _bus) = rig(&host);
        let mut agent_present = false;
        assert!(agent_settled(&deps, "s", &mut agent_present));
        assert!(agent_present);
        let mut children_present = false;
        assert!(!children_progressing(&deps, "s", &mut children_present));
        assert!(children_present);
    }

    /// The settle loop's backoff park: `pop_wait_timeout` returns on the
    /// deadline rather than parking forever, so a persistently false
    /// settle gate re-probes at the backoff rate instead of pegging a
    /// core (the pre-review shape spun on two cross-plugin reads per
    /// iteration). A queued event still wins over the timeout.
    #[test]
    fn the_settle_park_times_out_and_prefers_a_queued_event() {
        let bus = RunnerBus::new();
        let start = std::time::Instant::now();
        assert!(
            bus.pop_wait_timeout(std::time::Duration::from_millis(20))
                .is_none(),
            "an empty bus must return None on the deadline"
        );
        assert!(
            start.elapsed() >= std::time::Duration::from_millis(15),
            "the park must actually wait (not spin): {:?}",
            start.elapsed()
        );

        let bus = RunnerBus::new();
        bus.push(BusEvent::Status {
            session_id: "s".to_owned(),
            status: AgentStatus::Idle,
        });
        let start = std::time::Instant::now();
        assert!(
            bus.pop_wait_timeout(std::time::Duration::from_secs(5))
                .is_some(),
            "a queued event must resolve the park immediately"
        );
        assert!(
            start.elapsed() < std::time::Duration::from_secs(1),
            "a queued event must not wait for the deadline"
        );

        // A closed bus ends the park with None regardless of the deadline.
        let bus = RunnerBus::new();
        bus.close();
        assert!(
            bus.pop_wait_timeout(std::time::Duration::from_secs(5))
                .is_none(),
            "a closed bus must end the park"
        );
    }

    /// A settlement-probe read that fails inside the exit window is the
    /// quiet shutdown, not a failed run: the settle loop's two
    /// `read_total` calls used to propagate with `?`, turning a
    /// supervisor's stop request into `fr: <message>` plus exit 1 racing
    /// the host's mapped code.
    #[test]
    fn a_settle_read_during_teardown_is_the_quiet_shutdown() {
        let host = Arc::new(ScriptedHost::new());
        // No persistence handler: the read itself fails.
        let (deps, bus) = rig(&host);
        assert!(
            read_total_or_shutdown(&deps, "s").is_err(),
            "with the bus live a failing read is a real failure"
        );
        // The same failure once the bus closed (the teardown window) is
        // the quiet shutdown.
        bus.close();
        assert_eq!(
            read_total_or_shutdown(&deps, "s"),
            Ok(None),
            "a read failing inside the exit window must not fail the run"
        );
    }

    /// The kernel's teardown window begins before the headless shell
    /// closes its bus: during retire the consumed services fail their
    /// requires with the `provider_gone` pair while `bus.is_closed()` is
    /// still false. Both readings are the quiet shutdown, so a stop
    /// request that lands there does not become `fr: <message>` + exit 1.
    #[test]
    fn a_provider_gone_read_is_the_quiet_shutdown_before_the_bus_closes() {
        let host = Arc::new(ScriptedHost::new());
        host.on(
            persistence::SERVICE_NAME,
            persistence::METHOD_SESSION_READ,
            |_| {
                Err(
                    "outbound require failed with host status -4: {\"code\":\"provider_gone\",\"message\":\"dylib provider activation is tearing down\"}"
                        .to_owned(),
                )
            },
        );
        let (deps, _bus) = rig(&host);
        assert!(
            !deps.bus.is_closed(),
            "the fixture must exercise the window before the bus closes"
        );
        assert_eq!(
            read_total_or_shutdown(&deps, "s"),
            Ok(None),
            "a provider_gone read is the teardown window, not a failed run"
        );
    }

    /// The settle probe runs on a demonstrably live bus: a transient
    /// non-teardown failure there is a hiccup, not a run failure. It used to
    /// propagate on the first refusal, turning an already completed turn
    /// into "run failed" and dropping the final frame.
    #[test]
    fn a_transient_settle_read_failure_is_retried_then_reported() {
        let attempts = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let seen = Arc::clone(&attempts);
        let host = Arc::new(ScriptedHost::new());
        host.on(
            persistence::SERVICE_NAME,
            persistence::METHOD_SESSION_READ,
            move |_| {
                // The first two reads fail transiently; the third answers.
                let attempt = seen.fetch_add(1, Ordering::SeqCst);
                if attempt < 2 {
                    Err("session-persistence is busy".to_owned())
                } else {
                    Ok(br#"{"events":[],"total":9}"#.to_vec())
                }
            },
        );
        let (deps, _bus) = rig(&host);
        assert!(!deps.bus.is_closed(), "the bus stays live in this window");
        assert_eq!(
            read_total_or_shutdown(&deps, "s"),
            Ok(Some(9)),
            "a transient failure is retried, not propagated"
        );
        assert!(
            attempts.load(Ordering::SeqCst) >= 3,
            "the probe actually retried: {}",
            attempts.load(Ordering::SeqCst)
        );
    }

    /// A persistent non-teardown failure still fails the run once the
    /// retry budget runs out: the bound is a deadline, not a swallow.
    #[test]
    fn a_persistent_settle_read_failure_is_reported_after_the_budget() {
        let host = Arc::new(ScriptedHost::new());
        host.on(
            persistence::SERVICE_NAME,
            persistence::METHOD_SESSION_READ,
            |_| Err("session-persistence is busy".to_owned()),
        );
        let (deps, _bus) = rig(&host);
        let started = std::time::Instant::now();
        let error =
            read_total_or_shutdown(&deps, "s").expect_err("a persistent failure is a run failure");
        assert!(error.contains("busy"), "{error}");
        assert!(
            started.elapsed() >= SETTLE_PROBE_BUDGET,
            "the probe spends its budget before failing (elapsed {:?})",
            started.elapsed()
        );
    }

    /// The positive control: a live bus and a working read return the
    /// length, so the gate above cannot pass by never reading at all.
    #[test]
    fn a_settle_read_with_a_live_bus_returns_the_length() {
        let host = Arc::new(ScriptedHost::new());
        host.on(
            persistence::SERVICE_NAME,
            persistence::METHOD_SESSION_READ,
            |_| Ok(br#"{"events":[],"total":7}"#.to_vec()),
        );
        let (deps, _bus) = rig(&host);
        assert_eq!(read_total_or_shutdown(&deps, "s"), Ok(Some(7)));
    }
    /// A canceled splice (outcome "canceled" — the cancel discard) clears
    /// the pending flag instead of latching it: otherwise a cancel with a
    /// non-empty inbox left `splice_pending` forever true and the idle gate
    /// never settled (foundation.md item 8).
    #[test]
    fn canceled_splice_clears_the_pending_flag() {
        let mut observer = Observer::default();
        let session = "s-splice";
        let mut sinks = Sinks::<CaptureSink> {
            projection: None,
            reasoning: None,
        };
        let mut err = CaptureSink::default();
        // The mutation regression (test-coverage gate finding): pre-set
        // the flag, so the canceled splice must actively CLEAR it — a
        // regression that merely never sets would leave it true here.
        observer.splice_pending = true;
        // The cancel-splice event: removal with outcome canceled.
        observer.absorb(
            BusEvent::SessionEvent {
                session_id: session.to_owned(),
                event: Box::new(fixture_event()),
            },
            session,
            &mut sinks,
            &mut err,
        );
        // The canceled fixture classifies as canceled (probe-verified), so
        // the absorb must have CLEARED the pending flag; a plain splice
        // would have set it. Assert the flag directly — a wait-loop here
        // cannot distinguish the flag from the running latch, and the
        // mutation (always latch) shows up as flag=true.
        assert!(
            splice_is_canceled(&fixture_event()),
            "the canceled fixture must classify as canceled"
        );
        assert!(
            !observer.splice_pending,
            "a canceled splice must clear the pending flag (mutation regression: reverting the clear latches it true)"
        );
    }

    /// A plain next-turn splice (no cancel outcome) still latches the
    /// pending flag: the gate must not settle before the announced turn
    /// cycle commits.
    #[test]
    fn plain_splice_still_latches_the_pending_flag() {
        let mut observer = Observer::default();
        let session = "s-splice2";
        let mut sinks = Sinks::<CaptureSink> {
            projection: None,
            reasoning: None,
        };
        let mut err = CaptureSink::default();
        observer.absorb(
            BusEvent::SessionEvent {
                session_id: session.to_owned(),
                event: Box::new(event(
                    1,
                    "agent/inbox/spliced",
                    &serde_json::json!({
                        "target": "next-turn",
                        "start": 0,
                        "inserted": [{"role": "user"}]
                    }),
                )),
            },
            session,
            &mut sinks,
            &mut err,
        );
        // Feed an idle flip: the splice must hold the gate (the wait would
        // block on the empty bus and return false via close — use close to
        // prove the gate was NOT satisfied by idle alone).
        let (deps, bus) = rig(&Arc::new(ScriptedHost::new()));
        bus.push(BusEvent::Status {
            session_id: session.to_owned(),
            status: AgentStatus::Idle,
        });
        bus.close();
        let settled = observer.wait_turn_cycle(&deps, session, false, &mut sinks, &mut err);
        // The bus closed after delivering the idle flip; the loop kept
        // waiting because splice_pending held the gate — the last pop
        // returned None (closed). A `true` here would mean the splice did
        // not latch.
        assert!(
            !settled || observer.splice_pending,
            "a plain splice must hold the idle gate until its turn cycle"
        );
    }

    /// A swallowed teardown failure must still reach stderr (foundation.md
    /// item 10) — but only genuine failures: a benign teardown failure
    /// (provider gone, the routine interrupt shape) stays silent so every
    /// interrupted run does not log a data-loss-shaped line (gate finding
    /// error-reporting-noise).
    #[test]
    fn swallowed_teardown_failure_leaves_a_stderr_line() {
        let (deps, bus) = rig(&Arc::new(ScriptedHost::new()));
        bus.close();
        let mut err = CaptureSink::default();
        let collected = shutdown_or_error(
            &deps,
            &mut err,
            "session \"s-1\" is not in the store".to_owned(),
        );
        assert!(
            collected.expect("quiet return").is_none(),
            "teardown quiet path"
        );
        let text = err.0.lock().expect("capture lock").clone();
        assert!(
            text.contains("fr: swallowed during teardown: session \"s-1\" is not in the store"),
            "the swallowed message must reach stderr, got: {text:?}"
        );
    }

    /// The benign teardown failures (provider gone / activation tearing
    /// down) stay silent on the quiet path.
    #[test]
    fn benign_teardown_failures_stay_silent() {
        let (deps, bus) = rig(&Arc::new(ScriptedHost::new()));
        bus.close();
        let mut err = CaptureSink::default();
        let collected = shutdown_or_error(
            &deps,
            &mut err,
            "require failed: provider_gone — activation is tearing down".to_owned(),
        );
        assert!(
            collected.expect("quiet return").is_none(),
            "teardown quiet path"
        );
        assert!(
            err.0.lock().expect("capture lock").is_empty(),
            "the benign interrupt must not log a data-loss-shaped line"
        );
    }

    /// A live-bus failure is a real failure (the quiet path must not
    /// swallow when the composition is not tearing down).
    #[test]
    fn live_bus_failure_still_fails_the_run() {
        let (deps, _bus) = rig(&Arc::new(ScriptedHost::new()));
        let mut err = CaptureSink::default();
        let error = shutdown_or_error(&deps, &mut err, "disk full".to_owned())
            .expect_err("a live-bus failure is a real failure");
        assert_eq!(error, "disk full");
        // No stderr line on the propagated path (the caller owns the
        // `fr:` line).
        assert!(err.0.lock().expect("capture lock").is_empty());
    }

    /// `--session-id=` (empty attached value) reaches the domain check
    /// instead of the unknown-option pile (foundation.md item 12).
    #[test]
    fn session_id_empty_attached_value_reports_the_domain_error() {
        let outcome = parse(&["--session-id=".to_owned(), "go".to_owned()], false);
        match outcome {
            StartupOutcome::Usage(usage) => {
                assert!(
                    usage
                        .message
                        .contains("--session-id requires a non-empty session id"),
                    "the domain error expected, got: {:?}",
                    usage.message
                );
            }
            other => panic!("expected usage with the domain error, got {other:?}"),
        }
    }
}
