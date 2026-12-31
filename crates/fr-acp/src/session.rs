//! One ACP session: the owned agent identity, the model control, the
//! ordered update worker, the in-flight prompt slot, and the memoized
//! quiescent teardown.
//!
//! Settlement mirrors the dsh `AcpSession` loop over the fr event bus:
//! after the prompt is admitted, the loop waits for the activity claim
//! (a Running flip or a seq advance), then for idle with no progressing
//! descendants and an unchanged seq, then for the update queue to drain.
//! Transport delivery failures are contained; conversion failures are
//! recorded on the in-flight prompt and fail the turn with an internal
//! error (the dsh `outputError`).

use std::io::Write as _;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc;
use std::sync::{Arc, Condvar, Mutex};

use fr_wire::acp::{SessionConfigOption, SessionUpdate, StopReason};
use fr_wire::event::{SessionEvent, SessionEventData, TurnEndReason, TurnEndReasonKind};
use fr_wire::message::Message;
use fr_wire::services::{agent, mcp, session_persistence, subagents};
use serde_json::{Value, json};
use uuid::Uuid;

use crate::content::admit_prompt;
use crate::engine::{Connection, RequestToken};
use crate::error::AcpError;
use crate::link::Link;
use crate::model_control::ModelControl;
use crate::updates;

/// Writes one diagnostic to stderr without the print-macro lint family.
fn warn(message: &str) {
    let mut err = std::io::stderr().lock();
    let _ = writeln!(err, "fr: acp: {message}");
}

/// The loop status mirror (`agent/status` payload words).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Status {
    /// The driver is idle.
    Idle,
    /// The driver is running the turn cycle.
    Running,
}

/// One immutable observation of the session watch.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Snapshot {
    /// Whether the driver is running.
    pub running: bool,
    /// The highest session-event seq observed.
    pub seq: u64,
    /// Whether the connection/session is closing.
    pub closed: bool,
}

/// The session's event mirror: status, seq watermark, the last turn-end
/// reason, the live boundary failure, and the route context capacity.
#[derive(Debug)]
pub struct Watch {
    inner: Mutex<WatchInner>,
    cv: Condvar,
}

#[derive(Debug, Default)]
struct WatchInner {
    running: bool,
    seq: u64,
    epoch: u64,
    context_window: Option<u64>,
    end_reason: Option<TurnEndReason>,
    agent_error: Option<String>,
    closed: bool,
}

impl Watch {
    /// One fresh watch (idle, as every driver starts idle).
    #[must_use]
    pub fn new() -> Arc<Self> {
        Arc::new(Self {
            inner: Mutex::new(WatchInner::default()),
            cv: Condvar::new(),
        })
    }

    /// Records one `agent/status` word.
    pub fn apply_status(&self, status: &str) {
        let mut inner = crate::sync::lock(&self.inner);
        inner.running = status == "running";
        inner.epoch = inner.epoch.wrapping_add(1);
        drop(inner);
        self.cv.notify_all();
    }

    /// Records one committed session event.
    pub fn note_event(&self, event: &SessionEvent) {
        let mut inner = crate::sync::lock(&self.inner);
        inner.seq = inner.seq.max(event.seq.get());
        inner.epoch = inner.epoch.wrapping_add(1);
        match &event.data {
            SessionEventData::TurnStart(_) => {
                inner.end_reason = None;
            }
            SessionEventData::TurnEnd(data) => {
                inner.end_reason = Some(data.reason.clone());
                inner.agent_error = None;
            }
            SessionEventData::RequestContext(context) => {
                if let Some(window) = context.context_window {
                    inner.context_window = Some(window);
                }
            }
            _ => {}
        }
        drop(inner);
        self.cv.notify_all();
    }

    /// Records one boundary failure for the active prompt.
    pub fn note_error(&self, message: &str) {
        let mut inner = crate::sync::lock(&self.inner);
        inner.agent_error = Some(message.to_owned());
        inner.epoch = inner.epoch.wrapping_add(1);
        drop(inner);
        self.cv.notify_all();
    }

    /// Bumps the observation epoch and wakes every parked waiter (the
    /// child-progress broadcast: any composition event may settle a
    /// descendant).
    pub fn touch(&self) {
        let mut inner = crate::sync::lock(&self.inner);
        inner.epoch = inner.epoch.wrapping_add(1);
        drop(inner);
        self.cv.notify_all();
    }

    /// Wakes every parked waiter without changing the state.
    pub fn wake(&self) {
        self.cv.notify_all();
    }

    /// The current observation.
    #[must_use]
    pub fn snapshot(&self) -> Snapshot {
        let inner = crate::sync::lock(&self.inner);
        Snapshot {
            running: inner.running,
            seq: inner.seq,
            closed: inner.closed,
        }
    }

    /// The observation epoch.
    #[must_use]
    pub fn epoch(&self) -> u64 {
        crate::sync::lock(&self.inner).epoch
    }

    /// The latest route context capacity.
    #[must_use]
    pub fn context_window(&self) -> Option<u64> {
        crate::sync::lock(&self.inner).context_window
    }

    /// The last committed turn-end reason since the last turn start.
    #[must_use]
    pub fn end_reason(&self) -> Option<TurnEndReason> {
        crate::sync::lock(&self.inner).end_reason.clone()
    }

    /// The live boundary failure, cured by a later committed turn end.
    #[must_use]
    pub fn agent_error(&self) -> Option<String> {
        crate::sync::lock(&self.inner).agent_error.clone()
    }

    /// Parks until the epoch moves past `seen` or the waiter is
    /// cancelled; returns the epoch it observed on wake.
    pub fn wait_advance(&self, seen: u64, cancelled: &dyn Fn() -> bool) -> u64 {
        let mut inner = crate::sync::lock(&self.inner);
        loop {
            if inner.epoch != seen || inner.closed || cancelled() {
                return inner.epoch;
            }
            inner = crate::sync::wait(&self.cv, inner);
        }
    }

