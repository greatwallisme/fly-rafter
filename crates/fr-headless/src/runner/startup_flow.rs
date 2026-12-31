use super::{Faces, StderrSink, StdoutSink, live_probe, observe, run, stdout_failed_flag};
use crate::adopt::assert_adoptable;
use crate::adopt::refusals;
use fr_agent_loop::assistant_stream::AssistantStreamFrame;
use fr_agent_loop::outbound::Outbound;
use fr_agent_loop::phase::AgentStatus;
use fr_wire::call_config::Failure;
use fr_wire::event::SessionEvent;
use fr_wire::event::TurnEndReason;
use fr_wire::services::agent;
use fr_wire::services::agent_default_model;
use fr_wire::services::session_persistence as persistence;
use fr_wire::services::session_query;
use std::collections::VecDeque;
use std::io::IsTerminal;
use std::io::Read as _;
use std::io::Write as _;
use std::sync::Arc;
use std::sync::Condvar;
use std::sync::Mutex;
use std::sync::atomic::Ordering;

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
    pub(super) inner: Mutex<RunnerBusState>,
    pub(super) signal: Condvar,
}

#[derive(Debug, Default)]
pub(super) struct RunnerBusState {
    pub(super) queue: VecDeque<BusEvent>,
    pub(super) closed: bool,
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
            let mut state = self
                .inner
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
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
            let mut state = self
                .inner
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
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
        let mut state = self
            .inner
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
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
        let mut state = self
            .inner
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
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
pub(super) fn require(
    deps: &RunnerDeps,
    service: &str,
    method: u32,
    payload: &[u8],
) -> Result<Vec<u8>, String> {
    deps.outbound
        .require(service, method, payload)
        .map_err(|error| fr_wire::outbound::error_message(&error.to_string()))
}

/// Encodes one JSON payload, failing loud on the encode (serde over
/// owned values cannot fail in practice; the arm keeps the face total).
pub(super) fn encode(value: &serde_json::Value, what: &str) -> Result<Vec<u8>, String> {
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

/// Resolves the Agent for one run by adopting the persisted Session with
/// the requested id: the two presence double-checks, the live refusal,
/// the observation refusal family, the resume, and the post-lease
/// re-check (the dsh `resolveAgent` order, wording verbatim).
pub(super) fn resolve_agent(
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

/// Resumes the session driver over the agent face (the Q9A payload).
pub(super) fn resume_driver(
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
pub(super) fn create_driver(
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
pub(super) fn expect_session_handle(
    reply: &[u8],
    session_id: &str,
    what: &str,
) -> Result<(), String> {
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
