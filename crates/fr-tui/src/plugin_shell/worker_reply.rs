use super::{
    HostLink, fetch_changes_total, fetch_jobs_list, fetch_schedule_snapshot, fetch_terminal_count,
    kill_job_with_session, lifecycle_rows, lifecycle_subscribe, open_job_follow, poll_job_follow,
    remove_job_with_session, writeln_stderr,
};
use crate::model::JobRow;
use crate::model::Level;
use crate::model::Model;
use std::sync::Arc;
use std::sync::atomic::AtomicBool;
use std::sync::atomic::Ordering;
use std::time::Duration;
use tokio::sync::mpsc::Sender;
use tokio::sync::mpsc::channel;
use tokio::sync::mpsc::error::TrySendError;

/// Applies one background worker reply to the model.
#[expect(
    clippy::too_many_lines,
    reason = "the fold handles every worker reply arm in one ordered match"
)]
pub(super) fn apply_worker_reply(model: &mut Model, reply: WorkerReply) {
    match reply {
        WorkerReply::Jobs { rows } => {
            model.set_jobs(rows);
            model.job_panel_stale = false;
            if model.job_panel_pending_open {
                model.job_panel_pending_open = false;
                model.job_panel = true;
            }
        }
        WorkerReply::JobsFailed { message } => {
            model.job_panel_stale = true;
            if model.job_panel_pending_open {
                model.job_panel_pending_open = false;
                model.notice(format!("Jobs refresh failed: {message}"), Level::Error);
            }
        }
        WorkerReply::FollowOpened { id, job } => {
            if let Some(preview) = model.job_output.as_mut().filter(|preview| preview.id == id) {
                preview.kind.clone_from(&job.kind);
                job.display_label().clone_into(&mut preview.title);
                preview.status.clone_from(&job.status);
                preview.started_at = job.started_at;
                preview.finished_at = job.finished_at;
                preview.output_total = job.output_total;
            }
        }
        WorkerReply::FollowFrames {
            id,
            text,
            lossy,
            closed,
            cursor,
            job,
        } => {
            let job_for_row = job.clone();
            if let Some(preview) = model.job_output.as_mut().filter(|preview| preview.id == id) {
                preview.append_output(&text);
                if lossy {
                    preview.dropped = true;
                }
                if let Some(job) = &job {
                    preview.kind.clone_from(&job.kind);
                    job.display_label().clone_into(&mut preview.title);
                    preview.status.clone_from(&job.status);
                    preview.started_at = job.started_at;
                    preview.finished_at = job.finished_at;
                    preview.output_total = job.output_total;
                }
                preview.output_total = preview.output_total.max(cursor);
                if closed {
                    preview.follow_closed = true;
                }
            }
            if let Some(job) = job_for_row {
                model.upsert_job(job);
            }
        }
        WorkerReply::FollowFailed { id, message } => {
            if model
                .job_output
                .as_ref()
                .is_some_and(|preview| preview.id == id)
            {
                model.job_output = None;
                model.preview_search = None;
                model.notice(format!("Job output failed: {message}"), Level::Error);
            }
        }
        WorkerReply::KillResult {
            id,
            result,
            previous_status,
        } => match result {
            Ok(()) => model.notice(format!("Job {id} kill requested."), Level::Info),
            Err(message) => {
                if let Some(row) = model
                    .jobs
                    .iter_mut()
                    .find(|row| row.id == id && row.status == "stopping")
                {
                    row.status = if previous_status.is_empty() {
                        "running".to_owned()
                    } else {
                        previous_status
                    };
                    model.sort_jobs();
                }
                model.notice(format!("Job kill failed: {message}"), Level::Error);
            }
        },
        WorkerReply::JobsRemoved { removed, failed } => {
            for id in &removed {
                model.remove_job(id);
            }
            if failed.is_empty() {
                let message = match removed.as_slice() {
                    [id] => format!("Job {id} removed."),
                    ids => format!("Removed {} finished job(s).", ids.len()),
                };
                model.notice(message, Level::Info);
            } else {
                model.notice(
                    format!("Job remove failed: {}", failed.join("; ")),
                    Level::Error,
                );
            }
        }
        WorkerReply::Schedule { count, next_ms } => {
            model.schedule_count = count;
            model.schedule_next_ms = next_ms;
        }
        WorkerReply::ScheduleFailed { message } => {
            model.notice(format!("Schedule refresh failed: {message}"), Level::Error);
        }
        WorkerReply::Terminals { count } => {
            model.terminal_count = count;
        }
        WorkerReply::TerminalsFailed { message } => {
            model.notice(format!("Terminal refresh failed: {message}"), Level::Error);
        }
        WorkerReply::Changes { seq, total } => {
            if model.changes.is_some_and(|marker| marker.seq == seq) {
                model.changes_total = total;
            }
        }
    }
}