    /// Marks the session closed and wakes every waiter.
    fn close(&self) {
        let mut inner = crate::sync::lock(&self.inner);
        inner.closed = true;
        inner.epoch = inner.epoch.wrapping_add(1);
        drop(inner);
        self.cv.notify_all();
    }
}

/// The in-flight prompt slot.
#[derive(Debug)]
struct Inflight {
    admission_done: Mutex<bool>,
    admission_cv: Condvar,
    message_queued: AtomicBool,
    cancelled: AtomicBool,
    output_error: Mutex<Option<String>>,
}

impl Inflight {
    const fn new() -> Self {
        Self {
            admission_done: Mutex::new(false),
            admission_cv: Condvar::new(),
            message_queued: AtomicBool::new(false),
            cancelled: AtomicBool::new(false),
            output_error: Mutex::new(None),
        }
    }

    fn cancel(&self) {
        self.cancelled.store(true, Ordering::Release);
    }

    fn is_cancelled(&self) -> bool {
        self.cancelled.load(Ordering::Acquire)
    }

    fn finish_admission(&self) {
        let mut done = crate::sync::lock(&self.admission_done);
        *done = true;
        drop(done);
        self.admission_cv.notify_all();
    }

    fn wait_admission(&self) {
        let mut done = crate::sync::lock(&self.admission_done);
        while !*done {
            done = crate::sync::wait(&self.admission_cv, done);
        }
        drop(done);
    }

    fn record_output_error(&self, message: String) {
        let mut slot = crate::sync::lock(&self.output_error);
        if slot.is_none() {
            *slot = Some(message);
        }
    }

    fn output_error(&self) -> Option<String> {
        crate::sync::lock(&self.output_error).clone()
    }
}

/// One queued update job for the session worker.
enum Job {
    Event(Box<SessionEvent>),
    Config(Vec<SessionConfigOption>),
    Barrier(mpsc::Sender<()>),
    Stop,
}

/// One memoized close gate.
#[derive(Debug, Default)]
struct CloseGate {
    running: AtomicBool,
    done: Mutex<bool>,
    cv: Condvar,
}

impl CloseGate {
    fn wait(&self) {
        let mut done = crate::sync::lock(&self.done);
        while !*done {
            done = crate::sync::wait(&self.cv, done);
        }
        drop(done);
    }

    fn finish(&self) {
        let mut done = crate::sync::lock(&self.done);
        *done = true;
        drop(done);
        self.cv.notify_all();
    }
}

/// One ACP session.
pub struct Session {
    id: String,
    link: Arc<dyn Link>,
    conn: Arc<Connection>,
    /// The session's model control.
    pub model: Arc<ModelControl>,
    watch: Arc<Watch>,
    inflight: Mutex<Option<Arc<Inflight>>>,
    jobs: mpsc::Sender<Job>,
    worker: Mutex<Option<std::thread::JoinHandle<()>>>,
    closing: Mutex<Option<Arc<CloseGate>>>,
}

impl std::fmt::Debug for Session {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Session")
            .field("id", &self.id)
            .finish_non_exhaustive()
    }
}

impl Session {
    /// Builds one session and starts its update worker.
    #[must_use]
    pub fn new(
        id: String,
        link: Arc<dyn Link>,
        conn: Arc<Connection>,
        model: Arc<ModelControl>,
    ) -> Arc<Self> {
        let (tx, rx) = mpsc::channel();
        let session = Arc::new(Self {
            id,
            link,
            conn,
            model,
            watch: Watch::new(),
            inflight: Mutex::new(None),
            jobs: tx,
            worker: Mutex::new(None),
            closing: Mutex::new(None),
        });
        let worker_session = Arc::clone(&session);
        let spawned = std::thread::Builder::new()
            .name(format!("fr-acp:session-{}", session.id))
            .spawn(move || worker_session.run_worker(&rx));
        if let Ok(handle) = spawned {
            *crate::sync::lock(&session.worker) = Some(handle);
        }
        session
    }

    /// The session id.
    #[must_use]
    pub fn id(&self) -> &str {
        &self.id
    }

    /// The watch handle (the server's event mirror writes through it).
    #[must_use]
    pub const fn watch(&self) -> &Arc<Watch> {
        &self.watch
    }

    /// Queues one committed session event (never blocks the caller).
    pub fn push_event(&self, event: SessionEvent) {
        let _ = self.jobs.send(Job::Event(Box::new(event)));
    }

    /// Queues one configuration-change notification.
    pub fn push_config(&self, options: Vec<SessionConfigOption>) {
        let _ = self.jobs.send(Job::Config(options));
    }

    /// Waits until every update queued before this call was delivered.
    pub fn drain_updates(&self) {
        let (tx, rx) = mpsc::channel();
        if self.jobs.send(Job::Barrier(tx)).is_err() {
            return;
        }
        let _ = rx.recv();
    }

    /// The session worker: serial delivery of one session's updates in
    /// queue order.
    fn run_worker(&self, rx: &mpsc::Receiver<Job>) {
        while let Ok(job) = rx.recv() {
            match job {
                Job::Event(event) => self.deliver_event(&event),
                Job::Config(options) => {
                    self.deliver_update(&SessionUpdate::ConfigOptionUpdate {
                        config_options: options,
                    });
                }
                Job::Barrier(ack) => {
                    let _ = ack.send(());
                }
                Job::Stop => break,
            }
        }
    }

    /// Delivers one update, recording a transport failure on the active
    /// prompt (the dsh `outputError`) while the worker keeps its order.
    fn deliver_update(&self, update: &SessionUpdate) {
        if let Err(error) = self.conn.notify_update(&self.id, update) {
            if let Some(inflight) = crate::sync::lock(&self.inflight).as_ref() {
                inflight.record_output_error(format!("update delivery failed: {error}"));
            }
            warn(&format!("session update delivery failed: {error}"));
        }
    }

