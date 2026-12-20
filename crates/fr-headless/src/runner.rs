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
mod tests;
