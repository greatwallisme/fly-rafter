// Rust guideline compliant 2026-12-31
//! The session auto-resume service core (dsh
//! `session-auto-resume/src/index.ts` 1:1 over the fr service wire).
//!
//! One activation owns the in-memory view of the startup candidates, the
//! restoration queue, the settle flag, and three plugin-owned thread groups:
//! the serialized storage writer (marker, report, and settled writes), the
//! coordinator (bounded restoration workers plus the settle deadline), and
//! the restoration workers themselves. Every cross-plugin call runs on one of
//! those plugin-owned threads or during setup; the event listener only
//! updates memory and enqueues a marker write.

use std::collections::{HashMap, HashSet, VecDeque};
use std::sync::mpsc::{Receiver, Sender, SyncSender, channel, sync_channel};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};
use std::thread::JoinHandle;
use std::time::Duration;

use serde_json::{Map, Value, json};

use crate::domain::{
    CONTINUATION_TEXT, Config, Policy, ReportItem, ReportStatus, RunReport, RunningMarker,
    TurnState, UNFLUSHED_CODE, was_interrupted,
};

/// The services the driver consumes (the production implementation is in
/// [`crate::outbound`]; tests use a scripted double).
pub trait Seams: std::fmt::Debug + Send + Sync {
    /// Persists one running marker (overwrite).
    fn put_marker(&self, session: &str, marker: &RunningMarker) -> Result<(), String>;
    /// Deletes one running marker.
    fn delete_marker(&self, session: &str) -> Result<(), String>;
    /// Writes the global `settled` flag.
    fn set_settled(&self, settled: bool) -> Result<(), String>;
    /// Persists one run report.
    fn put_run(&self, run_id: &str, report: &RunReport) -> Result<(), String>;
    /// Deletes one run report.
    fn delete_run(&self, run_id: &str) -> Result<(), String>;
    /// The live Agent status when the Session is live, or `None` when cold or
    /// unreadable (dsh `agents.get(id)?.status`).
    fn agent_status(&self, session: &str) -> Option<String>;
    /// Resolves one Session's Agent (live, or resumed from the stored log).
    fn resolve_agent(&self, session: &str) -> Result<(), ResolveError>;
    /// Folds one Session's log through the turn projection.
    fn turn_state(&self, session: &str) -> Result<TurnState, String>;
    /// Reads the Session's current title (for a marker written at turn start).
    fn session_title(&self, session: &str) -> Option<String>;
    /// Whether the Session header carries `origin: "subagent"`.
    fn is_subagent(&self, session: &str) -> Result<bool, String>;
    /// Queues the continuation message as a follow-up turn.
    fn followup(&self, session: &str, message: &Value) -> Result<(), String>;
    /// Flushes the Session log; `Ok(false)` means persistence did not
    /// acknowledge the flush.
    fn flush(&self, session: &str) -> Result<bool, String>;
    /// Emits one warning diagnostic.
    fn warn(&self, message: &str);
    /// Epoch milliseconds.
    fn now_ms(&self) -> i64;
}

/// Why resolving one Session's Agent failed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ResolveError {
    /// The Session no longer exists (forgotten without a report item).
    NotFound(String),
    /// A failure carrying a stable `RemoteError` code (`session/agent-busy`,
    /// `session/writer-held`).
    Coded {
        /// The stable code.
        code: String,
        /// The English diagnostic.
        message: String,
    },
    /// A failure without a stable code.
    Uncoded(String),
}

/// The durable state loaded from the `session_auto_resume` domain before the
/// service starts (the startup scan reads markers only, never logs).
#[derive(Debug, Clone, Default)]
pub struct LoadedState {
    /// The previous process's global `settled` flag.
    pub settled: bool,
    /// The `running` markers in table order.
    pub markers: Vec<(String, RunningMarker)>,
    /// The `runs` reports in table order.
    pub runs: Vec<(String, RunReport)>,
}

/// The model-visible continuation message for one resumed Session.
pub fn continuation_message(message_id: &str) -> Value {
    json!({
        "role": "user",
        "id": message_id,
        "content": [{ "type": "text", "text": CONTINUATION_TEXT }],
        "source": { "kind": "session-auto-resume" },
    })
}

/// The candidate progress status (dsh `SessionAutoResumeStatus`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Status {
    AwaitingDecision,
    Queued,
    Resuming,
    Resumed,
    Failed,
}

impl Status {
    const fn as_str(self) -> &'static str {
        match self {
            Self::AwaitingDecision => "awaiting-decision",
            Self::Queued => "queued",
            Self::Resuming => "resuming",
            Self::Resumed => "resumed",
            Self::Failed => "failed",
        }
    }

    const fn is_terminal(self) -> bool {
        matches!(self, Self::Resumed | Self::Failed)
    }
}