    /// Converts and delivers one committed event (contained failures).
    fn deliver_event(&self, event: &SessionEvent) {
        match &event.data {
            SessionEventData::AssistantMessage(data) => {
                match updates::assistant_updates(
                    self.link.as_ref(),
                    &self.id,
                    self.watch.context_window(),
                    data,
                ) {
                    Ok(list) => {
                        for update in list {
                            self.deliver_update(&update);
                        }
                    }
                    Err(error) => {
                        if let Some(inflight) = crate::sync::lock(&self.inflight).as_ref() {
                            inflight.record_output_error(error.message.clone());
                        }
                        warn(&format!(
                            "assistant output conversion failed: {}",
                            error.message
                        ));
                    }
                }
            }
            SessionEventData::ToolCall(data) => {
                let update = updates::tool_call_update(data);
                self.deliver_update(&update);
            }
            SessionEventData::ToolResult(data) => {
                match updates::tool_result_update(self.link.as_ref(), data) {
                    Ok(update) => self.deliver_update(&update),
                    Err(error) => {
                        warn(&format!(
                            "tool-result update delivery failed: {}",
                            error.message
                        ));
                    }
                }
            }
            _ => {}
        }
    }

    /// Whether the session's agent is still live in this process.
    fn agent_live(&self) -> bool {
        self.link
            .require(
                agent::SERVICE_NAME,
                agent::METHOD_LIVE,
                &json!({ "sessionId": self.id }),
            )
            .ok()
            .and_then(|reply| reply.get("live").and_then(Value::as_bool))
            .unwrap_or(false)
    }

    /// Reads the authoritative turn ending from the live log when the
    /// event mirror has not delivered it yet. The `session/event` mirror
    /// is an asynchronous outbound lane, so the synchronous `agent/status`
    /// idle flip can overtake the `turn/end` notification; dsh's
    /// in-process event bus orders the two, and this read restores that
    /// ordering deterministically. Only endings past the prompt's activity
    /// baseline count as this prompt's turn.
    fn log_turn_end_reason(&self, baseline: u64) -> Option<TurnEndReason> {
        let reply = self
            .link
            .require(
                session_persistence::SERVICE_NAME,
                session_persistence::METHOD_SESSION_READ,
                &json!({ "id": self.id }),
            )
            .ok()?;
        let events = reply.get("events")?.as_array()?;
        for value in events.iter().rev() {
            let Ok(event) = serde_json::from_value::<SessionEvent>(value.clone()) else {
                continue;
            };
            if event.seq.get() <= baseline {
                continue;
            }
            if let SessionEventData::TurnEnd(data) = event.data {
                return Some(data.reason);
            }
        }
        None
    }

    /// The newest event seq the live log already holds (the mirror
    /// catch-up target).
    fn log_tail_seq(&self) -> Option<u64> {
        let reply = self
            .link
            .require(
                session_persistence::SERVICE_NAME,
                session_persistence::METHOD_SESSION_READ,
                &json!({ "id": self.id }),
            )
            .ok()?;
        reply
            .get("events")?
            .as_array()?
            .last()?
            .get("seq")
            .and_then(Value::as_u64)
    }

    /// Waits until the watch consumed every event the log already holds:
    /// settlement must not read the turn ending or drain the update queue
    /// before the asynchronous mirror lane catches up with the log.
    fn sync_mirror(&self, seen: &mut u64, cancelled: &dyn Fn() -> bool) {
        let Some(target) = self.log_tail_seq() else {
            return;
        };
        while self.watch.snapshot().seq < target {
            if cancelled() || self.watch.snapshot().closed {
                return;
            }
            *seen = self.watch.wait_advance(*seen, cancelled);
        }
    }

    /// Sends the agent cancellation (the dsh `agent.cancel({kind:'user'})`).
    fn cancel_agent(&self) -> Result<(), String> {
        self.link
            .require(
                agent::SERVICE_NAME,
                agent::METHOD_CANCEL,
                &json!({
                    "sessionId": self.id,
                    "cause": { "kind": "user" },
                    "keepInbox": false,
                }),
            )
            .map(|_| ())
    }

    /// Cancels the active prompt, or autonomous work when none exists.
    pub fn cancel(&self) {
        let inflight = crate::sync::lock(&self.inflight).clone();
        match inflight {
            Some(inflight) => {
                inflight.cancel();
                self.watch.wake();
                if inflight.message_queued.load(Ordering::Acquire) {
                    let _ = self.cancel_agent();
                }
            }
            None => {
                let _ = self.cancel_agent();
            }
        }
    }

    /// The session's attribute guard: a closing session refuses new
    /// work (the dsh `assertActive`).
    fn assert_active(&self) -> Result<(), AcpError> {
        if crate::sync::lock(&self.closing).is_some() {
            return Err(AcpError::invalid(format!(
                "session is closing: {}",
                self.id
            )));
        }
        Ok(())
    }

    /// The complete configuration-option state.
    ///
    /// # Errors
    ///
    /// Returns the catalog failure as an internal error.
    pub fn config_options(&self) -> Result<Vec<SessionConfigOption>, AcpError> {
        self.assert_active()?;
        self.model.options().map_err(AcpError::internal)
    }

    /// Applies one configuration option to later turns and answers the
    /// complete resulting state.
    ///
    /// # Errors
    ///
    /// Returns the caller-correctable configuration refusal as invalid
    /// params.
    pub fn set_config(
        &self,
        config_id: &str,
        value: &Value,
    ) -> Result<Vec<SessionConfigOption>, AcpError> {
        self.assert_active()?;
        self.model.set(config_id, value)
    }