/// One background worker request from the UI thread.
#[derive(Debug)]
pub(super) enum WorkerRequest {
    /// Switch the worker to a new session.
    SetSession(String),
    /// Refresh the jobs list from the service baseline.
    RefreshJobs,
    /// Open live follow for one job.
    StartFollow(String),
    /// Stop the current follow.
    StopFollow,
    /// Kill one live job, then refresh the list.
    KillJob {
        /// The target job identity.
        id: String,
        /// The status to restore when the KILL request fails.
        previous_status: String,
    },
    /// Remove settled job records, then refresh the list.
    RemoveJobs {
        /// The settled job identities to drop.
        ids: Vec<String>,
    },
    /// Refresh the schedule count/next timestamp.
    RefreshSchedule,
    /// Refresh the retained terminal count.
    RefreshTerminals,
    /// Refresh changes for a specific durable seq.
    ChangesFor(u64),
}

/// One background worker reply folded on the UI thread.
#[derive(Debug)]
pub(super) enum WorkerReply {
    /// The full caller-visible job list.
    Jobs { rows: Vec<JobRow> },
    /// The job refresh failed; the panel keeps its last list and shows stale.
    JobsFailed { message: String },
    /// One follow stream opened.
    FollowOpened { id: String, job: JobRow },
    /// Incremental follow output/status.
    FollowFrames {
        id: String,
        text: String,
        lossy: bool,
        closed: bool,
        cursor: u64,
        job: Option<JobRow>,
    },
    /// One follow stream failed.
    FollowFailed { id: String, message: String },
    /// One kill request settled.
    KillResult {
        id: String,
        result: Result<(), String>,
        previous_status: String,
    },
    /// One batch of settled-job removals settled.
    JobsRemoved {
        removed: Vec<String>,
        failed: Vec<String>,
    },
    /// The active reminder count and earliest scheduled instant.
    Schedule { count: usize, next_ms: Option<i64> },
    /// The schedule refresh failed.
    ScheduleFailed { message: String },
    /// The retained terminal count.
    Terminals { count: usize },
    /// The terminal list refresh failed.
    TerminalsFailed { message: String },
    /// The workspace-changes summary total for one seq.
    Changes { seq: u64, total: Option<usize> },
}

/// One session-tagged worker reply drained on the UI thread.
#[derive(Debug)]
pub(super) struct WorkerReport {
    /// The worker session that produced the reply.
    pub(super) session: String,
    /// The reply value.
    pub(super) reply: WorkerReply,
}

/// Short backoff while the bounded worker reply lane is full.
pub(super) const REPLY_RETRY_DELAY: Duration = Duration::from_millis(5);

/// Sends one session-tagged worker reply, applying backpressure while running.
pub(super) fn send_worker_report(
    tx: &Sender<WorkerReport>,
    stop: &AtomicBool,
    session: &str,
    reply: WorkerReply,
) {
    let mut report = WorkerReport {
        session: session.to_owned(),
        reply,
    };
    loop {
        match tx.try_send(report) {
            Ok(()) | Err(TrySendError::Closed(_)) => return,
            Err(TrySendError::Full(returned)) => {
                if stop.load(Ordering::SeqCst) {
                    return;
                }
                report = returned;
                let _outcome = fr_timeout::WaitToken::new().wait_for(REPLY_RETRY_DELAY);
            }
        }
    }
}

/// Stops and joins the background workers on every `ui_loop` exit path.
pub(super) struct AuxWorkerGuard {
    /// Shared stop flag.
    pub(super) stop: Arc<AtomicBool>,
    /// The background thread handles, joined on the first stop.
    pub(super) handles: Vec<std::thread::JoinHandle<()>>,
}