/// One startup candidate in the view.
#[derive(Debug, Clone)]
struct Item {
    session_id: String,
    title: Option<String>,
    status: Status,
    error: Option<String>,
    error_code: Option<String>,
}

impl Item {
    fn new(session_id: &str, title: Option<String>, status: Status) -> Self {
        Self {
            session_id: session_id.to_owned(),
            title,
            status,
            error: None,
            error_code: None,
        }
    }

    fn to_value(&self) -> Value {
        let mut map = Map::new();
        map.insert(
            "sessionId".to_owned(),
            Value::String(self.session_id.clone()),
        );
        if let Some(title) = &self.title {
            map.insert("title".to_owned(), Value::String(title.clone()));
        }
        map.insert(
            "status".to_owned(),
            Value::String(self.status.as_str().to_owned()),
        );
        if let Some(error) = &self.error {
            map.insert("error".to_owned(), Value::String(error.clone()));
        }
        if let Some(code) = &self.error_code {
            map.insert("errorCode".to_owned(), Value::String(code.clone()));
        }
        Value::Object(map)
    }

    fn report_item(&self) -> Option<ReportItem> {
        let status = match self.status {
            Status::Resumed => ReportStatus::Resumed,
            Status::Failed => ReportStatus::Failed,
            _ => return None,
        };
        Some(ReportItem {
            session_id: self.session_id.clone(),
            title: self.title.clone(),
            status,
            error: self.error.clone(),
            error_code: self.error_code.clone(),
        })
    }
}

/// One unclosed report of an earlier Host run.
#[derive(Debug, Clone)]
struct EarlierRun {
    run_id: String,
    started_at: i64,
    items: Vec<ReportItem>,
}

impl EarlierRun {
    fn to_value(&self) -> Value {
        json!({
            "runId": self.run_id,
            "startedAt": self.started_at,
            "items": self.items.iter().map(ReportItem::to_value).collect::<Vec<_>>(),
        })
    }
}

#[derive(Debug)]
struct Inner {
    previous_run: &'static str,
    started_at: i64,
    run_id: String,
    items: Vec<Item>,
    earlier: Vec<EarlierRun>,
    queue: VecDeque<String>,
    active: usize,
    continued: HashSet<String>,
    titles: HashMap<String, String>,
    stopping: bool,
    version: u64,
    settled_persisted: bool,
    deadline_ms: Option<i64>,
}

#[derive(Debug)]
enum MarkerOp {
    StartTurn { session: String },
    TurnEnd { session: String },
    Title { session: String, title: String },
    DecideResume { session: String },
    Delete { session: String },
}

#[derive(Debug)]
enum RunOp {
    Save {
        run_id: String,
        report: Option<RunReport>,
    },
    Delete {
        run_id: String,
    },
}

#[derive(Debug)]
enum WriterJob {
    Marker(MarkerOp),
    Run(RunOp),
    SetSettled { value: bool, reply: SyncSender<()> },
}

#[derive(Debug)]
struct Shared {
    seams: Arc<dyn Seams>,
    config: Config,
    inner: Mutex<Inner>,
    cv: Condvar,
    arm_lock: Mutex<()>,
    writer_tx: Mutex<Option<Sender<WriterJob>>>,
    writer: Mutex<Option<JoinHandle<()>>>,
    coordinator: Mutex<Option<JoinHandle<()>>>,
    workers: Mutex<Vec<JoinHandle<()>>>,
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

impl Shared {
    fn publish_locked(&self, inner: &mut Inner) {
        inner.version = inner.version.saturating_add(1);
        self.cv.notify_all();
    }

    fn enqueue(&self, job: WriterJob) -> bool {
        {
            let inner = lock(&self.inner);
            if inner.stopping {
                return false;
            }
        }
        let sender = lock(&self.writer_tx).clone();
        sender.is_some_and(|sender| sender.send(job).is_ok())
    }

    fn set_settled_job(&self, value: bool) -> bool {
        let (reply, wait) = sync_channel(1);
        if !self.enqueue(WriterJob::SetSettled { value, reply }) {
            return false;
        }
        wait.recv().is_ok()
    }

    fn report_job(inner: &Inner) -> WriterJob {
        let items: Vec<ReportItem> = inner.items.iter().filter_map(Item::report_item).collect();
        let report = if items.is_empty() {
            None
        } else {
            Some(RunReport {
                started_at: inner.started_at,
                items,
            })
        };
        WriterJob::Run(RunOp::Save {
            run_id: inner.run_id.clone(),
            report,
        })
    }