    /// Admits one prompt, drives it to settlement, and answers the
    /// correlated stop reason.
    ///
    /// # Errors
    ///
    /// Returns the admission or settlement failure.
    pub fn prompt(
        &self,
        blocks: &[fr_wire::acp::AcpContentBlock],
        image_enabled: bool,
        token: &RequestToken,
    ) -> Result<StopReason, AcpError> {
        self.assert_active()?;
        {
            let mut slot = crate::sync::lock(&self.inflight);
            if slot.is_some() {
                return Err(AcpError::invalid(
                    "a prompt is already in flight for this session",
                ));
            }
            *slot = Some(Arc::new(Inflight::new()));
        }
        let Some(inflight) = crate::sync::lock(&self.inflight).clone() else {
            return Err(AcpError::internal("the prompt slot vanished"));
        };
        let watch = Arc::clone(&self.watch);
        token.set_waker(Arc::new(move || watch.wake()));
        let cancelled = || token.is_cancelled() || inflight.is_cancelled();
        let baseline = self.watch.snapshot().seq;
        let admission = (|| {
            if !self.agent_live() {
                return Err(AcpError::internal(
                    "prompt was not queued: the agent was disposed outside the bridge",
                ));
            }
            // Only an image prompt needs the admission route check; a text
            // prompt avoids the projection read entirely.
            let selection = if blocks
                .iter()
                .any(|block| matches!(block, fr_wire::acp::AcpContentBlock::Image { .. }))
            {
                if cancelled() {
                    return Ok(Vec::new());
                }
                self.model.current().map_err(|error| {
                    AcpError::internal(format!(
                        "the current model selection could not be read: {error}"
                    ))
                })?
            } else {
                None
            };
            let content = admit_prompt(
                self.link.as_ref(),
                selection.as_ref(),
                blocks,
                image_enabled,
                &cancelled,
            )?;
            if cancelled() {
                return Ok(Vec::new());
            }
            if !self.agent_live() {
                return Err(AcpError::internal(
                    "prompt was not queued: the agent was disposed outside the bridge",
                ));
            }
            Ok(content)
        })();
        let content = match admission {
            Ok(content) => content,
            Err(error) => {
                inflight.finish_admission();
                *crate::sync::lock(&self.inflight) = None;
                return Err(error);
            }
        };
        if !cancelled() && !content.is_empty() {
            let message = json!({
                "role": "user",
                "id": Uuid::new_v4().to_string(),
                "content": content,
                "source": { "kind": "user" },
            });
            let payload = json!({ "sessionId": self.id, "message": message });
            if let Err(error) =
                self.link
                    .require(agent::SERVICE_NAME, agent::METHOD_FOLLOWUP, &payload)
            {
                inflight.finish_admission();
                *crate::sync::lock(&self.inflight) = None;
                return Err(AcpError::internal(format!(
                    "prompt was not queued: {error}"
                )));
            }
            inflight.message_queued.store(true, Ordering::Release);
        }
        inflight.finish_admission();
        if cancelled() {
            let reason = self.settle_cancelled(&inflight);
            *crate::sync::lock(&self.inflight) = None;
            return Ok(reason);
        }
        let result = self.settle(&inflight, baseline, &cancelled);
        *crate::sync::lock(&self.inflight) = None;
        result
    }

    /// Waits for the activity this prompt started (a Running flip or a
    /// seq advance), then for the idle/no-children/seq-stable state, and
    /// answers the terminal stop reason.
    fn settle(
        &self,
        inflight: &Inflight,
        baseline: u64,
        cancelled: &dyn Fn() -> bool,
    ) -> Result<StopReason, AcpError> {
        let mut seen = self.watch.epoch();
        loop {
            if cancelled() {
                return Ok(self.settle_cancelled(inflight));
            }
            let snapshot = self.watch.snapshot();
            if snapshot.running || snapshot.seq > baseline || snapshot.closed {
                break;
            }
            seen = self.watch.wait_advance(seen, cancelled);
        }
        loop {
            if cancelled() || self.watch.snapshot().closed {
                return Ok(self.settle_cancelled(inflight));
            }
            // Wait for idle.
            loop {
                let snapshot = self.watch.snapshot();
                if !snapshot.running || snapshot.closed || cancelled() {
                    break;
                }
                seen = self.watch.wait_advance(seen, cancelled);
            }
            if cancelled() || self.watch.snapshot().closed {
                return Ok(self.settle_cancelled(inflight));
            }
            let idle_seq = self.watch.snapshot().seq;
            let children = self.children_progressing();
            if cancelled() {
                return Ok(self.settle_cancelled(inflight));
            }
            let snapshot = self.watch.snapshot();
            if children || snapshot.running || snapshot.seq != idle_seq {
                seen = self.watch.wait_advance(seen, cancelled);
                continue;
            }
            // The `session/event` mirror is an asynchronous outbound lane,
            // so the idle status can overtake events the log already
            // committed. Deliver everything up to the log tail first, then
            // drain the updates those events queued.
            self.sync_mirror(&mut seen, cancelled);
            // Every update queued before this point delivers in order.
            self.drain_updates();
            let snapshot = self.watch.snapshot();
            if cancelled() || (!snapshot.running && snapshot.seq == idle_seq) {
                if cancelled() {
                    return Ok(self.settle_cancelled(inflight));
                }
                break;
            }
        }
        if let Some(error) = inflight.output_error() {
            return Err(AcpError::internal(format!(
                "assistant output delivery failed: {error}"
            )));
        }
        if let Some(message) = self.watch.agent_error() {
            return Err(AcpError::internal(format!("turn failed: {message}")));
        }
        match self
            .watch
            .end_reason()
            .or_else(|| self.log_turn_end_reason(baseline))
        {
            None => Ok(StopReason::Cancelled),
            Some(TurnEndReason::Known(TurnEndReasonKind::Error { error })) => Err(
                AcpError::internal(format!("turn failed: {}", error.message)),
            ),
            Some(reason) => Ok(crate::codec::turn_end_to_stop_reason(&reason)),
        }
    }