impl AuxWorkerGuard {
    /// Adopts one spawned thread handle so teardown joins it.
    pub(super) fn push_handle(&mut self, handle: Option<std::thread::JoinHandle<()>>) {
        if let Some(handle) = handle {
            self.handles.push(handle);
        }
    }

    /// Signals every worker to stop and joins them once.
    pub(super) fn stop_and_join(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
        for handle in self.handles.drain(..) {
            let _ = handle.join();
        }
    }
}

impl Drop for AuxWorkerGuard {
    fn drop(&mut self) {
        self.stop_and_join();
    }
}

/// One workspace-history batch imported off-thread.
pub(super) struct HistoryImport {
    /// The workspace whose history file this batch belongs to.
    pub(super) cwd: String,
    /// The imported session id.
    pub(super) session: String,
    /// The session's direct human prompts with event times.
    pub(super) prompts: Vec<(i64, String)>,
}

/// Enqueues one history batch without letting teardown block on a full lane.
pub(super) fn send_history_batch(
    tx: &Sender<HistoryImport>,
    stop: &AtomicBool,
    mut batch: HistoryImport,
) -> bool {
    loop {
        match tx.try_send(batch) {
            Ok(()) => return true,
            Err(TrySendError::Closed(_)) => return false,
            Err(TrySendError::Full(returned)) => {
                if stop.load(Ordering::SeqCst) {
                    return false;
                }
                batch = returned;
                let _outcome = fr_timeout::WaitToken::new().wait_for(REPLY_RETRY_DELAY);
            }
        }
    }
}

/// Spawns the one-shot startup importer that walks earlier workspace sessions
/// newest-first and hands their prompts to the UI thread. Older prompts past
/// the composer history cap would be trimmed anyway, so the walk stops once
/// that many prompts were handed over.
pub(super) fn spawn_history_import(
    link: HostLink,
    cwd: String,
    current: String,
    stop: Arc<AtomicBool>,
    reply_tx: Sender<HistoryImport>,
) -> Option<std::thread::JoinHandle<()>> {
    let spawned = std::thread::Builder::new()
        .name("fr-tui:history-import".to_owned())
        .spawn(move || {
            if stop.load(Ordering::SeqCst) {
                return;
            }
            let imported = crate::history::imported_sessions(&cwd);
            let mut budget = crate::history::MAX_HISTORY_ENTRIES;
            for session in crate::history::workspace_session_ids(&link, &cwd) {
                if stop.load(Ordering::SeqCst) || budget == 0 {
                    break;
                }
                if session == current || imported.contains(&session) {
                    continue;
                }
                let log = match crate::backfill::read_session_prompt_log_data(&link, &session) {
                    Ok(log) => log,
                    Err(error) => {
                        let _ = writeln_stderr(&format!(
                            "fr: tui: history import skipped session {session}: {error}"
                        ));
                        continue;
                    }
                };
                if stop.load(Ordering::SeqCst) {
                    break;
                }
                let initial_cwd = log.header_cwd.as_deref().unwrap_or(&cwd);
                let prompts: Vec<(i64, String)> = crate::history::session_prompts(
                    &log.events,
                    initial_cwd,
                    log.inherited_event_count,
                )
                .into_iter()
                .filter(|prompt| prompt.cwd == cwd)
                .map(|prompt| (prompt.time, prompt.text))
                .collect();
                budget = budget.saturating_sub(prompts.len());
                let batch = HistoryImport {
                    cwd: cwd.clone(),
                    session,
                    prompts,
                };
                if !send_history_batch(&reply_tx, stop.as_ref(), batch) {
                    break;
                }
            }
        });
    match spawned {
        Ok(handle) => Some(handle),
        Err(error) => {
            let _ = writeln_stderr(&format!(
                "fr: tui: history import thread spawn failed: {error}"
            ));
            None
        }
    }
}

/// One polled follow frame batch.
pub(super) struct FollowBatch {
    pub(super) text: String,
    pub(super) lossy: bool,
    pub(super) closed: bool,
    pub(super) cursor: u64,
    pub(super) job: Option<JobRow>,
}