    fn update_item(
        &self,
        session: &str,
        status: Status,
        error: Option<String>,
        error_code: Option<String>,
    ) {
        let job = {
            let mut inner = lock(&self.inner);
            let Some(position) = inner
                .items
                .iter()
                .position(|item| item.session_id == session)
            else {
                return;
            };
            let item = &mut inner.items[position];
            item.status = status;
            item.error = error;
            item.error_code = error_code;
            let job = status.is_terminal().then(|| Self::report_job(&inner));
            self.publish_locked(&mut inner);
            drop(inner);
            job
        };
        if let Some(job) = job {
            let _ = self.enqueue(job);
        }
    }

    fn remove_item(&self, session: &str) -> bool {
        let mut inner = lock(&self.inner);
        let before = inner.items.len();
        inner.items.retain(|item| item.session_id != session);
        inner.items.len() != before
    }

    fn forget(&self, session: &str) {
        self.remove_item(session);
        let _ = self.enqueue(WriterJob::Marker(MarkerOp::Delete {
            session: session.to_owned(),
        }));
    }

    fn title_for_marker(&self, session: &str) -> Option<String> {
        let cached = {
            let inner = lock(&self.inner);
            inner.titles.get(session).cloned()
        };
        if let Some(title) = cached {
            return Some(title);
        }
        let fetched = self.seams.session_title(session)?;
        {
            let mut inner = lock(&self.inner);
            inner.titles.insert(session.to_owned(), fetched.clone());
        }
        Some(fetched)
    }

    fn arm_settle(&self) -> bool {
        let _guard = lock(&self.arm_lock);
        let need_write = {
            let inner = lock(&self.inner);
            inner.settled_persisted
        };
        if need_write {
            if self.set_settled_job(false) {
                lock(&self.inner).settled_persisted = false;
            } else {
                return false;
            }
        }
        let now = self.seams.now_ms();
        {
            let mut inner = lock(&self.inner);
            if !inner.stopping {
                let settle_ms = i64::try_from(self.config.settle_ms).unwrap_or(i64::MAX);
                inner.deadline_ms = Some(now.saturating_add(settle_ms));
                self.cv.notify_all();
            }
            drop(inner);
        }
        true
    }