    /// Completes a cancelled prompt: wait for the cancelled activity to
    /// reach idle (the dsh `cancellationDone`), drain the updates queued
    /// so far, and report `cancelled`.
    fn settle_cancelled(&self, inflight: &Inflight) -> StopReason {
        if inflight.message_queued.load(Ordering::Acquire) {
            // The cancellation completion waits for the cancelled activity
            // itself to reach idle (the dsh `cancellationDone`), regardless
            // of the already-set cancellation flag.
            let mut seen = self.watch.epoch();
            loop {
                let snapshot = self.watch.snapshot();
                if !snapshot.running || snapshot.closed {
                    break;
                }
                seen = self.watch.wait_advance(seen, &|| false);
            }
        }
        self.drain_updates();
        StopReason::Cancelled
    }

    /// Whether any descendant of this session is still progressing (the
    /// advisory, fail-soft dsh `subagents?.waitForChildren`).
    fn children_progressing(&self) -> bool {
        self.link
            .require(
                subagents::SERVICE_NAME,
                subagents::METHOD_WAIT_FOR_CHILDREN,
                &json!({ "sessionId": self.id }),
            )
            .ok()
            .and_then(|reply| reply.get("progressing").and_then(Value::as_bool))
            .unwrap_or(false)
    }

    /// Cancels, drains, flushes, and disposes this session exactly once
    /// (the dsh `AcpSession.close` order).
    ///
    /// # Errors
    ///
    /// Returns the joined teardown failures.
    pub fn close(&self, detail: &str) -> Result<(), String> {
        let existing = crate::sync::lock(&self.closing).as_ref().map(Arc::clone);
        let gate = existing.unwrap_or_else(|| {
            let gate = Arc::new(CloseGate::default());
            *crate::sync::lock(&self.closing) = Some(Arc::clone(&gate));
            gate
        });
        if gate.running.swap(true, Ordering::AcqRel) {
            gate.wait();
            return Ok(());
        }
        let result = self.close_once(detail);
        gate.finish();
        result
    }

    /// The single close body.
    fn close_once(&self, _detail: &str) -> Result<(), String> {
        let mut failures: Vec<String> = Vec::new();
        let inflight = crate::sync::lock(&self.inflight).clone();
        if let Some(inflight) = &inflight {
            inflight.cancel();
            self.watch.wake();
            if inflight.message_queued.load(Ordering::Acquire)
                && let Err(error) = self.cancel_agent()
            {
                warn(&format!("agent cancel failed: {error}"));
            }
        }
        if inflight.is_none()
            && let Err(error) = self.cancel_agent()
        {
            warn(&format!("agent cancel failed: {error}"));
        }
        if let Some(inflight) = &inflight {
            inflight.wait_admission();
        }
        // The activity drain: wait for idle, then for the queued updates.
        let mut seen = self.watch.epoch();
        loop {
            let snapshot = self.watch.snapshot();
            if !snapshot.running || snapshot.closed {
                break;
            }
            seen = self.watch.wait_advance(seen, &|| false);
        }
        self.drain_updates();
        if let Err(error) = self.link.require(
            subagents::SERVICE_NAME,
            subagents::METHOD_DRAIN_DESCENDANTS,
            &json!({ "sessionIds": [self.id] }),
        ) {
            warn(&format!("subagent teardown failed: {error}"));
            failures.push(format!("subagent teardown failed: {error}"));
        }
        if let Err(error) = self.link.require(
            fr_wire::services::session_persistence::SERVICE_NAME,
            fr_wire::services::session_persistence::METHOD_SESSION_FLUSH,
            &json!({ "id": self.id }),
        ) {
            failures.push(format!("ACP session persistence flush failed: {error}"));
        }
        if let Err(error) = self.link.require(
            agent::SERVICE_NAME,
            agent::METHOD_DISPOSE,
            &json!({ "sessionId": self.id }),
        ) {
            failures.push(format!("session dispose failed: {error}"));
        }
        // The session scope teardown releases this session's dynamic MCP
        // servers (the Q1A close contract); the mount side is idempotent
        // for an unknown session, so a repeated close is safe.
        if let Err(error) = self.link.require(
            mcp::SERVICE_NAME,
            mcp::METHOD_UNMOUNT,
            &json!({ "sessionId": self.id }),
        ) {
            failures.push(format!("session MCP unmount failed: {error}"));
        }
        // The worker drains its queue and stops.
        let _ = self.jobs.send(Job::Stop);
        self.watch.close();
        let worker = crate::sync::lock(&self.worker).take();
        if let Some(worker) = worker {
            let _ = worker.join();
        }
        if failures.is_empty() {
            Ok(())
        } else {
            Err(failures.join("; "))
        }
    }

    /// Decodes one bus `session/event` payload into this session's
    /// queue and watch (never blocks: the `on_event` foreign entry only
    /// enqueues).
    pub fn on_session_event(&self, event: SessionEvent) {
        self.watch.note_event(&event);
        match &event.data {
            SessionEventData::AssistantMessage(_)
            | SessionEventData::ToolCall(_)
            | SessionEventData::ToolResult(_) => self.push_event(event),
            _ => {}
        }
    }
}