/// Spawns the off-thread observer for jobs, follow streams, schedule,
/// terminals and workspace changes. The UI thread never blocks on these
/// service reads.
#[expect(
    clippy::too_many_lines,
    reason = "the poll loop is one ordered worker state machine"
)]
pub(super) fn spawn_aux_worker(
    link: HostLink,
    session_id: String,
    stop: Arc<AtomicBool>,
    reply_tx: Sender<WorkerReport>,
) -> Result<(Sender<WorkerRequest>, std::thread::JoinHandle<()>), String> {
    let (request_tx, mut request_rx) = channel::<WorkerRequest>(64);
    let handle = std::thread::Builder::new()
        .name("fr-tui:aux-worker".to_owned())
        .spawn(move || {
            let mut session = session_id;
            let mut feed: Option<(u64, u64)> = None;
            let mut baseline_pending = true;
            let mut jobs_error_sent = false;
            let mut follow: Option<(String, u64)> = None;
            let mut schedule_due = true;
            let mut schedule_error_sent = false;
            let mut terminal_error_sent = false;
            let mut changes_seq: Option<u64> = None;
            let mut next_jobs = std::time::Instant::now();
            let mut next_follow = std::time::Instant::now();
            let mut next_schedule = std::time::Instant::now();
            let mut next_terminals = std::time::Instant::now();
            let send_worker_reply =
                |tx: &Sender<WorkerReport>, session: &str, reply: WorkerReply| {
                    send_worker_report(tx, &stop, session, reply);
                };
            while !stop.load(Ordering::SeqCst) {
                while let Ok(request) = request_rx.try_recv() {
                    match request {
                        WorkerRequest::SetSession(next) => {
                            session = next;
                            feed = None;
                            baseline_pending = true;
                            jobs_error_sent = false;
                            follow = None;
                            schedule_due = true;
                            schedule_error_sent = false;
                            terminal_error_sent = false;
                            changes_seq = None;
                            next_jobs = std::time::Instant::now();
                            next_schedule = std::time::Instant::now();
                            next_terminals = std::time::Instant::now();
                        }
                        WorkerRequest::RefreshJobs => {
                            baseline_pending = true;
                            jobs_error_sent = false;
                            next_jobs = std::time::Instant::now();
                        }
                        WorkerRequest::StartFollow(id) => {
                            follow = None;
                            match open_job_follow(&link, &session, &id) {
                                Ok((token, job)) => {
                                    follow = Some((id.clone(), token));
                                    send_worker_reply(
                                        &reply_tx,
                                        &session,
                                        WorkerReply::FollowOpened { id, job },
                                    );
                                    next_follow = std::time::Instant::now();
                                }
                                Err(message) => {
                                    send_worker_reply(
                                        &reply_tx,
                                        &session,
                                        WorkerReply::FollowFailed { id, message },
                                    );
                                }
                            }
                        }
                        WorkerRequest::StopFollow => follow = None,
                        WorkerRequest::KillJob {
                            id,
                            previous_status,
                        } => {
                            let result = kill_job_with_session(&link, &session, &id);
                            baseline_pending = true;
                            next_jobs = std::time::Instant::now();
                            send_worker_reply(
                                &reply_tx,
                                &session,
                                WorkerReply::KillResult {
                                    id,
                                    result,
                                    previous_status,
                                },
                            );
                        }
                        WorkerRequest::RemoveJobs { ids } => {
                            let mut removed = Vec::new();
                            let mut failed = Vec::new();
                            for id in ids {
                                match remove_job_with_session(&link, &session, &id) {
                                    Ok(()) => removed.push(id),
                                    Err(message) => failed.push(format!("{id}: {message}")),
                                }
                            }
                            baseline_pending = true;
                            next_jobs = std::time::Instant::now();
                            send_worker_reply(
                                &reply_tx,
                                &session,
                                WorkerReply::JobsRemoved { removed, failed },
                            );
                        }
                        WorkerRequest::RefreshSchedule => {
                            schedule_due = true;
                            next_schedule = std::time::Instant::now();
                        }
                        WorkerRequest::RefreshTerminals => {
                            next_terminals = std::time::Instant::now();
                        }
                        WorkerRequest::ChangesFor(seq) => changes_seq = Some(seq),
                    }
                }
                let now = std::time::Instant::now();
                if now >= next_jobs {
                    if feed.is_none() {
                        match lifecycle_subscribe(&link, &session) {
                            Ok((token, cursor)) => feed = Some((token, cursor)),
                            Err(message) => {
                                if !baseline_pending && !jobs_error_sent {
                                    jobs_error_sent = true;
                                    send_worker_reply(
                                        &reply_tx,
                                        &session,
                                        WorkerReply::JobsFailed { message },
                                    );
                                }
                            }
                        }
                    }
                    if baseline_pending {
                        match fetch_jobs_list(&link, &session) {
                            Ok(rows) => {
                                baseline_pending = false;
                                jobs_error_sent = false;
                                send_worker_reply(&reply_tx, &session, WorkerReply::Jobs { rows });
                            }
                            Err(message) => {
                                if !jobs_error_sent {
                                    jobs_error_sent = true;
                                    send_worker_reply(
                                        &reply_tx,
                                        &session,
                                        WorkerReply::JobsFailed { message },
                                    );
                                }
                            }
                        }
                    } else if let Some((token, cursor)) = feed {
                        match lifecycle_rows(&link, &session, token, cursor) {
                            Ok((changed, cursor, rows)) => {
                                feed = Some((token, cursor));
                                jobs_error_sent = false;
                                if changed {
                                    send_worker_reply(
                                        &reply_tx,
                                        &session,
                                        WorkerReply::Jobs { rows },
                                    );
                                }
                            }
                            Err(message) => {
                                feed = None;
                                if !jobs_error_sent {
                                    jobs_error_sent = true;
                                    send_worker_reply(
                                        &reply_tx,
                                        &session,
                                        WorkerReply::JobsFailed { message },
                                    );
                                }
                            }
                        }
                    }
                    next_jobs = now + Duration::from_millis(200);
                }
                if let Some((id, token)) = follow.clone()
                    && now >= next_follow
                {
                    match poll_job_follow(&link, token) {
                        Ok(batch) => {
                            let closed = batch.closed;
                            send_worker_reply(
                                &reply_tx,
                                &session,
                                WorkerReply::FollowFrames {
                                    id,
                                    text: batch.text,
                                    lossy: batch.lossy,
                                    closed,
                                    cursor: batch.cursor,
                                    job: batch.job,
                                },
                            );
                            if closed {
                                follow = None;
                            }
                        }
                        Err(message) => {
                            send_worker_reply(
                                &reply_tx,
                                &session,
                                WorkerReply::FollowFailed { id, message },
                            );
                            follow = None;
                        }
                    }
                    next_follow = now + Duration::from_millis(100);
                }
                if schedule_due && now >= next_schedule {
                    match fetch_schedule_snapshot(&link, &session) {
                        Ok((count, next_ms)) => {
                            schedule_due = false;
                            schedule_error_sent = false;
                            send_worker_reply(
                                &reply_tx,
                                &session,
                                WorkerReply::Schedule { count, next_ms },
                            );
                        }
                        Err(message) => {
                            next_schedule = now + Duration::from_secs(2);
                            if !schedule_error_sent {
                                schedule_error_sent = true;
                                send_worker_reply(
                                    &reply_tx,
                                    &session,
                                    WorkerReply::ScheduleFailed { message },
                                );
                            }
                        }
                    }
                }
                if now >= next_terminals {
                    match fetch_terminal_count(&link, &session) {
                        Ok(count) => {
                            terminal_error_sent = false;
                            send_worker_reply(
                                &reply_tx,
                                &session,
                                WorkerReply::Terminals { count },
                            );
                        }
                        Err(message) => {
                            if !terminal_error_sent {
                                terminal_error_sent = true;
                                send_worker_reply(
                                    &reply_tx,
                                    &session,
                                    WorkerReply::TerminalsFailed { message },
                                );
                            }
                        }
                    }
                    next_terminals = now + Duration::from_secs(1);
                }
                if let Some(seq) = changes_seq.take() {
                    let total = fetch_changes_total(&link, &session, seq).ok().flatten();
                    send_worker_reply(&reply_tx, &session, WorkerReply::Changes { seq, total });
                }
                let _outcome = fr_timeout::WaitToken::new().wait_for(Duration::from_millis(25));
            }
        })
        .map_err(|error| format!("fr-tui: cannot spawn the aux worker: {error}"))?;
    Ok((request_tx, handle))
}