    fn fire_settle(&self) {
        let _guard = lock(&self.arm_lock);
        let due = {
            let inner = lock(&self.inner);
            !inner.stopping
                && inner
                    .deadline_ms
                    .is_some_and(|deadline| self.seams.now_ms() >= deadline)
        };
        if !due {
            return;
        }
        let stored = self.set_settled_job(true);
        let mut inner = lock(&self.inner);
        inner.deadline_ms = None;
        if stored {
            inner.settled_persisted = true;
        }
    }
}

/// The service core handle (the shell owns one per activation).
#[derive(Debug)]
pub struct Core {
    shared: Arc<Shared>,
}

impl Drop for Core {
    fn drop(&mut self) {
        self.shutdown();
    }
}

impl Core {
    /// Starts the service: records the previous settle flag, applies the
    /// startup policy to the stored markers, sets `settled:false`, loads the
    /// earlier run reports, and spawns the writer and coordinator threads.
    #[expect(
        clippy::too_many_lines,
        reason = "the activation sequence is one linear startup protocol; splitting it would hide the ordering"
    )]
    pub fn start(
        seams: Arc<dyn Seams>,
        config: Config,
        loaded: &LoadedState,
    ) -> Result<Self, String> {
        seams.set_settled(false).map_err(|error| {
            format!("session-auto-resume: startup settle write failed: {error}")
        })?;
        let started_at = seams.now_ms();
        let previous_run = if loaded.settled {
            "settled"
        } else {
            "unsettled"
        };
        let selected = if loaded.settled {
            config.policy
        } else {
            config.unsettled_policy
        };
        let mut marker_map: HashMap<String, RunningMarker> =
            loaded.markers.iter().cloned().collect();
        let mut items = Vec::new();
        let mut queue = VecDeque::new();
        for (session, marker) in &loaded.markers {
            if seams.agent_status(session).as_deref() == Some("running") {
                continue;
            }
            let policy = if marker.awaiting_decision && selected == Policy::Resume {
                Policy::Ask
            } else {
                selected
            };
            match policy {
                Policy::Off => match seams.delete_marker(session) {
                    Ok(()) => {
                        marker_map.remove(session);
                    }
                    Err(error) => seams.warn(&format!(
                        "session-auto-resume: storage write failed: {error}"
                    )),
                },
                Policy::Ask => {
                    if !marker.awaiting_decision {
                        let next = RunningMarker {
                            title: marker.title.clone(),
                            awaiting_decision: true,
                        };
                        match seams.put_marker(session, &next) {
                            Ok(()) => {
                                marker_map.insert(session.clone(), next);
                            }
                            Err(error) => seams.warn(&format!(
                                "session-auto-resume: storage write failed: {error}"
                            )),
                        }
                    }
                    items.push(Item::new(
                        session,
                        marker.title.clone(),
                        Status::AwaitingDecision,
                    ));
                }
                Policy::Resume => {
                    items.push(Item::new(session, marker.title.clone(), Status::Queued));
                    queue.push_back(session.clone());
                }
            }
        }
        let titles: HashMap<String, String> = marker_map
            .iter()
            .filter_map(|(session, marker)| {
                marker
                    .title
                    .as_ref()
                    .map(|title| (session.clone(), title.clone()))
            })
            .collect();
        let earlier: Vec<EarlierRun> = loaded
            .runs
            .iter()
            .map(|(run_id, report)| EarlierRun {
                run_id: run_id.clone(),
                started_at: report.started_at,
                items: report.items.clone(),
            })
            .collect();
        let runs_present: HashSet<String> = loaded.runs.iter().map(|(id, _)| id.clone()).collect();
        let suffix: String = uuid::Uuid::new_v4()
            .simple()
            .to_string()
            .chars()
            .take(6)
            .collect();
        let run_id = format!("{started_at}-{suffix}");
        let settle_deadline =
            started_at.saturating_add(i64::try_from(config.settle_ms).unwrap_or(i64::MAX));
        let shared = Arc::new(Shared {
            seams,
            config,
            inner: Mutex::new(Inner {
                previous_run,
                started_at,
                run_id,
                items,
                earlier,
                queue,
                active: 0,
                continued: HashSet::new(),
                titles,
                stopping: false,
                version: 1,
                settled_persisted: false,
                deadline_ms: Some(settle_deadline),
            }),
            cv: Condvar::new(),
            arm_lock: Mutex::new(()),
            writer_tx: Mutex::new(None),
            writer: Mutex::new(None),
            coordinator: Mutex::new(None),
            workers: Mutex::new(Vec::new()),
        });
        let (sender, receiver) = channel();
        *lock(&shared.writer_tx) = Some(sender);
        let writer_shared = Arc::clone(&shared);
        let writer = std::thread::Builder::new()
            .name("session-auto-resume-writer".to_owned())
            .spawn(move || writer_loop(&writer_shared, &receiver, marker_map, runs_present))
            .map_err(|error| format!("session-auto-resume: writer thread failed: {error}"))?;
        *lock(&shared.writer) = Some(writer);
        let coordinator_shared = Arc::clone(&shared);
        match std::thread::Builder::new()
            .name("session-auto-resume".to_owned())
            .spawn(move || coordinator_loop(&coordinator_shared))
        {
            Ok(handle) => {
                *lock(&shared.coordinator) = Some(handle);
                Ok(Self { shared })
            }
            Err(error) => {
                lock(&shared.inner).stopping = true;
                let _ = lock(&shared.writer_tx).take();
                let writer = lock(&shared.writer).take();
                if let Some(handle) = writer {
                    let _ = handle.join();
                }
                Err(format!(
                    "session-auto-resume: coordinator thread failed: {error}"
                ))
            }
        }
    }

    /// Whether the service has entered shutdown (test inspection).
    #[cfg(test)]
    pub fn stopping(&self) -> bool {
        lock(&self.shared.inner).stopping
    }

    /// Stops the service: closes admission, wakes the coordinator, drains the
    /// in-flight restoration workers and the queued storage writes, and joins
    /// every plugin-owned thread. Idempotent.
    pub fn shutdown(&self) {
        {
            let mut inner = lock(&self.shared.inner);
            inner.stopping = true;
            self.shared.cv.notify_all();
            drop(inner);
        }
        let coordinator = lock(&self.shared.coordinator).take();
        if let Some(handle) = coordinator {
            let _ = handle.join();
        }
        let workers: Vec<JoinHandle<()>> = {
            let mut workers = lock(&self.shared.workers);
            workers.drain(..).collect()
        };
        for handle in workers {
            let _ = handle.join();
        }
        let _ = lock(&self.shared.writer_tx).take();
        let writer = lock(&self.shared.writer).take();
        if let Some(handle) = writer {
            let _ = handle.join();
        }
    }

    /// Observes one full `session/event` payload (the listener fast path):
    /// updates the in-memory view and enqueues the marker write.
    pub fn observe(&self, payload: &Value) {
        let Some(session) = payload
            .get("sessionId")
            .and_then(Value::as_str)
            .filter(|id| !id.is_empty())
        else {
            return;
        };
        let Some(event) = payload.get("event") else {
            return;
        };
        let kind = event
            .get("type")
            .and_then(Value::as_str)
            .unwrap_or_default();
        let job = match kind {
            "turn/start" => {
                let mut inner = lock(&self.shared.inner);
                if inner.stopping {
                    return;
                }
                let position = inner
                    .items
                    .iter()
                    .position(|item| item.session_id == session);
                let mut changed = false;
                if let Some(position) = position {
                    match inner.items[position].status {
                        Status::AwaitingDecision | Status::Queued => {
                            inner.items.remove(position);
                            changed = true;
                        }
                        Status::Resuming => {
                            inner.continued.insert(session.to_owned());
                        }
                        Status::Resumed | Status::Failed => {}
                    }
                }
                if changed {
                    self.shared.publish_locked(&mut inner);
                }
                drop(inner);
                Some(WriterJob::Marker(MarkerOp::StartTurn {
                    session: session.to_owned(),
                }))
            }
            "turn/end" => {
                let reason = event.pointer("/data/reason/kind").and_then(Value::as_str);
                let disposed = event
                    .pointer("/data/reason/reason/kind")
                    .and_then(Value::as_str)
                    == Some("disposed");
                if reason == Some("aborted") && disposed {
                    None
                } else {
                    Some(WriterJob::Marker(MarkerOp::TurnEnd {
                        session: session.to_owned(),
                    }))
                }
            }
            "session/title" => {
                let Some(title) = event.pointer("/data/title").and_then(Value::as_str) else {
                    return;
                };
                {
                    let mut inner = lock(&self.shared.inner);
                    if inner.stopping {
                        return;
                    }
                    inner.titles.insert(session.to_owned(), title.to_owned());
                }
                Some(WriterJob::Marker(MarkerOp::Title {
                    session: session.to_owned(),
                    title: title.to_owned(),
                }))
            }
            _ => None,
        };
        if let Some(job) = job {
            let _ = self.shared.enqueue(job);
        }
    }

    /// Applies one user decision (dsh `decide`).
    pub fn decide(&self, value: &Value) -> Result<(), String> {
        let decision = parse_decision(value)?;
        let mut jobs = Vec::new();
        {
            let mut inner = lock(&self.shared.inner);
            if inner.stopping {
                return Err("session auto-resume service is stopping".to_owned());
            }
            for run_id in &decision.acknowledge {
                if let Some(position) = inner.earlier.iter().position(|run| &run.run_id == run_id) {
                    inner.earlier.remove(position);
                    jobs.push(WriterJob::Run(RunOp::Delete {
                        run_id: run_id.clone(),
                    }));
                }
            }
            for session in &decision.resume {
                let position = inner
                    .items
                    .iter()
                    .position(|item| &item.session_id == session);
                let Some(position) = position else { continue };
                if inner.items[position].status != Status::AwaitingDecision {
                    continue;
                }
                inner.items[position].status = Status::Queued;
                inner.items[position].error = None;
                inner.items[position].error_code = None;
                inner.queue.push_back(session.clone());
                jobs.push(WriterJob::Marker(MarkerOp::DecideResume {
                    session: session.clone(),
                }));
            }
            for session in &decision.dismiss {
                let status = inner
                    .items
                    .iter()
                    .find(|item| &item.session_id == session)
                    .map(|item| item.status);
                match status {
                    Some(Status::AwaitingDecision) => {
                        inner.items.retain(|item| &item.session_id != session);
                        jobs.push(WriterJob::Marker(MarkerOp::Delete {
                            session: session.clone(),
                        }));
                    }
                    Some(Status::Resumed | Status::Failed) => {
                        inner.items.retain(|item| &item.session_id != session);
                    }
                    _ => {}
                }
            }
            jobs.push(Shared::report_job(&inner));
            self.shared.publish_locked(&mut inner);
            drop(inner);
        }
        for job in jobs {
            let _ = self.shared.enqueue(job);
        }
        self.shared.cv.notify_all();
        Ok(())
    }

    /// The `watch-open` reply: the current whole view plus its version cursor.
    pub fn watch_open(&self) -> Result<Value, String> {
        let inner = lock(&self.shared.inner);
        if inner.stopping {
            return Err("session auto-resume service is stopping".to_owned());
        }
        Ok(json!({
            "frames": [render_view(&inner, &self.shared.config)],
            "cursor": inner.version,
        }))
    }

    /// The `watch-poll` reply: the latest whole view when the version advanced
    /// past `cursor`, and the closed flag once the service stops.
    pub fn watch_poll(&self, cursor: u64) -> Value {
        let inner = lock(&self.shared.inner);
        let closed = inner.stopping;
        let version = inner.version;
        let frames: Vec<Value> = if !closed && cursor < version {
            vec![render_view(&inner, &self.shared.config)]
        } else {
            Vec::new()
        };
        drop(inner);
        json!({
            "frames": frames,
            "cursor": version,
            "closed": closed,
        })
    }
}