/// Extracts the assistant message blocks and identity from one wire
/// message (the update projection's input).
#[must_use]
pub fn message_content(
    message: &Message,
) -> (&str, &[fr_wire::content::ContentBlock], Option<bool>) {
    match message {
        Message::Known(known) => (known.id().as_str(), known.content(), known.is_error()),
        Message::Other(_) => ("", &[], None),
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;
    use std::sync::mpsc;
    use std::time::Duration;

    use fr_wire::SessionSeq;
    use fr_wire::acp::{AcpContentBlock, Id, StopReason};
    use fr_wire::content::RawObject;
    use fr_wire::event::{
        AssistantMessageData, SessionEvent, SessionEventData, TurnEndData, TurnEndReason,
        TurnEndReasonKind, TurnStartData,
    };
    use fr_wire::services::{agent, mcp, session_persistence, session_projections, subagents};
    use serde_json::json;

    use super::Session;
    use crate::engine::{Connection, LineWriter, RecordingWriter, RequestToken};
    use crate::link::{Link, ScriptedLink};
    use crate::model_control::ModelControl;

    /// One scripted host: live agent, an observable followup, and every
    /// close-path face.
    fn host() -> (Arc<ScriptedLink>, mpsc::Receiver<()>) {
        let (tx, rx) = mpsc::channel();
        let link = ScriptedLink::new(move |service, method, _payload| match (service, method) {
            (agent::SERVICE_NAME, agent::METHOD_LIVE) => Ok(json!({"live": true})),
            (agent::SERVICE_NAME, agent::METHOD_FOLLOWUP) => {
                let _ = tx.send(());
                Ok(json!({"queued": true}))
            }
            (
                agent::SERVICE_NAME,
                agent::METHOD_CANCEL | agent::METHOD_DISPOSE | agent::METHOD_SET_OPTIONS,
            )
            | (subagents::SERVICE_NAME, subagents::METHOD_DRAIN_DESCENDANTS)
            | (mcp::SERVICE_NAME, mcp::METHOD_UNMOUNT) => Ok(json!({})),
            (subagents::SERVICE_NAME, subagents::METHOD_WAIT_FOR_CHILDREN) => {
                Ok(json!({"progressing": false}))
            }
            (session_persistence::SERVICE_NAME, session_persistence::METHOD_SESSION_FLUSH) => {
                Ok(json!({"participated": true}))
            }
            (session_projections::SERVICE_NAME, session_projections::METHOD_STATE_OF) => {
                Ok(json!({}))
            }
            _ => Err(format!("unscripted {service}/{method}")),
        });
        (link, rx)
    }

    fn session(link: Arc<ScriptedLink>) -> (Arc<Session>, Arc<RecordingWriter>, Arc<ScriptedLink>) {
        let writer = RecordingWriter::new();
        let line_writer: Arc<dyn LineWriter> = Arc::clone(&writer) as Arc<dyn LineWriter>;
        let connection = Arc::new(Connection::new(line_writer));
        let service: Arc<dyn Link> = Arc::clone(&link) as Arc<dyn Link>;
        let model = Arc::new(ModelControl::new(
            Arc::clone(&service),
            "s1".to_owned(),
            None,
        ));
        let session = Session::new("s1".to_owned(), service, connection, model);
        (session, writer, link)
    }

    fn event(seq: u64, data: SessionEventData) -> SessionEvent {
        SessionEvent {
            seq: SessionSeq::new(seq).expect("safe seq"),
            time: i64::try_from(seq).unwrap_or(0),
            data,
            ignorable: None,
            surface_op: None,
            source_event_seqs: None,
        }
    }

    fn assistant(seq: u64, text: &str) -> SessionEvent {
        let message = serde_json::from_value(json!({
            "role": "assistant",
            "id": "m1",
            "content": [{"type": "text", "text": text}],
            "source": {"kind": "model", "provider": "p", "model": "m"},
        }))
        .expect("assistant message");
        event(
            seq,
            SessionEventData::AssistantMessage(AssistantMessageData {
                turn: 1,
                step: 1,
                message,
                stream: Vec::new(),
                usage: None,
                interrupted: None,
                extra: RawObject::new(),
            }),
        )
    }

    fn turn_end(seq: u64) -> SessionEvent {
        event(
            seq,
            SessionEventData::TurnEnd(TurnEndData {
                turn: 1,
                reason: TurnEndReason::Known(TurnEndReasonKind::Completed),
                extra: RawObject::new(),
            }),
        )
    }

    fn prompt(
        session: &Arc<Session>,
    ) -> (
        std::thread::JoinHandle<Result<StopReason, crate::error::AcpError>>,
        Arc<RequestToken>,
    ) {
        let token = Arc::new(RequestToken::new(Id::Number(0.into())));
        let worker_session = Arc::clone(session);
        let worker_token = Arc::clone(&token);
        let handle = std::thread::spawn(move || {
            worker_session.prompt(
                &[AcpContentBlock::Text {
                    text: "hello".to_owned(),
                }],
                false,
                &worker_token,
            )
        });
        (handle, token)
    }

    #[test]
    fn prompt_settles_end_turn_and_delivers_the_assistant_update() {
        let (link, followups) = host();
        let (session, writer, _link) = session(link);
        let (handle, _token) = prompt(&session);
        followups
            .recv_timeout(Duration::from_secs(2))
            .expect("the followup reached the agent");
        session.watch().apply_status("running");
        session.on_session_event(event(
            1,
            SessionEventData::TurnStart(TurnStartData {
                turn: 1,
                extra: RawObject::new(),
            }),
        ));
        session.on_session_event(assistant(2, "hi"));
        session.on_session_event(turn_end(3));
        session.watch().apply_status("idle");
        let reason = handle.join().expect("prompt thread").expect("settled");
        assert_eq!(reason, StopReason::EndTurn);
        session.drain_updates();
        let lines = writer.lines();
        assert!(
            lines
                .iter()
                .any(|line| line.contains("agent_message_chunk")),
            "{lines:?}"
        );
        assert!(
            lines.iter().any(|line| line.contains("\"text\":\"hi\"")),
            "{lines:?}"
        );
        session.close("test close").expect("close");
    }

    #[test]
    fn a_turn_that_finishes_before_settlement_still_settles() {
        let (link, followups) = host();
        let (session, _writer, _link) = session(link);
        let (handle, _token) = prompt(&session);
        followups
            .recv_timeout(Duration::from_secs(2))
            .expect("the followup reached the agent");
        // The whole turn lands before the settlement loop observes it.
        session.watch().apply_status("running");
        session.on_session_event(turn_end(1));
        session.watch().apply_status("idle");
        let reason = handle.join().expect("prompt thread").expect("settled");
        assert_eq!(reason, StopReason::EndTurn);
        session.close("test close").expect("close");
    }

    #[test]
    fn cancel_settles_the_cancelled_reason_and_releases_the_slot() {
        let (link, followups) = host();
        let (session, _writer, _link) = session(link);
        let (handle, _token) = prompt(&session);
        followups
            .recv_timeout(Duration::from_secs(2))
            .expect("the followup reached the agent");
        session.watch().apply_status("running");
        session.cancel();
        session.watch().apply_status("idle");
        let reason = handle.join().expect("prompt thread").expect("cancelled");
        assert_eq!(reason, StopReason::Cancelled);
        session.close("test close").expect("close");
    }

    #[test]
    fn a_second_prompt_is_refused_while_one_is_in_flight() {
        let (link, followups) = host();
        let (session, _writer, _link) = session(link);
        let (handle, _token) = prompt(&session);
        followups
            .recv_timeout(Duration::from_secs(2))
            .expect("the followup reached the agent");
        let token = RequestToken::new(Id::Number(1.into()));
        let error = session
            .prompt(
                &[AcpContentBlock::Text {
                    text: "second".to_owned(),
                }],
                false,
                &token,
            )
            .expect_err("in-flight refusal");
        assert!(error.invalid);
        assert_eq!(
            error.message,
            "a prompt is already in flight for this session"
        );
        session.cancel();
        let _ = handle.join();
        session.close("test close").expect("close");
    }

    #[test]
    fn close_cancels_drains_flushes_and_disposes_in_order() {
        let (link, _followups) = host();
        let (session, _writer, recorded) = session(link);
        session.close("test close").expect("close");
        let calls: Vec<(String, u32)> = recorded
            .calls()
            .into_iter()
            .map(|(service, method, _)| (service, method))
            .collect();
        assert_eq!(
            calls,
            vec![
                (agent::SERVICE_NAME.to_owned(), agent::METHOD_CANCEL),
                (
                    subagents::SERVICE_NAME.to_owned(),
                    subagents::METHOD_DRAIN_DESCENDANTS
                ),
                (
                    session_persistence::SERVICE_NAME.to_owned(),
                    session_persistence::METHOD_SESSION_FLUSH
                ),
                (agent::SERVICE_NAME.to_owned(), agent::METHOD_DISPOSE),
                (mcp::SERVICE_NAME.to_owned(), mcp::METHOD_UNMOUNT),
            ]
        );
    }

    #[test]
    fn close_unmounts_only_the_closing_session() {
        let (link, _followups) = host();
        let (first, _writer, recorded) = session(link);
        let writer = RecordingWriter::new();
        let line_writer: Arc<dyn LineWriter> = Arc::clone(&writer) as Arc<dyn LineWriter>;
        let connection = Arc::new(Connection::new(line_writer));
        let service: Arc<dyn Link> = Arc::clone(&recorded) as Arc<dyn Link>;
        let second = Session::new(
            "s2".to_owned(),
            Arc::clone(&service),
            connection,
            Arc::new(ModelControl::new(service, "s2".to_owned(), None)),
        );
        first.close("test close").expect("close");
        second.close("test close").expect("close");
        let unmounted: Vec<String> = recorded
            .calls()
            .into_iter()
            .filter(|(service, method, _)| {
                service == mcp::SERVICE_NAME && *method == mcp::METHOD_UNMOUNT
            })
            .map(|(_, _, payload)| payload["sessionId"].as_str().unwrap_or_default().to_owned())
            .collect();
        assert_eq!(unmounted, vec!["s1".to_owned(), "s2".to_owned()]);
    }

    /// A writer that refuses every line (the client-gone arm).
    #[derive(Debug)]
    struct RefusingWriter;

    impl LineWriter for RefusingWriter {
        fn write_line(&self, _line: &str) -> Result<(), String> {
            Err("the client refused the update".to_owned())
        }
    }

    #[test]
    fn an_update_delivery_failure_fails_the_settlement_with_the_output_error() {
        let (link, followups) = host();
        let connection = Arc::new(Connection::new(Arc::new(RefusingWriter)));
        let service: Arc<dyn Link> = Arc::clone(&link) as Arc<dyn Link>;
        let model = Arc::new(ModelControl::new(
            Arc::clone(&service),
            "s1".to_owned(),
            None,
        ));
        let session = Session::new("s1".to_owned(), service, connection, model);
        let (handle, _token) = prompt(&session);
        followups
            .recv_timeout(Duration::from_secs(2))
            .expect("the followup reached the agent");
        session.watch().apply_status("running");
        session.on_session_event(event(
            1,
            SessionEventData::TurnStart(TurnStartData {
                turn: 1,
                extra: RawObject::new(),
            }),
        ));
        session.on_session_event(assistant(2, "hi"));
        session.drain_updates();
        session.on_session_event(turn_end(3));
        session.watch().apply_status("idle");
        let error = handle
            .join()
            .expect("the prompt thread")
            .expect_err("an undelivered assistant update fails the settlement");
        assert!(
            error.message.contains("assistant output delivery failed"),
            "{error:?}"
        );
        session.close("test close").expect("close");
    }

    #[test]
    fn two_sessions_prompt_concurrently_on_one_connection() {
        let (tx, rx) = mpsc::channel();
        let link = ScriptedLink::new(move |service, method, payload| match (service, method) {
            (agent::SERVICE_NAME, agent::METHOD_LIVE) => Ok(json!({ "live": true })),
            (agent::SERVICE_NAME, agent::METHOD_FOLLOWUP) => {
                let _ = tx.send(payload["sessionId"].as_str().unwrap_or_default().to_owned());
                Ok(json!({ "queued": true }))
            }
            (
                agent::SERVICE_NAME,
                agent::METHOD_CANCEL | agent::METHOD_DISPOSE | agent::METHOD_SET_OPTIONS,
            )
            | (subagents::SERVICE_NAME, subagents::METHOD_DRAIN_DESCENDANTS)
            | (mcp::SERVICE_NAME, mcp::METHOD_UNMOUNT) => Ok(json!({})),
            (subagents::SERVICE_NAME, subagents::METHOD_WAIT_FOR_CHILDREN) => {
                Ok(json!({ "progressing": false }))
            }
            (session_persistence::SERVICE_NAME, session_persistence::METHOD_SESSION_FLUSH) => {
                Ok(json!({ "participated": true }))
            }
            (session_projections::SERVICE_NAME, session_projections::METHOD_STATE_OF) => {
                Ok(json!({}))
            }
            _ => Err(format!("unscripted {service}/{method}")),
        });
        let writer = RecordingWriter::new();
        let line_writer: Arc<dyn LineWriter> = Arc::clone(&writer) as Arc<dyn LineWriter>;
        let connection = Arc::new(Connection::new(line_writer));
        let service: Arc<dyn Link> = Arc::clone(&link) as Arc<dyn Link>;
        let first = Session::new(
            "s1".to_owned(),
            Arc::clone(&service),
            Arc::clone(&connection),
            Arc::new(ModelControl::new(
                Arc::clone(&service),
                "s1".to_owned(),
                None,
            )),
        );
        let second = Session::new(
            "s2".to_owned(),
            Arc::clone(&service),
            Arc::clone(&connection),
            Arc::new(ModelControl::new(service, "s2".to_owned(), None)),
        );
        let (first_prompt, _first_token) = prompt(&first);
        let (second_prompt, _second_token) = prompt(&second);
        let mut seen = Vec::new();
        for _ in 0..2 {
            seen.push(
                rx.recv_timeout(Duration::from_secs(2))
                    .expect("both followups reach the agent"),
            );
        }
        seen.sort();
        assert_eq!(seen, vec!["s1".to_owned(), "s2".to_owned()]);
        second.watch().apply_status("running");
        second.on_session_event(event(
            1,
            SessionEventData::TurnStart(TurnStartData {
                turn: 1,
                extra: RawObject::new(),
            }),
        ));
        second.on_session_event(turn_end(2));
        second.watch().apply_status("idle");
        let reason = second_prompt
            .join()
            .expect("the second prompt thread")
            .expect("the second session settles");
        assert_eq!(reason, StopReason::EndTurn);
        assert!(
            !first_prompt.is_finished(),
            "the first session keeps running independently"
        );
        first.cancel();
        first.watch().apply_status("idle");
        let reason = first_prompt
            .join()
            .expect("the first prompt thread")
            .expect("the first session cancels");
        assert_eq!(reason, StopReason::Cancelled);
        first.close("test close").expect("close the first");
        second.close("test close").expect("close the second");
    }

    #[test]
    fn prompt_followup_carries_no_pinned_selection() {
        let (tx, rx) = mpsc::channel();
        let link = ScriptedLink::new(move |service, method, payload| match (service, method) {
            (agent::SERVICE_NAME, agent::METHOD_LIVE) => Ok(json!({ "live": true })),
            (agent::SERVICE_NAME, agent::METHOD_FOLLOWUP) => {
                let _ = tx.send(payload.clone());
                Ok(json!({ "queued": true }))
            }
            (
                agent::SERVICE_NAME,
                agent::METHOD_CANCEL | agent::METHOD_DISPOSE | agent::METHOD_SET_OPTIONS,
            )
            | (subagents::SERVICE_NAME, subagents::METHOD_DRAIN_DESCENDANTS)
            | (mcp::SERVICE_NAME, mcp::METHOD_UNMOUNT) => Ok(json!({})),
            (subagents::SERVICE_NAME, subagents::METHOD_WAIT_FOR_CHILDREN) => {
                Ok(json!({ "progressing": false }))
            }
            (session_persistence::SERVICE_NAME, session_persistence::METHOD_SESSION_FLUSH) => {
                Ok(json!({ "participated": true }))
            }
            (session_projections::SERVICE_NAME, session_projections::METHOD_STATE_OF) => {
                Ok(json!({
                    "state": {
                        "lastUsed": { "provider": "q", "model": "n" },
                        "pending": {
                            "provider": "q",
                            "model": "n",
                            "reasoningEffort": "low"
                        }
                    }
                }))
            }
            _ => Err(format!("unscripted {service}/{method}")),
        });
        let writer = RecordingWriter::new();
        let line_writer: Arc<dyn LineWriter> = Arc::clone(&writer) as Arc<dyn LineWriter>;
        let connection = Arc::new(Connection::new(line_writer));
        let service: Arc<dyn Link> = Arc::clone(&link) as Arc<dyn Link>;
        let model = Arc::new(ModelControl::new(
            Arc::clone(&service),
            "s1".to_owned(),
            None,
        ));
        let session = Session::new("s1".to_owned(), service, connection, model);
        let (handle, _token) = prompt(&session);
        let payload = rx
            .recv_timeout(Duration::from_secs(2))
            .expect("the followup reached the agent");
        assert!(
            payload.get("selection").is_none(),
            "the prompt does not pin its admitted selection: {payload}"
        );
        session.watch().apply_status("running");
        session.on_session_event(event(
            1,
            SessionEventData::TurnStart(TurnStartData {
                turn: 1,
                extra: RawObject::new(),
            }),
        ));
        session.on_session_event(turn_end(2));
        session.watch().apply_status("idle");
        let reason = handle.join().expect("prompt thread").expect("settled");
        assert_eq!(reason, StopReason::EndTurn);
        session.close("test close").expect("close");
    }
}