fn render_view(inner: &Inner, config: &Config) -> Value {
    let mut earlier: Vec<&EarlierRun> = inner.earlier.iter().collect();
    earlier.sort_by_key(|run| run.started_at);
    json!({
        "previousRun": inner.previous_run,
        "selectionLimit": config.selection_limit,
        "items": inner.items.iter().map(Item::to_value).collect::<Vec<_>>(),
        "earlierRuns": earlier.iter().map(|run| run.to_value()).collect::<Vec<_>>(),
    })
}

/// One parsed user decision.
struct Decision {
    resume: Vec<String>,
    dismiss: Vec<String>,
    acknowledge: Vec<String>,
}

fn parse_decision(value: &Value) -> Result<Decision, String> {
    let object = value
        .as_object()
        .ok_or_else(|| "decision must be an object".to_owned())?;
    for key in object.keys() {
        if !matches!(key.as_str(), "resume" | "dismiss" | "acknowledge") {
            return Err(format!("decision carries unknown key \"{key}\""));
        }
    }
    let resume = parse_id_array(
        object
            .get("resume")
            .ok_or_else(|| "decision.resume is required".to_owned())?,
        "resume",
    )?;
    let dismiss = parse_id_array(
        object
            .get("dismiss")
            .ok_or_else(|| "decision.dismiss is required".to_owned())?,
        "dismiss",
    )?;
    let acknowledge = match object.get("acknowledge") {
        None | Some(Value::Null) => Vec::new(),
        Some(value) => parse_id_array(value, "acknowledge")?,
    };
    Ok(Decision {
        resume,
        dismiss,
        acknowledge,
    })
}

fn parse_id_array(value: &Value, field: &str) -> Result<Vec<String>, String> {
    let array = value
        .as_array()
        .ok_or_else(|| format!("decision.{field} must be an array of strings"))?;
    array
        .iter()
        .map(|item| {
            item.as_str()
                .map(str::to_owned)
                .ok_or_else(|| format!("decision.{field} entries must be strings"))
        })
        .collect()
}

fn coordinator_loop(shared: &Arc<Shared>) {
    loop {
        let mut inner = lock(&shared.inner);
        if inner.stopping {
            break;
        }
        let mut launched = false;
        while inner.active < shared.config.concurrency {
            let Some(session) = inner.queue.pop_front() else {
                break;
            };
            let queued = inner
                .items
                .iter()
                .find(|item| item.session_id == session)
                .is_some_and(|item| item.status == Status::Queued);
            if !queued {
                continue;
            }
            inner.active = inner.active.saturating_add(1);
            let worker_shared = Arc::clone(shared);
            let worker_session = session.clone();
            match std::thread::Builder::new()
                .name(format!("session-auto-resume-{session}"))
                .spawn(move || {
                    restore_worker(&worker_shared, &worker_session);
                    let mut guard = lock(&worker_shared.inner);
                    guard.active = guard.active.saturating_sub(1);
                    drop(guard);
                    worker_shared.cv.notify_all();
                }) {
                Ok(handle) => {
                    lock(&shared.workers).push(handle);
                }
                Err(error) => {
                    inner.active = inner.active.saturating_sub(1);
                    shared.seams.warn(&format!(
                        "session-auto-resume: restoration worker spawn failed: {error}"
                    ));
                }
            }
            launched = true;
        }
        if launched {
            continue;
        }
        if let Some(deadline) = inner.deadline_ms {
            let now = shared.seams.now_ms();
            if now >= deadline {
                drop(inner);
                shared.fire_settle();
                continue;
            }
            let delta = u64::try_from(deadline.saturating_sub(now)).unwrap_or(0);
            let (guard, _) = shared
                .cv
                .wait_timeout(inner, Duration::from_millis(delta))
                .unwrap_or_else(PoisonError::into_inner);
            drop(guard);
            continue;
        }
        inner = shared
            .cv
            .wait(inner)
            .unwrap_or_else(PoisonError::into_inner);
    }
}

fn restore_worker(shared: &Arc<Shared>, session: &str) {
    let queued = lock(&shared.inner)
        .items
        .iter()
        .find(|item| item.session_id == session)
        .is_some_and(|item| item.status == Status::Queued);
    if !queued {
        return;
    }
    shared.update_item(session, Status::Resuming, None, None);
    let outcome = restore_session(shared, session);
    lock(&shared.inner).continued.remove(session);
    match outcome {
        RestoreOutcome::Skipped => {
            if shared.remove_item(session) {
                let mut inner = lock(&shared.inner);
                shared.publish_locked(&mut inner);
            }
        }
        RestoreOutcome::Finished | RestoreOutcome::NotFound => {
            shared.forget(session);
            let mut inner = lock(&shared.inner);
            shared.publish_locked(&mut inner);
        }
        RestoreOutcome::Unarmed => shared.update_item(
            session,
            Status::Failed,
            Some("the restoration start could not be stored".to_owned()),
            None,
        ),
        RestoreOutcome::Delivered => {
            shared.update_item(session, Status::Resumed, None, None);
        }
        RestoreOutcome::Unsaved { error } => {
            shared.update_item(
                session,
                Status::Resumed,
                Some(error),
                Some(UNFLUSHED_CODE.to_owned()),
            );
        }
        RestoreOutcome::Failed { error, code } => {
            shared.seams.warn(&format!(
                "session-auto-resume: resuming session \"{session}\" failed: {error}"
            ));
            if code.as_deref() != Some("session/writer-held") {
                let _ = shared.enqueue(WriterJob::Marker(MarkerOp::Delete {
                    session: session.to_owned(),
                }));
            }
            shared.update_item(session, Status::Failed, Some(error), code);
        }
    }
}

enum RestoreOutcome {
    Skipped,
    Finished,
    Unarmed,
    Delivered,
    Unsaved { error: String },
    NotFound,
    Failed { error: String, code: Option<String> },
}

fn superseded(shared: &Shared, session: &str) -> bool {
    let stopping = lock(&shared.inner).stopping;
    stopping
        || lock(&shared.inner).continued.contains(session)
        || shared.seams.agent_status(session).as_deref() == Some("running")
}

fn restore_session(shared: &Arc<Shared>, session: &str) -> RestoreOutcome {
    match shared.seams.resolve_agent(session) {
        Ok(()) => {}
        Err(ResolveError::NotFound(_)) => return RestoreOutcome::NotFound,
        Err(ResolveError::Coded { code, message }) => {
            return RestoreOutcome::Failed {
                error: message,
                code: Some(code),
            };
        }
        Err(ResolveError::Uncoded(error)) => {
            return RestoreOutcome::Failed { error, code: None };
        }
    }
    if superseded(shared, session) {
        return RestoreOutcome::Skipped;
    }
    let state = match shared.seams.turn_state(session) {
        Ok(state) => state,
        Err(error) => return RestoreOutcome::Failed { error, code: None },
    };
    if !was_interrupted(&state) {
        return RestoreOutcome::Finished;
    }
    let armed = shared.arm_settle();
    if superseded(shared, session) {
        return RestoreOutcome::Skipped;
    }
    if !armed {
        return RestoreOutcome::Unarmed;
    }
    let message = continuation_message(&uuid::Uuid::new_v4().to_string());
    if let Err(error) = shared.seams.followup(session, &message) {
        return RestoreOutcome::Failed { error, code: None };
    }
    let error = format!(
        "session persistence did not acknowledge the continuation message of session \"{session}\""
    );
    match shared.seams.flush(session) {
        Ok(true) => RestoreOutcome::Delivered,
        Ok(false) => {
            shared.seams.warn(&format!(
                "session-auto-resume: {error}; the message may be missing from the stored log"
            ));
            RestoreOutcome::Unsaved { error }
        }
        Err(flush_error) => {
            shared.seams.warn(&format!(
                "session-auto-resume: flushing session \"{session}\" failed: {flush_error}"
            ));
            shared.seams.warn(&format!(
                "session-auto-resume: {error}; the message may be missing from the stored log"
            ));
            RestoreOutcome::Unsaved { error }
        }
    }
}

fn writer_loop(
    shared: &Arc<Shared>,
    receiver: &Receiver<WriterJob>,
    mut markers: HashMap<String, RunningMarker>,
    mut runs_present: HashSet<String>,
) {
    let mut origins: HashMap<String, bool> = HashMap::new();
    while let Ok(job) = receiver.recv() {
        match job {
            WriterJob::Marker(operation) => {
                handle_marker(shared, &mut markers, &mut origins, operation);
            }
            WriterJob::Run(operation) => {
                handle_run(shared, &mut runs_present, operation);
            }
            WriterJob::SetSettled { value, reply } => {
                if let Err(error) = shared.seams.set_settled(value) {
                    shared.seams.warn(&format!(
                        "session-auto-resume: storage write failed: {error}"
                    ));
                } else {
                    let _ = reply.send(());
                }
            }
        }
    }
}

fn handle_marker(
    shared: &Shared,
    markers: &mut HashMap<String, RunningMarker>,
    origins: &mut HashMap<String, bool>,
    operation: MarkerOp,
) {
    let session = match &operation {
        MarkerOp::StartTurn { session }
        | MarkerOp::TurnEnd { session }
        | MarkerOp::Title { session, .. }
        | MarkerOp::DecideResume { session }
        | MarkerOp::Delete { session } => session.as_str(),
    };
    let subagent = if let Some(value) = origins.get(session) {
        *value
    } else {
        match shared.seams.is_subagent(session) {
            Ok(value) => {
                origins.insert(session.to_owned(), value);
                value
            }
            Err(error) => {
                shared.seams.warn(&format!(
                    "session-auto-resume: could not check the session origin: {error}"
                ));
                return;
            }
        }
    };
    if subagent {
        return;
    }
    match operation {
        MarkerOp::StartTurn { session } => {
            let title = shared.title_for_marker(&session);
            let next = RunningMarker {
                title,
                awaiting_decision: false,
            };
            write_marker(shared, markers, &session, Some(next));
        }
        MarkerOp::Title { session, title } => {
            let Some(current) = markers.get(&session).cloned() else {
                return;
            };
            if current.title.as_deref() == Some(title.as_str()) {
                return;
            }
            let next = RunningMarker {
                title: Some(title),
                awaiting_decision: current.awaiting_decision,
            };
            write_marker(shared, markers, &session, Some(next));
        }
        MarkerOp::DecideResume { session } => {
            let title = markers
                .get(&session)
                .and_then(|marker| marker.title.clone());
            let next = RunningMarker {
                title,
                awaiting_decision: false,
            };
            write_marker(shared, markers, &session, Some(next));
        }
        MarkerOp::TurnEnd { session } | MarkerOp::Delete { session } => {
            if !markers.contains_key(&session) {
                return;
            }
            match shared.seams.delete_marker(&session) {
                Ok(()) => {
                    markers.remove(&session);
                }
                Err(error) => shared.seams.warn(&format!(
                    "session-auto-resume: storage write failed: {error}"
                )),
            }
        }
    }
}

fn write_marker(
    shared: &Shared,
    markers: &mut HashMap<String, RunningMarker>,
    session: &str,
    next: Option<RunningMarker>,
) {
    let current = markers.get(session);
    let Some(next) = next else {
        if current.is_some() {
            match shared.seams.delete_marker(session) {
                Ok(()) => {
                    markers.remove(session);
                }
                Err(error) => shared.seams.warn(&format!(
                    "session-auto-resume: storage write failed: {error}"
                )),
            }
        }
        return;
    };
    if current.is_some_and(|current| {
        current.title == next.title && current.awaiting_decision == next.awaiting_decision
    }) {
        return;
    }
    match shared.seams.put_marker(session, &next) {
        Ok(()) => {
            markers.insert(session.to_owned(), next);
        }
        Err(error) => shared.seams.warn(&format!(
            "session-auto-resume: storage write failed: {error}"
        )),
    }
}

fn handle_run(shared: &Shared, runs_present: &mut HashSet<String>, operation: RunOp) {
    match operation {
        RunOp::Save {
            run_id,
            report: Some(report),
        } => match shared.seams.put_run(&run_id, &report) {
            Ok(()) => {
                runs_present.insert(run_id);
            }
            Err(error) => shared.seams.warn(&format!(
                "session-auto-resume: storage write failed: {error}"
            )),
        },
        RunOp::Save {
            run_id,
            report: None,
        } => {
            if runs_present.contains(&run_id) {
                match shared.seams.delete_run(&run_id) {
                    Ok(()) => {
                        runs_present.remove(&run_id);
                    }
                    Err(error) => shared.seams.warn(&format!(
                        "session-auto-resume: storage write failed: {error}"
                    )),
                }
            }
        }
        RunOp::Delete { run_id } => match shared.seams.delete_run(&run_id) {
            Ok(()) => {
                runs_present.remove(&run_id);
            }
            Err(error) => shared.seams.warn(&format!(
                "session-auto-resume: storage write failed: {error}"
            )),
        },
    }
}

/// The fold endpoint state for one Session's turn projection.
pub fn fold_turn_state_payload(payload: &[u8]) -> Result<Vec<u8>, String> {
    let request: Value = serde_json::from_slice(payload)
        .map_err(|error| format!("fold payload must be JSON: {error}"))?;
    let seed = request
        .get("seed")
        .filter(|value| !value.is_null())
        .and_then(TurnState::from_value)
        .unwrap_or_else(TurnState::none);
    let from_seq = request.get("fromSeq").and_then(Value::as_i64);
    let events = request
        .get("events")
        .and_then(Value::as_array)
        .ok_or_else(|| "fold payload requires an events array".to_owned())?;
    let events: Vec<&Value> = events
        .iter()
        .filter(|raw| {
            !from_seq.is_some_and(|from| {
                raw.get("seq")
                    .and_then(Value::as_i64)
                    .is_some_and(|seq| seq <= from)
            })
        })
        .collect();
    let mut state = seed;
    for event in events {
        let kind = event
            .get("type")
            .and_then(Value::as_str)
            .unwrap_or_default();
        if kind != "turn/start" && kind != "turn/end" && kind != "session/title" {
            continue;
        }
        state = crate::domain::apply_turn_event(state, event);
    }
    Ok(serde_json::to_vec(&json!({ "state": state.to_value() })).unwrap_or_default())
}
